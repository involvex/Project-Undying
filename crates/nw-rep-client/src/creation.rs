// SPDX-License-Identifier: AGPL-3.0-or-later
//! The creation settings a client writes when it creates a character (player-appearance note,
//! section "Saved look"): the `CharacterCreationParams` text of `CreateCharacter`, base64 of zlib
//! data. The data is JSON written byte by byte (bytes above `0x7f` are not UTF-8), and its
//! `visualsBlob` string holds a binary ObjectStream with one string child per look choice, keyed
//! by the lowercase CRC-32 of a short name (`gender`, `race`, `skintone`, ...). The lists of the
//! choices are the client's character-creation database
//! (`sharedassets/genericassets/character/charactercreationdatabase/` in
//! `SharedDataStrm-part7.pak`); the login reads a saved look back by them.

use std::io::Write;

use data_encoding::BASE64;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use nw_formats::objectstream::{Element, lowercase_crc32, write_object_stream};
use nw_messages::LOOK_CHOICES;

/// How the names of one list map to positions.
#[derive(Debug, Clone, Copy)]
pub enum Numbering {
    /// `<prefix>N` is row `N - 1`.
    FromOne,
    /// Row 0 is `none`; `<prefix>N` is row `N`.
    NoneFirst,
}

/// One list of look choices.
#[derive(Debug, Clone, Copy)]
pub struct ChoiceList {
    /// The ObjectStream child name of the choice.
    pub name: &'static str,
    /// The text before the number in a row name.
    pub prefix: &'static str,
    /// How its row names map to positions.
    pub numbering: Numbering,
    /// Rows in the list.
    pub rows: u8,
}

impl ChoiceList {
    const fn new(name: &'static str, prefix: &'static str, numbering: Numbering, rows: u8) -> Self {
        Self {
            name,
            prefix,
            numbering,
            rows,
        }
    }
}

/// The lists of the look choices after gender and race, in [`nw_messages::PlayerLook`] child order.
pub const CHOICE_LISTS: [ChoiceList; LOOK_CHOICES - 2] = [
    ChoiceList::new("skintone", "skin", Numbering::FromOne, 10),
    ChoiceList::new("hairstyle", "hairstyle", Numbering::NoneFirst, 72),
    ChoiceList::new("facialhair", "facialhair", Numbering::NoneFirst, 69),
    ChoiceList::new("haircolor", "haircolor", Numbering::FromOne, 30),
    ChoiceList::new("facialhaircolor", "haircolor", Numbering::FromOne, 30),
    ChoiceList::new("eyecolor", "eyecolor", Numbering::FromOne, 20),
    ChoiceList::new("facemark", "facemark", Numbering::NoneFirst, 7),
    ChoiceList::new("scar", "scar", Numbering::NoneFirst, 11),
    ChoiceList::new("tattoo", "tattoo", Numbering::NoneFirst, 62),
    ChoiceList::new("tattoocolor", "tattoocolor", Numbering::FromOne, 15),
];
/// The ObjectStream child name of gender.
pub const GENDER_NAME: &str = "gender";
/// The ObjectStream child name of race.
pub const RACE_NAME: &str = "race";
/// The ObjectStream child name of the archetype pick: a backstory id.
pub const BACKSTORY_NAME: &str = "backstory";

/// ObjectStream bytes as the client writes them in a JSON string: byte by byte, with the bytes
/// below [`ESCAPE_BELOW`], the quote and the backslash as `\u` escapes.
pub fn escaped(blob: &[u8]) -> Vec<u8> {
    let mut json = Vec::with_capacity(blob.len());
    for byte in blob {
        if *byte < ESCAPE_BELOW || *byte == b'"' || *byte == b'\\' {
            json.extend(format!("\\u{byte:04x}").bytes());
        } else {
            json.push(*byte);
        }
    }
    json
}

/// The saved names of the live test character, in [`nw_messages::PlayerLook`] child order: the
/// look of the characters the test client creates with an archetype pick
/// ([`bot_creation_params`]).
pub const MALE_NAMES: [&str; LOOK_CHOICES] = [
    "Male",
    "face05",
    "skin01",
    "hairstyle65m",
    "facialhair44m",
    "haircolor5",
    "haircolor5",
    "eyecolor12",
    "none",
    "scar6",
    "tattoo26",
    "tattoocolor15",
];
/// Bytes below this one go in the JSON string as `\u` escapes, as the client writes them.
const ESCAPE_BELOW: u8 = 0x20;

/// The children of the look `names`, in [`nw_messages::PlayerLook`] child order.
pub fn names(names: &[&str]) -> Vec<(&'static str, Vec<u8>)> {
    [GENDER_NAME, RACE_NAME]
        .into_iter()
        .chain(CHOICE_LISTS.iter().map(|list| list.name))
        .zip(names)
        .map(|(child, name)| (child, name.as_bytes().to_vec()))
        .collect()
}

/// Creation settings as the client writes them, with the ObjectStream children `children`: the
/// ObjectStream bytes as one JSON string, byte by byte, in zlib and base64. `None` when the
/// stream does not write.
pub fn creation_params(children: &[(&str, Vec<u8>)]) -> Option<String> {
    let root = Element {
        children: children
            .iter()
            .map(|(name, value)| Element::with_value(lowercase_crc32(name), value.clone()))
            .collect(),
        ..Element::default()
    };
    params_of_root(&root)
}

/// Creation settings as the client writes them, with the ObjectStream `root`.
pub fn params_of_root(root: &Element) -> Option<String> {
    let blob = write_object_stream(root).ok()?;
    let mut json = br#"{"currency":0,"visualsBlob":""#.to_vec();
    json.extend(escaped(&blob));
    json.extend(br#"","position":{"x":0.0,"y":0.0,"z":0.0},"currentLevel":0}"#);
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(&json).ok()?;
    Some(BASE64.encode(&encoder.finish().ok()?))
}

/// The creation settings of a test character: the live test character's look and the
/// archetype pick `backstory` (`Archetype_Mystic`), so that it starts with that archetype's
/// starter kit as a player does.
pub fn bot_creation_params(backstory: &str) -> Option<String> {
    let mut children = names(&MALE_NAMES);
    children.push((BACKSTORY_NAME, backstory.as_bytes().to_vec()));
    creation_params(&children)
}
