// SPDX-License-Identifier: AGPL-3.0-or-later
//! A body that hangs: it falls, swims, runs or is over the floor at one place and cannot leave
//! it. The bot first tries to get free ([`Recovery`]: it backs off, asks for the unstuck, then
//! takes another way), and stops there only when those fail too, for such a body can slow the
//! whole layer down (live 2026-12-24 08:05:12 UTC: two bodies that ran against a ruin of the
//! tutorial took 7 and 9 ms a record, 47 and 63 ms after 85 s, then the gateway went silent). One
//! stuck place must not end a run of hours. The watch counts only while the server talks to the
//! bot and the bot looks often: an own state that no message renews is old news (live
//! 2026-12-31 18:55:05 UTC: the server ran the body on at 6.3 m/s up to its last input record,
//! the gateway dropped the bot 2 s later for unacked frames, and the bot took its last state for
//! a run at one place for 10 s).

use nw_messages::InputPosition;
use nw_rep_client::own_state::KeptState;

use crate::body_state::{self, FALL, IDLE, JUMP, LAND, RUN, SWIM, WALK};
use crate::detour::DETOUR_FREE_M;

/// From this height of the feet over the floor (`distGround`, a byte over 10 m) a body in any
/// state hangs: 0.25 m, more than a rest on uneven ground (our choice).
pub(crate) const HANG_DISTANCE: u8 = 7;
/// How long the body stays at one place before the bot stops.
const HANG_MS: u64 = 10_000;
/// How far a body that hangs may move, m.
const HANG_ROOM_M: f32 = 0.25;
/// How far a body that runs against a wall may slide along it, m (live 2026-12-24 10:16:49 UTC: 1.9 m
/// to and fro at a closed door for 129 s; in that run of 15 min 2 m finds eight stuck places and
/// no fight or walk).
pub(crate) const RUN_ROOM_M: f32 = 2.0;
/// How long a body may hop at one place before the bot stops, ms: a bot that is stuck jumps to get
/// free, so its detours ([`crate::detour`]) and the unstuck after them come first.
pub(crate) const HOP_HANG_MS: u64 = 30_000;
/// The longest walk between two hops at one place, ms (Observed live 2026-12-26 00:49:19 UTC: one
/// frame of the walk state between the landing and the next run).
const HOP_WALK_MS: u64 = 500;
const MS_PER_S: u64 = 1_000;
/// How long the bot may hear no message, or look at its body no more, before the watch counts
/// none of it, ms (our choice: the gateway pings each client every second, and the bot looks
/// every frame).
const QUIET_MS: u64 = 1_000;
/// How far from the place of its last try a hang counts as a new one, m: as far as the detours
/// must bring the bot ([`DETOUR_FREE_M`]).
const RECOVERED_M: f32 = DETOUR_FREE_M;

/// What a bot whose body hangs tries before it stops, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// It turns round and walks back for one detour.
    BackOff,
    /// It asks for the retail unstuck.
    Unstuck,
    /// It closes the place on its way and asks for a way round it.
    NewWay,
}

/// The tries, in order ([`Recovery`]).
pub const RECOVERIES: [Recovery; 3] = [Recovery::BackOff, Recovery::Unstuck, Recovery::NewWay];

impl Recovery {
    /// Its name in the try lines.
    const fn name(self) -> &'static str {
        match self {
            Self::BackOff => "back off",
            Self::Unstuck => "unstuck",
            Self::NewWay => "new way",
        }
    }
}

/// Since when the body is at one place, and why the bot stopped.
#[derive(Debug, Default)]
pub struct Hang {
    /// Of a body that a state holds there.
    held: Stay,
    /// Of a body that runs and jumps there.
    hops: Stay,
    /// Since when the body walks, ms.
    walks_ms: Option<u64>,
    /// How many messages the bot had, and since when, ms.
    heard: Option<(u64, u64)>,
    /// When the bot last looked, ms.
    looked_ms: Option<u64>,
    /// Where the body hung when the bot last tried to get free, and how many tries it made there.
    tried: Option<(InputPosition, usize)>,
    /// The try the bot is to make now.
    due: Option<Recovery>,
    /// One line per try.
    tries: Vec<String>,
    why: Option<String>,
}

impl Hang {
    /// Looks at the own state `state`, after `messages` messages of the server in all: why the
    /// bot stops, once it hangs and its tries ([`Self::take_due`]) failed.
    pub fn look(&mut self, state: Option<&KeptState>, messages: u64, now_ms: u64) -> Option<&str> {
        let quiet = self.quiet(messages, now_ms);
        let Some((state, place)) = state.and_then(|state| Some((state, state.place?))) else {
            self.held.end();
            self.hops.end();
            return self.why();
        };
        if quiet {
            self.held.end();
            self.hops.end();
            return self.why();
        }
        let held_ms = if is_held(state) {
            self.held.at(place, room_of(state), now_ms)
        } else {
            self.held.end()
        };
        let hops_ms = if self.hops_on(state, now_ms) {
            self.hops.at(place, RUN_ROOM_M, now_ms)
        } else {
            self.hops.end()
        };
        let (does, limit_ms) = if held_ms > HANG_MS {
            ("hangs", HANG_MS)
        } else if hops_ms > HOP_HANG_MS {
            ("hops", HOP_HANG_MS)
        } else {
            return self.why();
        };
        let line = format!(
            "{does} in body state {:?} at ({:.2}, {:.2}, {:.2}), ground distance {:?}, for {} s",
            body_state::of(state),
            place.x,
            place.y,
            place.z(),
            state.ground_distance,
            limit_ms / MS_PER_S
        );
        let (at, made) = self
            .tried
            .filter(|(at, _)| stays(*at, place, RECOVERED_M))
            .unwrap_or((place, 0));
        if let Some(recovery) = RECOVERIES.get(made) {
            self.tried = Some((at, made + 1));
            self.due = Some(*recovery);
            self.tries
                .push(format!("try {} {}: {line}", made + 1, recovery.name()));
            self.held.end();
            self.hops.end();
            return None;
        }
        if self.why.is_none() {
            self.why = Some(line);
        }
        self.why()
    }

    /// The try the bot is to make now, once.
    pub fn take_due(&mut self) -> Option<Recovery> {
        self.due.take()
    }

    /// One line per try the bot made to get free.
    pub fn tries(&self) -> &[String] {
        &self.tries
    }

    /// Whether the bot heard no new message of the server, or did not look, for [`QUIET_MS`]
    /// before `now_ms`, with `messages` messages in all.
    fn quiet(&mut self, messages: u64, now_ms: u64) -> bool {
        let gap_ms = self
            .looked_ms
            .replace(now_ms)
            .map_or(0, |looked_ms| now_ms.saturating_sub(looked_ms));
        let heard_ms = match self.heard {
            Some((count, since_ms)) if count == messages => now_ms.saturating_sub(since_ms),
            _ => {
                self.heard = Some((messages, now_ms));
                0
            }
        };
        gap_ms > QUIET_MS || heard_ms > QUIET_MS
    }

    /// Why the bot stopped, once it did.
    pub fn why(&self) -> Option<&str> {
        self.why.as_deref()
    }

    /// Whether the body of `state` still runs or jumps: a short walk is a part of it.
    fn hops_on(&mut self, state: &KeptState, now_ms: u64) -> bool {
        let state = body_state::of(state);
        if state == Some(WALK) {
            let since_ms = *self.walks_ms.get_or_insert(now_ms);
            return now_ms.saturating_sub(since_ms) <= HOP_WALK_MS;
        }
        self.walks_ms = None;
        state.is_some_and(|state| [RUN, JUMP, FALL, LAND].contains(&state))
    }
}

/// The place a body stays at, and since when, ms.
#[derive(Debug, Default)]
struct Stay(Option<(InputPosition, u64)>);

impl Stay {
    /// The body is at `place` at `now_ms`: how long it is within `room_m` of there, ms.
    fn at(&mut self, place: InputPosition, room_m: f32, now_ms: u64) -> u64 {
        match self.0 {
            Some((at, since_ms)) if stays(at, place, room_m) => now_ms.saturating_sub(since_ms),
            _ => {
                self.0 = Some((place, now_ms));
                0
            }
        }
    }

    /// The body does something else: it stays nowhere, 0 ms.
    const fn end(&mut self) -> u64 {
        self.0 = None;
        0
    }
}

/// Whether a state holds the body at its place: a swim, a fall or a run there, or any state but
/// the rest over the floor. A body at rest stands on what is under it, also where the floor under
/// its middle is lower (live 2026-12-31 08:06:18 UTC in `nw_dungeon_windsward_00`: at rest, speed
/// 0, feet at 146.13 m on the edge of a step whose floor under them is 145.80 m, `floorat`).
fn is_held(state: &KeptState) -> bool {
    let body = body_state::of(state);
    body.is_some_and(|state| [SWIM, FALL, RUN].contains(&state))
        || body != Some(IDLE) && is_over_floor(state)
}

/// Whether the body of `state` is so high over the floor that it hangs once it stays there.
pub fn is_over_floor(state: &KeptState) -> bool {
    state
        .ground_distance
        .is_some_and(|distance| distance >= HANG_DISTANCE)
}

/// How far the body of `state` may move and still hang, m.
fn room_of(state: &KeptState) -> f32 {
    if body_state::of(state) == Some(RUN) {
        RUN_ROOM_M
    } else {
        HANG_ROOM_M
    }
}

fn stays(at: InputPosition, place: InputPosition, room_m: f32) -> bool {
    [at.x - place.x, at.y - place.y, at.z() - place.z()]
        .iter()
        .all(|moved| moved.abs() <= room_m)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A swing, which no hang and no hop has.
    const SWING: u64 = 10;
    const FRAME_MS: u64 = 50;

    fn body(state: u64, ground_distance: u8, x: f32) -> KeptState {
        KeptState {
            ground_distance: Some(ground_distance),
            place: InputPosition::from_metres(x, 363.8, 24.9),
            ..body_state::kept(state)
        }
    }

    /// The bot looks at `hang` every frame from `from_ms` to `to_ms`, with one new message a
    /// frame, at the body `at` gives for the time: when it first stops, and the tries it makes.
    fn watch(
        hang: &mut Hang,
        at: impl Fn(u64) -> KeptState,
        from_ms: u64,
        to_ms: u64,
    ) -> (Option<u64>, Vec<(u64, Recovery)>) {
        let mut tries = Vec::new();
        for now_ms in (from_ms..=to_ms).step_by(usize::try_from(FRAME_MS).expect("small")) {
            let stops = hang
                .look(Some(&at(now_ms)), now_ms / FRAME_MS, now_ms)
                .is_some();
            tries.extend(hang.take_due().map(|recovery| (now_ms, recovery)));
            if stops {
                return (Some(now_ms), tries);
            }
        }
        (None, tries)
    }

    /// When a body that goes through `round`, each state for its time, again and again at one
    /// place first stops the bot, within `for_ms`.
    fn stops_after(round: &[(u64, u64)], for_ms: u64) -> Option<u64> {
        let states: Vec<u64> = round
            .iter()
            .flat_map(|(state, time_ms)| {
                let frames = usize::try_from(time_ms / FRAME_MS).expect("small");
                std::iter::repeat_n(*state, frames)
            })
            .collect();
        let state_at = |now_ms: u64| {
            let frame = usize::try_from(now_ms / FRAME_MS).expect("small");
            body(states[frame % states.len()], 0, 1.0)
        };
        watch(&mut Hang::default(), state_at, 0, for_ms).0
    }

    /// When a bot whose watch sees a hang after `limit_ms` at one place stops: after a try per
    /// [`RECOVERIES`], each with a new watch from the frame after it.
    fn stop_after_tries(limit_ms: u64) -> u64 {
        let tries = u64::try_from(RECOVERIES.len()).expect("small");
        tries * (limit_ms + 2 * FRAME_MS) + limit_ms + FRAME_MS
    }

    #[test]
    fn a_body_that_hops_at_one_place_stops_after_its_detours_and_its_tries() {
        let hop = [(RUN, 1_000), (JUMP, 500), (LAND, 150), (WALK, 50)];
        let limit_ms = stop_after_tries(HOP_HANG_MS);
        assert_eq!(stops_after(&hop, 2 * limit_ms), Some(limit_ms));
    }

    #[test]
    fn a_body_that_fights_or_waits_at_one_place_does_not_hop() {
        let fight = [(RUN, 1_000), (SWING, 600)];
        assert_eq!(stops_after(&fight, 2 * HOP_HANG_MS), None);
        let wait = [(RUN, 1_000), (WALK, HOP_WALK_MS + 2 * FRAME_MS)];
        assert_eq!(stops_after(&wait, 2 * HOP_HANG_MS), None);
    }

    #[test]
    fn a_body_held_at_one_place_backs_off_asks_unstuck_takes_another_way_and_then_stops() {
        for (state, height) in [(SWIM, 0), (FALL, 0), (RUN, 0), (SWING, HANG_DISTANCE)] {
            let mut hang = Hang::default();
            let limit_ms = stop_after_tries(HANG_MS);
            let (stops, tries) = watch(&mut hang, |_| body(state, height, 1.0), 0, 2 * limit_ms);
            assert_eq!(stops, Some(limit_ms));
            let made: Vec<Recovery> = tries.iter().map(|(_, recovery)| *recovery).collect();
            assert_eq!(made, RECOVERIES);
            assert_eq!(
                tries[0].0,
                HANG_MS + FRAME_MS,
                "the first try at the old stop"
            );
            assert_eq!(hang.tries().len(), RECOVERIES.len());
            assert!(hang.tries()[0].starts_with("try 1 back off: hangs in body state"));
        }
    }

    #[test]
    fn a_hang_far_from_the_last_try_starts_the_tries_again() {
        let mut hang = Hang::default();
        let first_ms = HANG_MS + FRAME_MS;
        let (_, tries) = watch(&mut hang, |_| body(RUN, 0, 1.0), 0, first_ms);
        assert_eq!(tries, [(first_ms, Recovery::BackOff)]);
        let away = |_| body(RUN, 0, 1.0 + RECOVERED_M + 1.0);
        let from_ms = first_ms + FRAME_MS;
        let (stops, tries) = watch(&mut hang, away, from_ms, from_ms + HANG_MS + FRAME_MS);
        assert_eq!(stops, None);
        assert_eq!(tries, [(from_ms + HANG_MS + FRAME_MS, Recovery::BackOff)]);
    }

    #[test]
    fn a_body_that_no_message_renews_or_that_the_bot_did_not_look_at_does_not_hang() {
        let mut hang = Hang::default();
        let state = body(RUN, 0, 1.0);
        let mut stops_or_tries = |messages, now_ms| {
            let stops = hang.look(Some(&state), messages, now_ms).is_some();
            stops || hang.take_due().is_some()
        };
        for now_ms in (0..=4 * HANG_MS).step_by(usize::try_from(FRAME_MS).expect("small")) {
            assert!(!stops_or_tries(1, now_ms), "no message after the first");
        }
        let mut hang = Hang::default();
        let mut look = |now_ms| {
            let stops = hang.look(Some(&state), now_ms, now_ms).is_some();
            stops || hang.take_due().is_some()
        };
        assert!(!look(0));
        assert!(!look(HANG_MS + 1), "the bot did not look between");
    }

    #[test]
    fn a_body_that_slides_along_a_wall_hangs() {
        let slides = |state, room_m: f32| {
            let mut hang = Hang::default();
            let to_and_fro = |now_ms: u64| {
                let out = (now_ms / (HANG_MS / 2)) % 2 == 1;
                body(state, 0, if out { 1.0 + room_m } else { 1.0 })
            };
            let (_, tries) = watch(&mut hang, to_and_fro, 0, HANG_MS + FRAME_MS);
            !tries.is_empty()
        };
        assert!(slides(RUN, RUN_ROOM_M - 0.1));
        assert!(!slides(RUN, RUN_ROOM_M + 0.1));
        assert!(!slides(SWIM, RUN_ROOM_M - 0.1));
    }

    #[test]
    fn a_body_at_rest_on_the_edge_of_a_step_does_not_hang() {
        let mut hang = Hang::default();
        let rest = |_| body(IDLE, HANG_DISTANCE + 1, 1.0);
        assert_eq!(watch(&mut hang, rest, 0, 2 * HANG_MS), (None, Vec::new()));
    }

    #[test]
    fn the_stop_line_names_the_ground_distance() {
        let mut hang = Hang::default();
        let limit_ms = stop_after_tries(HANG_MS);
        watch(&mut hang, |_| body(SWING, HANG_DISTANCE, 1.0), 0, limit_ms);
        let why = hang.why().expect("it hangs");
        assert!(
            why.contains(&format!("ground distance Some({HANG_DISTANCE})")),
            "{why}"
        );
    }

    #[test]
    fn a_body_that_moves_or_stands_does_not_hang() {
        let mut hang = Hang::default();
        // A metre a second.
        let moves = |now_ms: u64| {
            let state = if now_ms < HANG_MS { SWIM } else { SWING };
            let metres = u16::try_from(now_ms / MS_PER_S).expect("small");
            body(state, 0, 1.0 + f32::from(metres))
        };
        assert_eq!(watch(&mut hang, moves, 0, 3 * HANG_MS), (None, Vec::new()));
    }
}
