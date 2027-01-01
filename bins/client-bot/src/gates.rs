// SPDX-License-Identifier: AGPL-3.0-or-later
//! How a bot gets through a closed gate of a dungeon, a trial or a raid. The quest guide holds
//! the gates, levers, locks and pressure plates of the level script
//! ([`nw_formats::quest_guide::GuideGates`]): how a player works each one (from the game paks)
//! and what opens each gate (from retail captures). The server's state of the gate in view says
//! whether it is closed: its gatherable is whole until the gate opened.
//!
//! A gate's solids say in which state it stands in the way: most stand while whole, but a fog
//! wall of a boss arena may stand only once it is spent ([`shut_state`]). The bot measures how
//! far a gate is to its solids, as a wide fog wall holds the bot far from the gate's place.
//!
//! A gate also bars the way when the way map says that it holds a floor ahead
//! ([`nw_formats::way_map::HeldFloors`]): the floor of a light bridge stands only once its gate
//! is open, and the bridge may not be in view before then.
//!
//! At a closed gate on its way the bot does what opens it, in the guide's order: it uses the
//! gate, the lever or the lock (a lock may ask for a key, which the bot gets first), steps on the
//! plate, or wins the fight. Where no capture shows the opener, it uses the gate itself, and else
//! the levers and plates near it, the nearest first. A lever behind another closed gate comes
//! after that gate. What the bot tries stays out for a while; a gate that nothing opened is
//! reported.
//!
//! In the gorgon raid some gates open after a talk with Perseus, so the bot talks to him where he
//! stands near its way ([`PERSEUS`]), once in a run and with no wait where he is not in view.

use std::collections::{BTreeMap, BTreeSet};

use nw_formats::objectstream::lowercase_crc32;
use nw_formats::quest_guide::{GateOpener, GateState, GateWork, GuideGate, GuideGates};
use nw_messages::client_input::TALK_KIND;
use nw_messages::conversation_client::{FINISHED_TOPICS_TYPE_INDEX, REQUEST_TOPIC_TYPE_INDEX};
use nw_messages::{DEPLETED_GATHERABLE, HEALTHY_GATHERABLE, LOCKED_GATHERABLE};

use crate::brain::distance;
use crate::errand::{Errands, OBJECT_MATCH_M, ObjectUse, Scene};
use crate::quest::{QuestNext, TOPIC_RECIPE, flat};
use crate::sends::Fill;
use crate::world::World;

/// A closed gate this near the bot is one it stands at, m.
pub const GATE_AHEAD_M: f32 = 8.0;
/// A gate whose place is this near the way ahead bars it, m: the place is the gate's hinge or
/// its middle, and the wide ones are about 8 m.
const GATE_WIDTH_M: f32 = 4.0;
/// Where the opener is not known, a lever or a plate this near the gate may be it, m.
const LEVER_NEAR_M: f32 = 60.0;
/// How near the middle of a plate the bot stands, m.
const PLATE_ARRIVE_M: f32 = 0.5;
/// How long the bot stands on a plate, and after a use, for the gate to open, ms: the longest
/// gather of a lever and the 8 s of the slowest gate.
const OPEN_WAIT_MS: u64 = 15_000;
/// How long the bot fights at an opener's place before it tries the next one, ms.
const FIGHT_WAIT_MS: u64 = 180_000;
/// How long what did not open a gate stays out, ms.
const TRY_AGAIN_MS: u64 = 300_000;

/// Perseus in the gorgon raid: the level id of his card in each chapter and the topic he talks
/// about there (`C10A_Perseus` topics). The level script opens `GateCh01Entry` and
/// `GateCh02MazeEntry` when his talk ends (`StateCh01Entry`, `FUN_140f96f00`; `StateCh02Perseus`,
/// `FUN_140f97590`); no gate is known for the third talk. Retail talks, topic pick:
/// `gorgon_arva_1` 1782930320572 and 1782932233307 ms, `gorgon_arva_2` 1782934427603 ms.
const PERSEUS: [(u64, &str); 3] = [
    (0x119e_109c_93bf_2e1a, "C10A_Perseus_1_a"),
    (0xb6f2_309d_a088_1ff8, "C10A_Perseus_2_a"),
    (0x5fd6_f03c_4a14_9dc8, "C10A_Perseus_3_a"),
];
const PERSEUS_NAME: &str = "@Raid_CutlassKeys00_Perseus";
/// The bot goes to him from this near, m: the retail players talked 6 to 10 m from a gate, and the
/// bot stops at most [`GATE_AHEAD_M`] before one.
const PERSEUS_NEAR_M: f32 = 20.0;
/// How long the bot tries to come to him before it goes on, ms.
const TALK_WAIT_MS: u64 = 30_000;

/// What the bot tries for the gates of one level script.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GateKeeper {
    /// The closed gates the bot opens, by name: the last one bars the way to a lever of the one
    /// before it.
    in_hand: Vec<String>,
    /// Since when the bot tries an opener, by its key, ms.
    since: BTreeMap<String, u64>,
    /// The openers that did not help, by key, and until when each stays out, ms.
    out: BTreeMap<String, u64>,
    /// The level ids of the cards of Perseus that the bot talked to.
    talked: BTreeSet<u64>,
    leads: BTreeSet<String>,
}

/// The distance of `place` from the walk through `here` and then `ahead`.
fn off_way(place: [f32; 2], here: [f32; 2], ahead: &[[f32; 2]]) -> f32 {
    std::iter::once(&here)
        .chain(ahead)
        .zip(ahead)
        .map(|(from, to)| {
            let along = [to[0] - from[0], to[1] - from[1]];
            let length_2 = along[0].mul_add(along[0], along[1] * along[1]);
            let share = if length_2 > 0.0 {
                let to_place = [place[0] - from[0], place[1] - from[1]];
                (to_place[0].mul_add(along[0], to_place[1] * along[1]) / length_2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let nearest = [
                along[0].mul_add(share, from[0]),
                along[1].mul_add(share, from[1]),
            ];
            distance(place, nearest)
        })
        .fold(f32::INFINITY, f32::min)
}

impl GateKeeper {
    /// Whether the bot is opening a gate.
    pub const fn at_work(&self) -> bool {
        !self.in_hand.is_empty()
    }

    /// The bot left the level script: each gate starts over in the next one.
    pub fn leave(&mut self) {
        self.in_hand.clear();
        self.since.clear();
        self.out.clear();
        self.talked.clear();
    }

    /// The step to Perseus and the talk with him; `None` when he is not near or the bot talked to
    /// him.
    fn talk_to_perseus(&mut self, errands: &mut Errands, scene: &Scene<'_>) -> Option<QuestNext> {
        let (id, topic, perseus) = PERSEUS
            .into_iter()
            .filter(|(id, _)| !self.talked.contains(id))
            .find_map(|(id, topic)| {
                let perseus = scene.world.nearest_of_id(id, scene.here)?;
                (distance(scene.here, flat(perseus.place)) <= PERSEUS_NEAR_M)
                    .then_some((id, topic, perseus))
            })?;
        let how = ObjectUse {
            recipe: TOPIC_RECIPE,
            kind: TALK_KIND,
            name: PERSEUS_NAME,
            gatherable: None,
            hold_ms: 0,
        };
        let fill = Fill::Topic(lowercase_crc32(topic));
        let topics = vec![
            (REQUEST_TOPIC_TYPE_INDEX, fill.clone()),
            (FINISHED_TOPICS_TYPE_INDEX, fill),
        ];
        let next = errands.use_object(scene, &perseus, how, topics).ok()?;
        if matches!(next, QuestNext::Play { .. }) {
            self.talked.insert(id);
            return Some(next);
        }
        self.try_for(topic.to_owned(), TALK_WAIT_MS, scene.now_ms, || next)
    }

    /// The step that opens the closed gate of `script` on the way `ahead` (east and north, m)
    /// from the bot's place, or the gate that holds a floor of it (`held`, by the CRC-32 of its
    /// lowercase name), until it is open; `None` when no gate bars it or nothing is left to try.
    pub fn step(
        &mut self,
        script: &GuideGates,
        errands: &mut Errands,
        scene: &Scene<'_>,
        ahead: &[[f32; 2]],
        held: &[u32],
    ) -> Option<QuestNext> {
        if let Some(talk) = self.talk_to_perseus(errands, scene) {
            return Some(talk);
        }
        self.in_hand.retain(|name| {
            gate_of(script, name).is_some_and(|gate| !is_open(script, gate, scene.world))
        });
        let ahead_of_bot = nearest(
            scene.here,
            script.gates.iter().filter(|gate| {
                let bar = bar_of(gate, scene.here);
                let in_view_ahead = gate.work != GateWork::Step
                    && distance(scene.here, bar) <= GATE_AHEAD_M
                    && off_way(bar, scene.here, ahead) <= GATE_WIDTH_M
                    && is_closed(script, gate, scene.world);
                let holds_way = held.contains(&lowercase_crc32(&gate.name))
                    && !scene.world.spent_at(gate.place, OBJECT_MATCH_M);
                (in_view_ahead || holds_way)
                    && !self.in_hand.contains(&gate.name)
                    && !self.is_out(&gate.name, scene.now_ms)
            }),
        );
        self.in_hand
            .extend(ahead_of_bot.map(|gate| gate.name.clone()));
        let barred = gate_of(script, self.in_hand.last()?)?;
        let next = self
            .open(script, barred, errands, scene, &mut Vec::new())
            .or_else(|| {
                // Its levers are used up: it takes some seconds to open.
                let key = barred.name.clone();
                self.try_for(key, OPEN_WAIT_MS, scene.now_ms, || QuestNext::Stand)
            });
        if next.is_none() {
            self.in_hand.pop();
            let [x, y, z] = barred.place;
            self.leads.insert(format!(
                "nothing the bot knows opens the gate {} at ({x:.0}, {y:.0}, {z:.0})",
                barred.name
            ));
        }
        next
    }

    /// The gates that stayed closed, one line each.
    pub fn leads(&self) -> impl Iterator<Item = &str> {
        self.leads.iter().map(String::as_str)
    }

    /// The next step to open `gate`; `asked` holds the names of the gates that wait for it.
    fn open(
        &mut self,
        script: &GuideGates,
        gate: &GuideGate,
        errands: &mut Errands,
        scene: &Scene<'_>,
        asked: &mut Vec<String>,
    ) -> Option<QuestNext> {
        if asked.contains(&gate.name) {
            return None;
        }
        asked.push(gate.name.clone());
        for opener in openers_of(script, gate) {
            let key = match &opener {
                GateOpener::Gate(name) => format!("{} {name}", gate.name),
                GateOpener::Fight([x, y, _]) => format!("{} {x} {y}", gate.name),
            };
            if self.is_out(&key, scene.now_ms) {
                continue;
            }
            let next = match &opener {
                GateOpener::Fight(place) => self.try_for(key, FIGHT_WAIT_MS, scene.now_ms, || {
                    QuestNext::Fight { at: flat(*place) }
                }),
                GateOpener::Gate(name) => gate_of(script, name)
                    .and_then(|lever| self.work(script, gate, lever, key, errands, scene, asked)),
            };
            if next.is_some() {
                return next;
            }
        }
        None
    }

    /// The next step to work `lever` for `gate`; `None` when it is spent or did not help.
    #[allow(
        clippy::too_many_arguments,
        reason = "one step of the search for an opener"
    )]
    fn work(
        &mut self,
        script: &GuideGates,
        gate: &GuideGate,
        lever: &GuideGate,
        key: String,
        errands: &mut Errands,
        scene: &Scene<'_>,
        asked: &mut Vec<String>,
    ) -> Option<QuestNext> {
        let is_own = lever.name == gate.name;
        // A lever that is used up or locked opens nothing now: the next opener does.
        if scene.world.spent_at(lever.place, OBJECT_MATCH_M) {
            return None;
        }
        let place = flat(lever.place);
        // A lever that another gate of the script locks: that gate first.
        if !is_own
            && lever.work == GateWork::None
            && lever.opened_by != [GateOpener::Gate(lever.name.clone())]
        {
            return self.open(script, lever, errands, scene, asked);
        }
        if let GateWork::Gather(gatherable) = &lever.work {
            return match errands.gather_at(scene, gatherable, lever.place) {
                Ok(QuestNext::Stand) => {
                    self.try_for(key, OPEN_WAIT_MS, scene.now_ms, || QuestNext::Stand)
                }
                Ok(next) => Some(next),
                Err(why) => {
                    self.leads
                        .insert(format!("{} for the gate {}: {why}", lever.name, gate.name));
                    None
                }
            };
        }
        // A plate, or a gate that opens for a player who comes to it.
        let arrive_m = if lever.work == GateWork::Step {
            PLATE_ARRIVE_M
        } else {
            OBJECT_MATCH_M
        };
        if distance(scene.here, place) > arrive_m && !self.since.contains_key(&key) {
            return Some(QuestNext::Walk {
                to: place.into(),
                arrive_m,
            });
        }
        self.try_for(key, OPEN_WAIT_MS, scene.now_ms, || QuestNext::Stand)
    }

    /// Whether the opener `key` did not help a while ago.
    fn is_out(&self, key: &str, now_ms: u64) -> bool {
        self.out.get(key).is_some_and(|until| now_ms < *until)
    }

    /// `next` while the opener `key` was not tried for `wait_ms`; then the opener stays out for
    /// [`TRY_AGAIN_MS`].
    fn try_for(
        &mut self,
        key: String,
        wait_ms: u64,
        now_ms: u64,
        next: impl FnOnce() -> QuestNext,
    ) -> Option<QuestNext> {
        if self.is_out(&key, now_ms) {
            return None;
        }
        let since_ms = *self.since.entry(key.clone()).or_insert(now_ms);
        if now_ms.saturating_sub(since_ms) < wait_ms {
            return Some(next());
        }
        self.since.remove(&key);
        self.out.insert(key, now_ms + TRY_AGAIN_MS);
        None
    }
}

/// The gate of `script` named `name`.
fn gate_of<'g>(script: &'g GuideGates, name: &str) -> Option<&'g GuideGate> {
    script.gates.iter().find(|gate| gate.name == name)
}

/// Whether `gate` of `script` bars the way in `world`: it is in its [`shut_state`] or locked, or a
/// later lever of its own openers is whole. Retail `EXP-The-Dynasty-Shipyard`: the keg by the Ebonscale door
/// spent at 183667 ms, the rockets in view at 183699 ms and used at 200363 ms, the blown door in
/// view at 203535 ms, the player through it at 210997 ms; the courtyard gates locked up to
/// 605314 ms.
fn is_closed(script: &GuideGates, gate: &GuideGate, world: &World) -> bool {
    let shut = gatherable_of(shut_state(gate));
    world
        .gatherable_at(gate.place, OBJECT_MATCH_M)
        .is_some_and(|state| state == shut || state == LOCKED_GATHERABLE)
        || gate.opened_by.iter().any(|opener| {
            matches!(opener, GateOpener::Gate(name) if *name != gate.name
                && gate_of(script, name)
                    .is_some_and(|lever| world.whole_at(lever.place, OBJECT_MATCH_M)))
        })
}

/// Whether `gate` of `script` is in view and open in `world`. A gate out of view may still be
/// closed.
fn is_open(script: &GuideGates, gate: &GuideGate, world: &World) -> bool {
    world.gatherable_at(gate.place, OBJECT_MATCH_M).is_some() && !is_closed(script, gate, world)
}

/// The state in which `gate` stands in the way. A gate that a player works is spent by the use,
/// so it is shut while whole; so is a gate whose whole state has solids, or whose solids are not
/// known. A gate that the level script sets and whose solids stand only once it is spent is shut
/// then. The Heartforge `BossFogwallTemp` has its solids only in the spent state: the level
/// script spends it when a player comes into the boss area and makes it whole again when the
/// fight ends (`heartforgescript`, state `StateDefeatBoss`). On our server it held a bot that
/// walked out of the arena while the fight still ran (director log 2026-12-31 20:01:36 to
/// 20:02:22 UTC). The Ebonscale powder kegs also have their solids only in the spent state, but
/// a player uses them and walks on past them (retail `EXP-The-Dynasty-Shipyard`, 210997 ms).
fn shut_state(gate: &GuideGate) -> GateState {
    let spent_only = !gate.solids.is_empty()
        && gate
            .solids
            .iter()
            .all(|solids| solids.state == GateState::Depleted);
    if gate.work == GateWork::None && spent_only {
        GateState::Depleted
    } else {
        GateState::Healthy
    }
}

/// The gatherable state that the server sends for `state`.
const fn gatherable_of(state: GateState) -> u8 {
    match state {
        GateState::Healthy => HEALTHY_GATHERABLE,
        GateState::Depleted => DEPLETED_GATHERABLE,
    }
}

/// Where `gate` bars the way nearest to `here` (east and north, m): the nearest point of the box
/// around its solids of its [`shut_state`], or its place where it has none.
fn bar_of(gate: &GuideGate, here: [f32; 2]) -> [f32; 2] {
    let shut = shut_state(gate);
    gate.solids
        .iter()
        .filter(|solids| solids.state == shut)
        .map(|solids| {
            [
                here[0].clamp(solids.low[0], solids.high[0]),
                here[1].clamp(solids.low[1], solids.high[1]),
            ]
        })
        .min_by(|a, b| distance(here, *a).total_cmp(&distance(here, *b)))
        .unwrap_or_else(|| flat(gate.place))
}

/// What may open `gate`: what the guide names, or else the gate itself when a player works it,
/// and then the levers and plates of `script` near it, the nearest first.
fn openers_of(script: &GuideGates, gate: &GuideGate) -> Vec<GateOpener> {
    if !gate.opened_by.is_empty() {
        return gate.opened_by.clone();
    }
    let away = |lever: &GuideGate| distance(flat(gate.place), flat(lever.place));
    let mut near: Vec<&GuideGate> = script
        .gates
        .iter()
        .filter(|lever| lever.work != GateWork::None && away(lever) <= LEVER_NEAR_M)
        .collect();
    near.sort_by(|a, b| {
        (a.name != gate.name)
            .cmp(&(b.name != gate.name))
            .then(away(a).total_cmp(&away(b)))
    });
    near.into_iter()
        .map(|lever| GateOpener::Gate(lever.name.clone()))
        .collect()
}

/// The gate of `gates` nearest to `here`.
fn nearest<'g>(
    here: [f32; 2],
    gates: impl Iterator<Item = &'g GuideGate>,
) -> Option<&'g GuideGate> {
    gates.min_by(|a, b| distance(here, flat(a.place)).total_cmp(&distance(here, flat(b.place))))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use nw_formats::quest_guide::{GateSolids, GuideGatherable, QuestGuide};
    use nw_messages::RAW_ID_LEN;

    use super::*;
    use crate::errand::USE_REACH_M;
    use crate::world::World;

    const DOOR: &str = "VestibuleEntranceDoor";
    const LEVER: &str = "Pylon";
    const LEVER_GATHERABLE: &str = "PylonGather";
    const DOOR_PLACE: [f32; 3] = [6.0, 0.0, 0.0];
    const LEVER_PLACE: [f32; 3] = [0.0, 30.0, 0.0];
    const START: [f32; 2] = [0.0, 0.0];
    const AHEAD: [[f32; 2]; 1] = [[12.0, 0.0]];

    fn script(work: GateWork, opened_by: Vec<GateOpener>) -> GuideGates {
        GuideGates {
            modes: vec!["DungeonAmrine".to_owned()],
            gates: vec![
                GuideGate {
                    name: DOOR.to_owned(),
                    place: DOOR_PLACE,
                    work: GateWork::None,
                    opened_by,
                    solids: Vec::new(),
                },
                GuideGate {
                    name: LEVER.to_owned(),
                    place: LEVER_PLACE,
                    work,
                    opened_by: Vec::new(),
                    solids: Vec::new(),
                },
            ],
        }
    }

    fn errands() -> Errands {
        Errands::new(
            Arc::new(QuestGuide {
                gatherables: vec![GuideGatherable {
                    id: LEVER_GATHERABLE.to_owned(),
                    ..GuideGatherable::default()
                }],
                ..QuestGuide::default()
            }),
            1,
        )
    }

    fn world(door: u8, lever: u8) -> World {
        World::with_gatherables(&[(DOOR_PLACE, door), (LEVER_PLACE, lever)])
    }

    fn scene(world: &World, here: [f32; 2], now_ms: u64) -> Scene<'_> {
        Scene {
            world,
            here,
            now_ms,
            near: &[],
        }
    }

    #[test]
    fn a_bot_at_a_closed_door_uses_its_lever_until_the_door_is_open() {
        let script = script(
            GateWork::Gather(LEVER_GATHERABLE.to_owned()),
            vec![GateOpener::Gate(LEVER.to_owned())],
        );
        let (mut keeper, mut errands) = (GateKeeper::default(), errands());
        let closed = world(HEALTHY_GATHERABLE, HEALTHY_GATHERABLE);
        let to_lever = Some(QuestNext::Walk {
            to: LEVER_PLACE.into(),
            arrive_m: USE_REACH_M,
        });
        let first = keeper.step(
            &script,
            &mut errands,
            &scene(&closed, START, 0),
            &AHEAD,
            &[],
        );
        assert_eq!(first, to_lever);
        let far_from_the_door = scene(&closed, [0.0, 20.0], 1);
        assert_eq!(
            keeper.step(
                &script,
                &mut errands,
                &far_from_the_door,
                &[flat(LEVER_PLACE)],
                &[]
            ),
            to_lever,
            "the door stays in hand"
        );
        assert!(matches!(
            keeper.step(
                &script,
                &mut errands,
                &scene(&closed, flat(LEVER_PLACE), 2),
                &[],
                &[]
            ),
            Some(QuestNext::Play { .. })
        ));
        let used = world(HEALTHY_GATHERABLE, DEPLETED_GATHERABLE);
        assert_eq!(
            keeper.step(
                &script,
                &mut errands,
                &scene(&used, flat(LEVER_PLACE), 3),
                &[],
                &[]
            ),
            Some(QuestNext::Stand),
            "the door takes some seconds"
        );
        let open = world(DEPLETED_GATHERABLE, DEPLETED_GATHERABLE);
        assert_eq!(
            keeper.step(&script, &mut errands, &scene(&open, START, 4), &AHEAD, &[]),
            None
        );
        assert!(!keeper.at_work());
        assert_eq!(keeper.leads().count(), 0);
    }

    #[test]
    fn the_bot_talks_to_perseus_once_and_does_not_wait_for_him() {
        // The topic of the retail talk, `gorgon_arva_1` 1782930320572 ms.
        const TOPIC: u32 = 0x0716_8fc5;
        const PLACE: [f32; 3] = [5.0, 0.0, 0.0];
        let (id, _) = PERSEUS[0];
        let mut card = [0; RAW_ID_LEN];
        card[..size_of::<u64>()].copy_from_slice(&id.to_le_bytes());
        let world = World::with_target(card, PLACE, false);
        let script = GuideGates::default();
        let mut errands = errands();
        let mut step = |keeper: &mut GateKeeper, world: &World, here: [f32; 2], now_ms: u64| {
            keeper.step(
                &script,
                &mut errands,
                &scene(world, here, now_ms),
                &AHEAD,
                &[],
            )
        };
        let mut keeper = GateKeeper::default();
        assert_eq!(step(&mut keeper, &World::default(), START, 0), None);
        let far = [PLACE[0] + PERSEUS_NEAR_M + 1.0, 0.0];
        assert_eq!(step(&mut keeper, &world, far, 0), None);
        let to_him = step(&mut keeper, &world, START, 0);
        assert!(matches!(
            to_him,
            Some(QuestNext::Walk { to, arrive_m: USE_REACH_M }) if to.place == flat(PLACE)
        ));
        let mut kept_away = keeper.clone();
        assert_eq!(step(&mut kept_away, &world, START, TALK_WAIT_MS), None);
        let Some(QuestNext::Play {
            recipe, choices, ..
        }) = step(&mut keeper, &world, flat(PLACE), 1)
        else {
            panic!("the bot talks to him");
        };
        assert_eq!(recipe, TOPIC_RECIPE);
        assert_eq!(
            choices.fill(REQUEST_TOPIC_TYPE_INDEX),
            Some(&Fill::Topic(TOPIC))
        );
        assert_eq!(step(&mut keeper, &world, flat(PLACE), 2), None);
    }

    #[test]
    fn a_spent_keg_by_a_closed_door_sends_the_bot_to_the_lever_that_its_blast_brings() {
        let script = GuideGates {
            modes: vec!["DungeonEbonscale00".to_owned()],
            gates: vec![
                GuideGate {
                    name: DOOR.to_owned(),
                    place: DOOR_PLACE,
                    work: GateWork::Gather(LEVER_GATHERABLE.to_owned()),
                    opened_by: vec![
                        GateOpener::Gate(DOOR.to_owned()),
                        GateOpener::Gate(LEVER.to_owned()),
                    ],
                    solids: Vec::new(),
                },
                GuideGate {
                    name: LEVER.to_owned(),
                    place: LEVER_PLACE,
                    work: GateWork::Gather(LEVER_GATHERABLE.to_owned()),
                    opened_by: Vec::new(),
                    solids: Vec::new(),
                },
            ],
        };
        let (mut keeper, mut errands) = (GateKeeper::default(), errands());
        let to_lever = Some(QuestNext::Walk {
            to: LEVER_PLACE.into(),
            arrive_m: USE_REACH_M,
        });
        let spent = world(DEPLETED_GATHERABLE, HEALTHY_GATHERABLE);
        assert_eq!(
            keeper.step(&script, &mut errands, &scene(&spent, START, 0), &AHEAD, &[]),
            to_lever
        );
        let blown = world(DEPLETED_GATHERABLE, DEPLETED_GATHERABLE);
        assert_eq!(
            keeper.step(&script, &mut errands, &scene(&blown, START, 1), &AHEAD, &[]),
            None
        );
        assert!(!keeper.at_work());
    }

    #[test]
    fn a_locked_door_on_the_way_sends_the_bot_to_its_fight() {
        const FIGHT: [f32; 3] = [0.0, -40.0, 0.0];
        let script = script(
            GateWork::Gather(LEVER_GATHERABLE.to_owned()),
            vec![GateOpener::Fight(FIGHT), GateOpener::Gate(DOOR.to_owned())],
        );
        let locked = world(LOCKED_GATHERABLE, HEALTHY_GATHERABLE);
        let mut keeper = GateKeeper::default();
        assert_eq!(
            keeper.step(
                &script,
                &mut errands(),
                &scene(&locked, START, 0),
                &AHEAD,
                &[]
            ),
            Some(QuestNext::Fight { at: flat(FIGHT) })
        );
    }

    #[test]
    fn a_door_off_the_way_stays_closed() {
        let script = script(GateWork::Step, vec![GateOpener::Gate(LEVER.to_owned())]);
        let closed = world(HEALTHY_GATHERABLE, HEALTHY_GATHERABLE);
        let mut keeper = GateKeeper::default();
        assert_eq!(
            keeper.step(
                &script,
                &mut errands(),
                &scene(&closed, START, 0),
                &[[-12.0, 0.0]],
                &[]
            ),
            None
        );
    }

    #[test]
    fn a_bot_steps_on_the_plate_near_a_door_with_no_known_opener_and_then_reports_it() {
        let script = script(GateWork::Step, Vec::new());
        let closed = world(HEALTHY_GATHERABLE, HEALTHY_GATHERABLE);
        let (mut keeper, mut errands) = (GateKeeper::default(), errands());
        let mut step = |here: [f32; 2], now_ms: u64| {
            keeper.step(
                &script,
                &mut errands,
                &scene(&closed, here, now_ms),
                &AHEAD,
                &[],
            )
        };
        assert_eq!(
            step(START, 0),
            Some(QuestNext::Walk {
                to: flat(LEVER_PLACE).into(),
                arrive_m: PLATE_ARRIVE_M
            })
        );
        let on_plate = flat(LEVER_PLACE);
        assert_eq!(step(on_plate, 1), Some(QuestNext::Stand));
        // The plate did not help; the door gets its last wait, and then the bot gives up on it.
        let after_plate = 1 + OPEN_WAIT_MS;
        assert_eq!(step(on_plate, after_plate), Some(QuestNext::Stand));
        assert_eq!(step(on_plate, after_plate + OPEN_WAIT_MS), None);
        assert_eq!(step(START, after_plate + OPEN_WAIT_MS + 1), None);
        assert_eq!(keeper.leads().count(), 1);
    }

    #[test]
    fn a_door_of_a_fight_sends_the_bot_to_the_fight() {
        const FIGHT: [f32; 3] = [0.0, -40.0, 0.0];
        let script = script(GateWork::None, vec![GateOpener::Fight(FIGHT)]);
        let closed = world(HEALTHY_GATHERABLE, HEALTHY_GATHERABLE);
        assert_eq!(
            GateKeeper::default().step(
                &script,
                &mut errands(),
                &scene(&closed, START, 0),
                &AHEAD,
                &[]
            ),
            Some(QuestNext::Fight { at: flat(FIGHT) })
        );
    }

    /// A gate of one fight, as the Heartforge `BossFogwallTemp`: its place lies 11 m from the
    /// near side of its solids, and the bot stands in them.
    fn arena(work: GateWork, solids: &[GateState]) -> GuideGates {
        GuideGates {
            modes: vec!["DungeonHeartforge".to_owned()],
            gates: vec![GuideGate {
                name: FOG_WALL.to_owned(),
                place: FOG_WALL_PLACE,
                work,
                opened_by: vec![GateOpener::Fight(ARENA_FIGHT)],
                solids: solids
                    .iter()
                    .map(|state| GateSolids {
                        state: *state,
                        low: [-9.0, -1.0, 0.0],
                        high: [9.0, 7.0, 30.0],
                    })
                    .collect(),
            }],
        }
    }

    const FOG_WALL: &str = "BossFogwallTemp";
    const FOG_WALL_PLACE: [f32; 3] = [0.0, -12.0, 0.0];
    const ARENA_FIGHT: [f32; 3] = [1.0, -14.0, 0.0];

    fn arena_step(script: &GuideGates, state: u8) -> Option<QuestNext> {
        let world = World::with_gatherables(&[(FOG_WALL_PLACE, state)]);
        GateKeeper::default().step(
            script,
            &mut errands(),
            &scene(&world, START, 0),
            &AHEAD,
            &[],
        )
    }

    #[test]
    fn a_fog_wall_that_stands_once_spent_keeps_the_bot_fighting_the_encounter() {
        let script = arena(GateWork::None, &[GateState::Depleted]);
        assert!(distance(START, flat(FOG_WALL_PLACE)) > GATE_AHEAD_M);
        assert_eq!(
            arena_step(&script, DEPLETED_GATHERABLE),
            Some(QuestNext::Fight {
                at: flat(ARENA_FIGHT)
            })
        );
        assert_eq!(arena_step(&script, HEALTHY_GATHERABLE), None);
    }

    #[test]
    fn the_bot_lets_go_of_a_fog_wall_once_it_is_whole_again() {
        let script = arena(GateWork::None, &[GateState::Depleted]);
        let mut keeper = GateKeeper::default();
        let mut step = |state: u8, now_ms: u64| {
            let world = World::with_gatherables(&[(FOG_WALL_PLACE, state)]);
            keeper.step(
                &script,
                &mut errands(),
                &scene(&world, START, now_ms),
                &AHEAD,
                &[],
            )
        };
        assert!(matches!(
            step(DEPLETED_GATHERABLE, 0),
            Some(QuestNext::Fight { .. })
        ));
        assert_eq!(step(HEALTHY_GATHERABLE, 1), None);
        assert!(!keeper.at_work());
    }

    #[test]
    fn a_spent_gate_with_no_known_solids_or_one_that_a_player_used_is_open() {
        let unknown = arena(GateWork::None, &[]);
        assert_eq!(arena_step(&unknown, DEPLETED_GATHERABLE), None);
        let keg = arena(
            GateWork::Gather(LEVER_GATHERABLE.to_owned()),
            &[GateState::Depleted],
        );
        assert_eq!(arena_step(&keg, DEPLETED_GATHERABLE), None);
        let door = arena(GateWork::None, &[GateState::Healthy, GateState::Depleted]);
        assert_eq!(arena_step(&door, DEPLETED_GATHERABLE), None);
        assert_eq!(
            arena_step(&door, HEALTHY_GATHERABLE),
            Some(QuestNext::Fight {
                at: flat(ARENA_FIGHT)
            }),
            "the bot stands in its solids"
        );
    }

    /// The Amrine light bridge is not in view before its pressure glyph opens it, and the way map
    /// holds its floor by it.
    #[test]
    fn a_gate_that_holds_the_way_ahead_is_opened_though_it_is_not_in_view() {
        let script = script(GateWork::Step, vec![GateOpener::Gate(LEVER.to_owned())]);
        let unseen = World::default();
        let off_way = [[-12.0, 0.0]];
        let step = |held: &[u32]| {
            GateKeeper::default().step(
                &script,
                &mut errands(),
                &scene(&unseen, START, 0),
                &off_way,
                held,
            )
        };
        assert_eq!(
            step(&[lowercase_crc32(DOOR)]),
            Some(QuestNext::Walk {
                to: flat(LEVER_PLACE).into(),
                arrive_m: PLATE_ARRIVE_M
            })
        );
        assert_eq!(step(&[]), None, "no gate holds the way");
        let open = world(DEPLETED_GATHERABLE, DEPLETED_GATHERABLE);
        assert_eq!(
            GateKeeper::default().step(
                &script,
                &mut errands(),
                &scene(&open, START, 0),
                &off_way,
                &[lowercase_crc32(DOOR)],
            ),
            None,
            "it is open"
        );
    }
}
