// SPDX-License-Identifier: AGPL-3.0-or-later
//! The raycast state of a player's spell place (`m_spawnPosState` of its `MagicComponent`), told
//! to its own client.
//!
//! The client never finds the place itself: it starts a placed spell once the server told it
//! [`SpellPlace::Passed`], in the first record whose input head names that bundle or a newer one
//! ([`nw_messages::InputHead::newest_bundle`]). Observed: 20 of 20 bow shots of a retail
//! recording. So the script of the server gets the answer in that record too.
//!
//! Observed (3 retail recordings): the aim alone keeps [`SpellPlace::Pending`] (87 to 2,867 ms),
//! the ask for the place turns it to [`SpellPlace::Passed`], the cast turns it back to
//! [`SpellPlace::None`], and each change goes out again until the client has it.
//!
//! Observed (client code): the ask for the place (`FUN_14488ea20`) names its spell, and the cast
//! (`FUN_14679ee80`) starts a spell at that place only when the state is [`SpellPlace::Passed`]
//! and the place is of that same spell; else at its caster.

use nw_messages::BundleMember;
use nw_messages::player_components::spell_place_member;
use nw_sim_core::slayer_script::components::SpellPlace;

/// The raycast state of one player's spell place.
#[derive(Debug, Default)]
pub(super) struct ToldSpellPlace {
    state: SpellPlace,
    /// The first bundle that told the client `state`.
    told_in: Option<u64>,
    /// The client does not have `state` yet.
    tells: bool,
    /// The script does not have `state` yet.
    answers: bool,
    /// The newest input record and the newest bundle its client had, when it named one.
    client: Option<(u16, u64)>,
    /// The spell the script asked the place for, by the CRC-32 of its lowercase id, while the
    /// place is [`SpellPlace::Passed`].
    spell: Option<u32>,
    /// The spells cast at the place since [`ToldSpellPlace::take_casts_at_place`], in order.
    casts_at_place: Vec<u32>,
}

impl ToldSpellPlace {
    fn set(&mut self, state: SpellPlace) {
        if self.state != state {
            self.state = state;
            self.told_in = None;
            self.tells = true;
        }
    }

    /// An input came: its newest record, and the newest bundle the client had then.
    pub(super) fn note_input(&mut self, record: u16, newest_bundle: Option<u64>) {
        self.client = newest_bundle.map(|bundle| (record, bundle));
    }

    /// The aim of a spell starts.
    pub(super) fn aim(&mut self) {
        self.set(SpellPlace::Pending);
        self.answers = false;
    }

    /// The script asked for the place of a spell, and the ray went as `found`.
    pub(super) fn found(&mut self, found: SpellPlace) {
        self.set(found);
        self.answers = true;
        self.spell = None;
    }

    /// The script asked for the place of spell `spell` (CRC-32 of its lowercase id), and the ray
    /// went as `found`.
    pub(super) fn found_for(&mut self, spell: u32, found: SpellPlace) {
        self.found(found);
        self.spell = (found == SpellPlace::Passed).then_some(spell);
    }

    /// The aim ends. A place the script has stays while the loadout is closed
    /// (`FUN_14488f0f0`).
    pub(super) fn aim_ends(&mut self, loadout_open: bool) {
        let script_has_it = self.state == SpellPlace::Passed && !self.answers;
        if self.state != SpellPlace::None && (!script_has_it || loadout_open) {
            self.reset();
        }
    }

    /// Spell `spell` (CRC-32 of its lowercase id) was cast: the place is used up. The cast starts
    /// at that place when it passed for that same spell (`FUN_14679ee80`).
    pub(super) fn cast(&mut self, spell: u32) {
        if self.state == SpellPlace::Passed {
            if self.spell == Some(spell) {
                self.casts_at_place.push(spell);
            }
            self.found(SpellPlace::None);
        }
    }

    /// The spells cast at the place since the last call, in order.
    pub(super) fn take_casts_at_place(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.casts_at_place)
    }

    /// No spell has a place, and the script knows it.
    pub(super) fn reset(&mut self) {
        self.set(SpellPlace::None);
        self.answers = false;
    }

    /// The answer the script gets in input record `record`: at once when the place is used up,
    /// else in the first record its client made with the answer. A client that names no bundle
    /// is not held back.
    pub(super) fn take_answer(&mut self, record: u16) -> Option<SpellPlace> {
        let has = self.state == SpellPlace::None
            || self
                .client
                .is_none_or(|(newest, _)| newest == record && self.client_has());
        (self.answers && has).then(|| {
            self.answers = false;
            self.state
        })
    }

    fn client_has(&self) -> bool {
        self.told_in
            .zip(self.client)
            .is_some_and(|(told_in, (_, newest))| newest >= told_in)
    }

    /// The state for the next own state, which goes out in bundle `bundle`, until the client has
    /// it. The first card (`first`) tells [`SpellPlace::None`] by itself.
    pub(super) fn take_member(&mut self, first: bool, bundle: u64) -> Option<BundleMember> {
        if first {
            self.told_in = None;
            self.tells = self.state != SpellPlace::None;
            return None;
        }
        if self.client.is_none() && self.told_in.is_some() || self.client_has() {
            self.tells = false;
        }
        self.tells.then(|| {
            self.told_in.get_or_insert(bundle);
            spell_place_member(self.state as i32)
        })
    }
}

#[cfg(test)]
mod tests {
    use nw_messages::MemberState;

    use super::*;

    /// The spell of the bow shot, by the CRC-32 of its lowercase id (made up: the test is about
    /// the records and bundles).
    const SHOT: u32 = 0x5107;

    fn body(member: Option<BundleMember>) -> Option<String> {
        member.map(|member| match member.state {
            MemberState::Recorded { body, .. } => {
                body.iter().map(|byte| format!("{byte:02x}")).collect()
            }
            other => panic!("{other:?}"),
        })
    }

    /// Retail bow shot of record 2470 (2026-09, unix ms 1789671627235): the click is record
    /// 2467, bundle 5605 tells the place, record 2469 still names bundle 5604, and the shot
    /// starts in record 2470, which names 5606.
    #[test]
    fn a_placed_spell_starts_in_the_first_record_that_has_its_place() {
        const AIMED: &str = "010100000001";
        const PLACED: &str = "010100000002";
        const USED_UP: &str = "010100000000";
        let mut place = ToldSpellPlace::default();
        place.note_input(2466, Some(5597));
        assert_eq!(body(place.take_member(false, 5598)), None);
        place.aim();
        assert_eq!(body(place.take_member(false, 5599)), Some(AIMED.into()));
        assert_eq!(place.take_answer(2467), None, "the aim has no answer");
        place.found_for(SHOT, SpellPlace::Passed);
        assert_eq!(body(place.take_member(false, 5605)), Some(PLACED.into()));
        for (record, newest) in [(2468, 5602), (2469, 5604)] {
            place.note_input(record, Some(newest));
            assert_eq!(place.take_answer(record), None, "record {record}");
        }
        assert_eq!(body(place.take_member(false, 5606)), Some(PLACED.into()));
        place.note_input(2470, Some(5606));
        assert_eq!(place.take_answer(2470), Some(SpellPlace::Passed));
        assert_eq!(place.take_answer(2471), None, "once");
        assert_eq!(body(place.take_member(false, 5609)), None);
        place.aim_ends(false);
        assert_eq!(body(place.take_member(false, 5610)), None);
        place.cast(SHOT);
        assert_eq!(body(place.take_member(false, 5620)), Some(USED_UP.into()));
        assert_eq!(place.take_answer(2478), Some(SpellPlace::None));
        assert_eq!(place.take_casts_at_place(), [SHOT]);
    }

    /// The client's cast (`FUN_14679ee80`, Observed in both sweeps and the machine code: it reads
    /// the state and the spell of the place) starts a spell at the place only when the place
    /// passed for that same spell; any other cast starts at its caster and still uses the place
    /// up, as our cast did before. Retail (ledger `20261002-184508-050`): the Null Chamber, whose
    /// script never asks for a place, opened at its caster's feet in 69 of 69 casts.
    #[test]
    fn only_the_spell_the_place_passed_for_starts_at_it() {
        /// `IceMagic_Spell_IceStorm`, whose script asks for its place (`FUN_142153f20`).
        const STORM: u32 = 0x3a6b_4342;
        /// `VoidGauntlet_NullChamber_AoE_BonusStamina`.
        const CHAMBER: u32 = 0x00bb_f129;
        let mut place = ToldSpellPlace::default();
        place.cast(CHAMBER);
        assert!(place.take_casts_at_place().is_empty(), "no place");
        place.found_for(STORM, SpellPlace::Passed);
        place.cast(CHAMBER);
        assert!(
            place.take_casts_at_place().is_empty(),
            "the place of another spell"
        );
        assert_eq!(place.take_answer(0), Some(SpellPlace::None), "used up");
        place.found_for(STORM, SpellPlace::Failed);
        place.cast(STORM);
        assert!(place.take_casts_at_place().is_empty(), "a failed place");
        place.found_for(STORM, SpellPlace::Passed);
        place.cast(STORM);
        assert_eq!(place.take_casts_at_place(), [STORM]);
        assert!(place.take_casts_at_place().is_empty(), "taken once");
    }

    /// An older record that came late in the same input was made before the newest one, so the
    /// bundle the head names does not count for it.
    #[test]
    fn an_older_record_of_an_input_does_not_have_the_place() {
        let mut place = ToldSpellPlace::default();
        place.note_input(9, Some(20));
        place.found(SpellPlace::Passed);
        assert!(place.take_member(false, 21).is_some());
        place.note_input(11, Some(21));
        assert_eq!(place.take_answer(10), None);
        assert_eq!(place.take_answer(11), Some(SpellPlace::Passed));
    }
}
