// SPDX-License-Identifier: AGPL-3.0-or-later
//! The look a character was created with (player-appearance note, section "Saved look").
//!
//! `CreateCharacter` stores the client's `CharacterCreationParams` text: base64 of zlib data. The
//! data is JSON written byte by byte (bytes above `0x7f` are not UTF-8), and its `visualsBlob`
//! string holds a binary ObjectStream. The root of that stream has one string child per look
//! choice, keyed by the lowercase CRC-32 of a short name (`gender`, `race`, `skintone`, ...), with
//! values such as `Male`, `face05` or `hairstyle65m`. The wire look ([`PlayerLook`]) takes the
//! 0-based position of each choice in its list of the client's character-creation database
//! (`sharedassets/genericassets/character/charactercreationdatabase/` in
//! `SharedDataStrm-part7.pak`). The lists follow the name numbers, with a `none` row first in
//! some lists and two extra rows (`Chroma`, `ChromaCutout`) in the male race list.

use std::io::{Read, Write};

use data_encoding::BASE64;
use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use nw_db::CHANGED_LOOK_KEY;
use nw_formats::objectstream::{
    Element, lowercase_crc32, parse_object_stream, write_object_stream,
};
use nw_messages::{LOOK_CHOICES, PlayerLook};
use nw_rep_client::creation::{
    BACKSTORY_NAME, CHOICE_LISTS, ChoiceList, GENDER_NAME, Numbering, RACE_NAME, escaped,
};

/// The key of the creation settings in a stored character's appearance.
const CREATION_PARAMS_KEY: &str = "CharacterCreationParams";
/// The key of the ObjectStream text inside the creation settings.
const VISUALS_BLOB_KEY: &str = "visualsBlob";
/// Most bytes of inflated creation settings: a real one is about 3.4 KB.
const MAX_PARAMS_BYTES: u64 = 1 << 16;
/// The saved gender names, at their wire value.
const GENDERS: [&str; 2] = ["Male", "Female"];
/// The name of the empty first row of a list that has one.
const NONE_ROW: &str = "none";
/// Rows of the male race list: 29 faces and the two Chroma rows.
const MALE_RACES: u8 = 31;
/// Rows of the female race list: 30 faces.
const FEMALE_RACES: u8 = 30;
/// List positions of the male `Chroma` and `ChromaCutout` rows, which come between faces.
const MALE_CHROMA_ROWS: [u8; 2] = [3, 11];

/// The armor slot list of a `visualsBlob` (Observed: the client's creation settings and 427 slots
/// of retail published data): the list, each slot entry, the entry's slot name, its item, the
/// item's appearance and the appearance's CRC-32 (4 bytes, big-endian).
const SLOT_LIST: u32 = 0xd338_d583;
const SLOT_ENTRY: u32 = 0x4140_5e39;
const SLOT_NAME: u32 = 0xa275_6c5a;
const SLOT_ITEM: u32 = 0x3b7c_3de0;
const ITEM_APPEARANCE: u32 = 0xcdce_a5f5;
const APPEARANCE_CRC: u32 = 0x1d77_5834;
/// The slot names of the armor entries, in published look order: head, chest, hands, legs, feet
/// (`nw_db::Character::published_look`).
const LOOK_SLOT_NAMES: [&str; 5] = ["hat", "shirt", "gloves", "pants", "boots"];
/// A published look slot that shows nothing: its entry is left out (Observed: an older retail
/// published look without a `hat` entry).
const NO_APPEARANCE: u32 = 0;
/// The JSON key that starts the `visualsBlob` string, with its opening quote.
const VISUALS_BLOB_START: &[u8] = b"\"visualsBlob\":\"";
/// The race row name prefix.
const RACE_PREFIX: &str = "face";
/// The head and facial hair names end with this letter in both genders' lists.
const HAIR_SUFFIX: char = 'm';

/// The look saved with a character, from its stored appearance JSON: the look of its last barber
/// change ([`CHANGED_LOOK_KEY`]), else its creation look. `None` when the settings are missing
/// (bots and tests store `{}`) or a choice is not in its list.
pub fn saved_look(appearance: &serde_json::Value) -> Option<PlayerLook> {
    if let Some(changed) = appearance.get(CHANGED_LOOK_KEY) {
        return changed_look(changed);
    }
    let root = saved_visuals(appearance)?;
    let text = |name: &str| root.child(lowercase_crc32(name))?.as_string().ok();
    let gender_name = text(GENDER_NAME)?;
    let gender = GENDERS.iter().position(|known| *known == gender_name)?;
    let mut choices = [0; LOOK_CHOICES];
    choices[0] = u8::try_from(gender).ok()?;
    choices[1] = race_position(gender == 0, text(RACE_NAME)?)?;
    for (choice, list) in choices[2..].iter_mut().zip(CHOICE_LISTS) {
        *choice = list_position(list, text(list.name)?)?;
    }
    Some(PlayerLook::of_choices(choices))
}

/// The look of a saved barber change: twelve list positions in [`PlayerLook`] child order, each
/// in its list.
fn changed_look(saved: &serde_json::Value) -> Option<PlayerLook> {
    let positions = saved.as_array()?;
    let mut choices = [0; LOOK_CHOICES];
    if positions.len() != LOOK_CHOICES {
        return None;
    }
    for (choice, position) in choices.iter_mut().zip(positions) {
        *choice = u8::try_from(position.as_u64()?).ok()?;
    }
    let look = PlayerLook::of_choices(choices);
    look_in_lists(&look).then_some(look)
}

/// Whether every choice of `look` is a row of its character-creation list that a saved creation
/// look can name: a gender of [`GENDERS`], a face of the gender's race list (not a male `Chroma`
/// row) and each other choice below its list's rows.
pub fn look_in_lists(look: &PlayerLook) -> bool {
    let choices = look.choices();
    let race_rows = if look.is_female() {
        FEMALE_RACES
    } else {
        MALE_RACES
    };
    usize::from(look.gender) < GENDERS.len()
        && look.race < race_rows
        && (look.is_female() || !MALE_CHROMA_ROWS.contains(&look.race))
        && choices[2..]
            .iter()
            .zip(CHOICE_LISTS)
            .all(|(choice, list)| *choice < list.rows)
}

/// The backstory id that the character's archetype pick saved (for example `Archetype_Mystic`),
/// from its stored appearance JSON (starter-kit note, section 6). `None` when the settings are
/// missing or have no backstory.
pub fn saved_backstory(appearance: &serde_json::Value) -> Option<String> {
    let root = saved_visuals(appearance)?;
    let backstory = root
        .child(lowercase_crc32(BACKSTORY_NAME))?
        .as_string()
        .ok()?;
    (!backstory.is_empty()).then(|| backstory.to_owned())
}

/// The JSON key of the character level in the creation settings.
const CURRENT_LEVEL_KEY: &[u8] = b"\"currentLevel\":";

/// The character's `PublishedData` for the character select screen (character-select note): the
/// stored creation settings with `currentLevel` set to `level` and, when the character has one,
/// its worn armor `look` in place of the creation look ([`with_worn_look`]), in the same form
/// (base64 of zlib data of the JSON). The screen draws the character from its `visualsBlob`;
/// without it the character is a blank body. `None` when the settings are missing or have no
/// level.
pub fn published_data(
    appearance: &serde_json::Value,
    level: u32,
    look: Option<&[u32]>,
) -> Option<String> {
    let mut text = inflated(appearance.get(CREATION_PARAMS_KEY)?.as_str()?)?;
    if let Some(worn) = look.and_then(|look| with_worn_look(&text, look)) {
        text = worn;
    }
    let start = text
        .windows(CURRENT_LEVEL_KEY.len())
        .position(|window| window == CURRENT_LEVEL_KEY)?
        + CURRENT_LEVEL_KEY.len();
    let digits = text[start..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit() || **byte == b'-')
        .count();
    if digits == 0 {
        return None;
    }
    text.splice(start..start + digits, level.to_string().into_bytes());
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&text).ok()?;
    Some(BASE64.encode(&encoder.finish().ok()?))
}

/// The creation settings JSON `text` with its armor slot entries showing `look` (one CRC-32 per
/// [`LOOK_SLOT_NAMES`] slot): each slot's appearance CRC is set, a slot of [`NO_APPEARANCE`] is
/// left out, and a slot the settings lack takes the shape of their first entry. `None` when the
/// look has another length, the blob does not read, or it has no slot list to follow.
fn with_worn_look(text: &[u8], look: &[u32]) -> Option<Vec<u8>> {
    if look.len() != LOOK_SLOT_NAMES.len() {
        return None;
    }
    let start = text
        .windows(VISUALS_BLOB_START.len())
        .position(|window| window == VISUALS_BLOB_START)?
        + VISUALS_BLOB_START.len();
    let mut end = start;
    while *text.get(end)? != b'"' {
        end += if text[end] == b'\\' { 2 } else { 1 };
    }
    let quoted: String = text[start - 1..=end]
        .iter()
        .map(|byte| char::from(*byte))
        .collect();
    let blob: Vec<u8> = serde_json::from_str::<String>(&quoted)
        .ok()?
        .chars()
        .map(|unit| u8::try_from(unit).ok())
        .collect::<Option<_>>()?;
    let mut root = parse_object_stream(&blob).ok()?;
    let list = root
        .children
        .iter_mut()
        .find(|child| child.name_crc == Some(SLOT_LIST))?;
    let template = list
        .children
        .iter()
        .find(|entry| entry.name_crc == Some(SLOT_ENTRY))?
        .clone();
    let mut entries = Vec::new();
    for (name, crc) in LOOK_SLOT_NAMES.iter().zip(look) {
        if *crc == NO_APPEARANCE {
            continue;
        }
        let mut entry = list
            .children
            .iter()
            .find(|entry| slot_name(entry) == Some(name.as_bytes()))
            .unwrap_or(&template)
            .clone();
        child_mut(&mut entry, SLOT_NAME)?.value = name.as_bytes().to_vec();
        let item = child_mut(&mut entry, SLOT_ITEM)?;
        child_mut(child_mut(item, ITEM_APPEARANCE)?, APPEARANCE_CRC)?.value =
            crc.to_be_bytes().to_vec();
        entries.push(entry);
    }
    list.children
        .retain(|child| child.name_crc != Some(SLOT_ENTRY));
    list.children.extend(entries);
    let mut written = text[..start].to_vec();
    written.extend(escaped(&write_object_stream(&root).ok()?));
    written.extend(&text[end..]);
    Some(written)
}

/// The slot name of an armor slot entry.
fn slot_name(entry: &Element) -> Option<&[u8]> {
    entry
        .children
        .iter()
        .find(|child| child.name_crc == Some(SLOT_NAME))
        .map(|child| child.value.as_slice())
}

/// The child of `element` named `name_crc`.
fn child_mut(element: &mut Element, name_crc: u32) -> Option<&mut Element> {
    element
        .children
        .iter_mut()
        .find(|child| child.name_crc == Some(name_crc))
}

/// The JSON bytes of creation settings `params` (base64 of zlib data); its text is not UTF-8.
fn inflated(params: &str) -> Option<Vec<u8>> {
    let compressed = BASE64.decode(params.trim().as_bytes()).ok()?;
    let mut inflated = Vec::new();
    ZlibDecoder::new(compressed.as_slice())
        .take(MAX_PARAMS_BYTES)
        .read_to_end(&mut inflated)
        .ok()?;
    Some(inflated)
}

/// The root element of the `visualsBlob` in a stored appearance.
fn saved_visuals(appearance: &serde_json::Value) -> Option<Element> {
    visuals(appearance.get(CREATION_PARAMS_KEY)?.as_str()?)
}

/// The race row of `name` (`faceNN`) in the male or female race list.
fn race_position(male: bool, name: &str) -> Option<u8> {
    let face = name
        .strip_prefix(RACE_PREFIX)?
        .parse::<u8>()
        .ok()?
        .checked_sub(1)?;
    if !male {
        return (face < FEMALE_RACES).then_some(face);
    }
    let row = MALE_CHROMA_ROWS.iter().fold(
        face,
        |row, chroma| if row >= *chroma { row + 1 } else { row },
    );
    (row < MALE_RACES).then_some(row)
}

/// The row of `name` in `list`.
fn list_position(list: ChoiceList, name: &str) -> Option<u8> {
    let row = match list.numbering {
        Numbering::NoneFirst if name.eq_ignore_ascii_case(NONE_ROW) => 0,
        Numbering::NoneFirst => number_after(name, list.prefix)?,
        Numbering::FromOne => number_after(name, list.prefix)?.checked_sub(1)?,
    };
    (row < list.rows).then_some(row)
}

/// The number in `name` after `prefix`, without the hair suffix.
fn number_after(name: &str, prefix: &str) -> Option<u8> {
    let rest = name.strip_prefix(prefix)?;
    rest.strip_suffix(HAIR_SUFFIX).unwrap_or(rest).parse().ok()
}

/// The root element of the `visualsBlob` of creation settings `params`.
fn visuals(params: &str) -> Option<Element> {
    let text: String = inflated(params)?.into_iter().map(char::from).collect();
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let blob: Vec<u8> = json
        .get(VISUALS_BLOB_KEY)?
        .as_str()?
        .chars()
        .map(|unit| u8::try_from(unit).ok())
        .collect::<Option<_>>()?;
    parse_object_stream(&blob).ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use nw_rep_client::creation::{
        MALE_NAMES, bot_creation_params, creation_params, names, params_of_root,
    };

    /// Their list positions (player-appearance note, section 2).
    const MALE_LOOK: [u8; LOOK_CHOICES] = [0, 5, 0, 65, 44, 4, 4, 11, 0, 6, 26, 14];
    /// A value with bytes that are not UTF-8 and need JSON escapes, like the saved item ids.
    const RAW_VALUE: [u8; 4] = [0x88, 0x00, b'"', 0xff];
    /// A child that is not a look choice.
    const OTHER_CHILD: &str = "equipment";
    fn params(children: &[(&str, Vec<u8>)]) -> String {
        creation_params(children).expect("params")
    }

    fn appearance(params: String) -> serde_json::Value {
        serde_json::json!({ "Name": "Test", CREATION_PARAMS_KEY: params })
    }

    /// The stored create request of the live test character.
    pub(crate) fn saved_appearance() -> serde_json::Value {
        appearance(params(&names(&MALE_NAMES)))
    }

    /// The JSON text of `published` data.
    pub(crate) fn published_text(published: &str) -> Vec<u8> {
        inflated(published).expect("inflate")
    }

    #[test]
    fn published_data_is_the_saved_settings_at_the_level() {
        const LEVEL: u32 = 1;
        let saved = saved_appearance();
        let published = published_data(&saved, LEVEL, None).expect("published");
        let text = published_text(&published);
        let level = br#""currentLevel":1}"#;
        assert!(text.ends_with(level), "the level is written in");
        let again = appearance(published);
        assert_eq!(saved_look(&again), saved_look(&saved), "the look stays");
        assert_eq!(published_data(&serde_json::json!({}), LEVEL, None), None);
    }

    /// The CRC-32 of `m_Archetype_Sellsword_gloves`, a creation look slot.
    const CREATION_GLOVES: u32 = 0xc3d5_0a8f;
    /// The CRC-32 of `m_DynastyWarriorHeavy_Chest`, a retail published chest.
    const WORN_CHEST: u32 = 0x49ee_1aec;

    /// An armor slot entry as the creation settings write it.
    fn slot_entry(name: &str, crc: u32) -> Element {
        Element::with_children(
            SLOT_ENTRY,
            vec![
                Element::with_value(SLOT_NAME, name.as_bytes().to_vec()),
                Element::with_children(
                    SLOT_ITEM,
                    vec![Element::with_children(
                        ITEM_APPEARANCE,
                        vec![Element::with_value(
                            APPEARANCE_CRC,
                            crc.to_be_bytes().to_vec(),
                        )],
                    )],
                ),
            ],
        )
    }

    /// Saved settings of the live test character with a creation armor slot list.
    fn saved_with_slots(slots: Vec<Element>) -> serde_json::Value {
        let mut children: Vec<Element> = names(&MALE_NAMES)
            .into_iter()
            .map(|(name, value)| Element::with_value(lowercase_crc32(name), value))
            .collect();
        children.push(Element::with_children(SLOT_LIST, slots));
        let root = Element {
            children,
            ..Element::default()
        };
        appearance(params_of_root(&root).expect("params"))
    }

    /// The armor slots of published data: (slot name, appearance CRC).
    fn published_slots(published: String) -> Vec<(String, u32)> {
        let root = saved_visuals(&appearance(published)).expect("visuals");
        root.child(SLOT_LIST)
            .expect("slot list")
            .children_named(SLOT_ENTRY)
            .map(|entry| {
                let name = entry
                    .child(SLOT_NAME)
                    .expect("name")
                    .as_string()
                    .expect("text");
                let crc = entry
                    .child(SLOT_ITEM)
                    .and_then(|item| item.child(ITEM_APPEARANCE))
                    .and_then(|look| look.child(APPEARANCE_CRC))
                    .expect("crc")
                    .as_u32()
                    .expect("u32");
                (name.to_owned(), crc)
            })
            .collect()
    }

    #[test]
    fn the_published_data_shows_the_worn_armor_in_place_of_the_creation_look() {
        let saved = saved_with_slots(vec![
            slot_entry("gloves", CREATION_GLOVES),
            slot_entry("shirt", CREATION_GLOVES),
        ]);
        let look = [
            NO_APPEARANCE,
            WORN_CHEST,
            NO_APPEARANCE,
            CREATION_GLOVES,
            NO_APPEARANCE,
        ];
        let published = published_data(&saved, 1, Some(&look)).expect("published");
        assert_eq!(
            published_slots(published),
            vec![
                ("shirt".to_owned(), WORN_CHEST),
                ("pants".to_owned(), CREATION_GLOVES)
            ],
            "the chest is set, the bare gloves slot is left out, the pants take an entry's shape"
        );
        let unchanged = published_data(&saved, 1, None).expect("published");
        assert_eq!(
            published_slots(unchanged),
            vec![
                ("gloves".to_owned(), CREATION_GLOVES),
                ("shirt".to_owned(), CREATION_GLOVES)
            ],
            "without a saved look the creation look stays"
        );
        assert_eq!(
            published_data(&saved, 1, Some(&look[..2])),
            published_data(&saved, 1, None),
            "a look of another length is not used"
        );
    }

    #[test]
    fn a_blob_without_a_slot_list_keeps_its_look() {
        let saved = saved_appearance();
        let look = [WORN_CHEST; LOOK_SLOT_NAMES.len()];
        assert_eq!(
            published_data(&saved, 1, Some(&look)),
            published_data(&saved, 1, None)
        );
    }

    #[test]
    fn the_saved_names_become_list_positions() {
        let mut children = names(&MALE_NAMES);
        children.push((OTHER_CHILD, RAW_VALUE.to_vec()));
        let look = saved_look(&appearance(params(&children))).expect("look");
        assert_eq!(look.choices(), MALE_LOOK);
    }

    #[test]
    fn a_female_face_has_no_chroma_rows() {
        let mut names_of = MALE_NAMES;
        names_of[0] = "Female";
        names_of[1] = "face12";
        let look = saved_look(&appearance(params(&names(&names_of)))).expect("look");
        assert_eq!((look.gender, look.race), (1, 11));
    }

    #[test]
    fn male_faces_skip_the_chroma_rows() {
        assert_eq!(race_position(true, "face03"), Some(2));
        assert_eq!(race_position(true, "face04"), Some(4));
        assert_eq!(race_position(true, "face10"), Some(10));
        assert_eq!(race_position(true, "face11"), Some(12));
        assert_eq!(race_position(true, "face29"), Some(MALE_RACES - 1));
        assert_eq!(race_position(true, "face30"), None);
        assert_eq!(race_position(false, "face30"), Some(FEMALE_RACES - 1));
        assert_eq!(race_position(false, "face00"), None);
    }

    #[test]
    fn a_name_outside_its_list_gives_no_look() {
        let mut names_of = MALE_NAMES;
        names_of[3] = "hairstyle72m";
        assert_eq!(saved_look(&appearance(params(&names(&names_of)))), None);
        names_of[3] = "None";
        assert_eq!(
            saved_look(&appearance(params(&names(&names_of)))).map(|look| look.hairstyle),
            Some(0),
            "the first hair row is None"
        );
    }

    #[test]
    fn a_barber_change_overrides_the_creation_look() {
        // The look after the first retail barber change: female, race 28.
        const CHANGED: [u8; LOOK_CHOICES] = [1, 28, 0, 0, 0, 26, 27, 0, 0, 0, 0, 4];
        let mut stored = saved_appearance();
        stored[CHANGED_LOOK_KEY] = serde_json::json!(CHANGED);
        assert_eq!(
            saved_look(&stored).map(|look| look.choices()),
            Some(CHANGED)
        );
        let mut outside = CHANGED;
        outside[1] = FEMALE_RACES;
        stored[CHANGED_LOOK_KEY] = serde_json::json!(outside);
        assert_eq!(saved_look(&stored), None, "a face outside the female list");
        stored[CHANGED_LOOK_KEY] = serde_json::json!([1, 2, 3]);
        assert_eq!(saved_look(&stored), None, "not twelve positions");
    }

    #[test]
    fn a_look_is_in_its_lists_unless_a_choice_is_past_its_rows_or_a_chroma_face() {
        let male = PlayerLook::of_choices(MALE_LOOK);
        assert!(look_in_lists(&male));
        for (child, outside) in [(0, 2), (1, MALE_RACES), (1, MALE_CHROMA_ROWS[0]), (3, 72)] {
            let mut choices = MALE_LOOK;
            choices[child] = outside;
            assert!(
                !look_in_lists(&PlayerLook::of_choices(choices)),
                "{child} {outside}"
            );
        }
        let mut female = MALE_LOOK;
        female[0] = 1;
        female[1] = MALE_CHROMA_ROWS[0];
        assert!(
            look_in_lists(&PlayerLook::of_choices(female)),
            "a female face list has no chroma rows"
        );
    }

    #[test]
    fn a_test_character_saves_its_archetype_and_look() {
        const PICK: &str = "Archetype_Mystic";
        let saved = appearance(bot_creation_params(PICK).expect("params"));
        assert_eq!(saved_backstory(&saved).as_deref(), Some(PICK));
        assert_eq!(saved_look(&saved), Some(PlayerLook::of_choices(MALE_LOOK)));
    }

    #[test]
    fn the_archetype_pick_is_the_saved_backstory() {
        const PICK: &str = "Archetype_Mystic";
        let mut children = names(&MALE_NAMES);
        children.push((BACKSTORY_NAME, PICK.as_bytes().to_vec()));
        let saved = appearance(params(&children));
        assert_eq!(saved_backstory(&saved).as_deref(), Some(PICK));
        assert_eq!(
            saved_backstory(&appearance(params(&names(&MALE_NAMES)))),
            None
        );
        let empty = vec![(BACKSTORY_NAME, Vec::new())];
        assert_eq!(saved_backstory(&appearance(params(&empty))), None);
        assert_eq!(saved_backstory(&serde_json::json!({})), None);
    }

    #[test]
    fn missing_or_broken_settings_give_no_look() {
        assert_eq!(saved_look(&serde_json::json!({})), None);
        assert_eq!(
            saved_look(&serde_json::json!({ CREATION_PARAMS_KEY: "{}" })),
            None
        );
        let without_race: Vec<_> = names(&MALE_NAMES)
            .into_iter()
            .filter(|(name, _)| *name != RACE_NAME)
            .collect();
        assert_eq!(saved_look(&appearance(params(&without_race))), None);
    }
}
