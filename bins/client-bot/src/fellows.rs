// SPDX-License-Identifier: AGPL-3.0-or-later
//! The quest steps a bot plays with other players, as players play them together: the other
//! players are the bots of its fleet, which find each other on the fleet's board
//! ([`Meetings`]).
//!
//! - **Kills of players** (a kill task of `KillEnemyType` `Player`, the game event `PlayerKill`):
//!   two bots that are foes ([`crate::world::PvpFlags::foes`]) trade kills, as two players do for
//!   such a task. Each turns its PvP flag on ([`FLAG_RECIPE`], retail `pvp_toogle`), they meet,
//!   and in turn one stands while the other kills it; the one with fewer kills of the other
//!   attacks. The `PlayerKill` task has its place in a free-for-all area (`C10A_Q6_KillPlayers`
//!   at the Citadel: `CutlassFFAPhasingA` of the open world's territory areas), where the game
//!   makes any two players foes: both go there. A kill task has no such place (its one place,
//!   that of two artifact perks, is the Cutlass Keys settlement, a sanctuary): its foes are two
//!   flagged players of two factions, anywhere.
//! - **A fort take** (the game event `PvP_FortTakeover`): the bot turns its flag on, goes to the
//!   nearest fort that its faction does not hold and stands in it, fighting what comes, until the
//!   fort is taken or it is shut.
//! - **A group into a game mode** (an expedition, a raid, a trial with a team of more than one):
//!   the bots whose task needs the same game mode ask for a group; the first one of each group
//!   invites the others ([`INVITE_RECIPE`]), they accept ([`ACCEPT_RECIPE`]), and each then goes
//!   in with the group. After the step the bot leaves the group it made for it.
//!
//! A bot that finds no fellow says so in its quest lines. In a fleet with no other bot, or
//! after [`FELLOW_WAIT_MS`] when it picks its own quests, the step fails and the bot goes on
//! with other quests; with a list of quests it waits for a fellow. A group that is not whole
//! after [`GATHER_MS`] goes in as it is: the server says whether it may.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use nw_formats::quest_guide::GuideMode;
use nw_formats::territory_plots::{TerritoryPlots, polygon_holds};
use nw_messages::land_claim::{CLAIM_KEYS, CLAIM_POSITIONS};
use nw_messages::social::SocialCall;
use nw_messages::social::chat::{ChatCall, ChatChannel, SEND_CHAT_MESSAGE_TYPE_INDEX};
use nw_messages::social::groups::GROUP_INVITE_TYPE_INDEX;
use nw_messages::war_states::{CAPTURE_POINT_CAPTURING, CAPTURE_POINT_OPEN};

use crate::brain::distance;
use crate::errand::Scene;
use crate::matches::{battle, play};
use crate::pairs::{ALONE, Ask, Meetings, Need};
use crate::quest::QuestNext;
use crate::sends::Fill;
use crate::world::World;

/// The recipe that switches the PvP flag (2525): on, and off again.
pub const FLAG_RECIPE: &str = "pvp_flag";
/// The recipe of the group invite (3492) that names the invitee.
pub const INVITE_RECIPE: &str = "group_invite_and_accept";
/// The recipe that accepts a group invite (3495).
pub const ACCEPT_RECIPE: &str = "group_accept";
/// The recipe that leaves the group (2252).
pub const LEAVE_GROUP_RECIPE: &str = "group_leave";
/// How long the bot waits for its flag to change after a switch before it may switch again, ms
/// (our choice: the faction state answers the switch in the same bundle, and a switch while the
/// flag waits takes it off again).
const FLAG_AGAIN_MS: u64 = 10_000;
/// How long a bot that picks its own quests waits for a fellow before it goes on, ms (our
/// choice: the time a fellow needs to come to the same step).
pub const FELLOW_WAIT_MS: u64 = 120_000;
/// How long a group gathers before it goes in as it is, ms (our choice: as long as a run waits
/// for its group, [`crate::dungeon::GROUP_TIMEOUT_MS`]).
pub const GATHER_MS: u64 = 120_000;
/// How long the bot waits for an answer to an invite, an accept or a leave before it plays it
/// again, ms (our choice).
const ASK_AGAIN_MS: u64 = 15_000;
/// How near the place of a task the two foes of a free-for-all area go when no plotted territory
/// holds the place, m (our choice: well inside the area round the place).
const AREA_REACH_M: f32 = 20.0;
/// How near its foe a bot that is not to attack walks, m: farther than the bot's own defence
/// round it ([`crate::brain::DEFEND_M`]), so it does not strike the foe that is to kill it.
const MEET_M: f32 = 15.0;
/// How far from the place its foe told a player in view may be to be that foe, m (Inferred: the
/// walk of a step between two asks).
const FOE_SEEN_M: f32 = 15.0;
/// How near the place of a fort the bot stands, m: well inside the fort's capture sphere
/// (radius 55 m, `FactionControlDetectionVolume` of `factioncontrol_capturepoint.dynamicslice`).
const FORT_REACH_M: f32 = 20.0;
/// How long the bot stands in a fort with no take before it tries the next one, ms (our choice:
/// over the 600 s that one flagged retail player took a fort in, `fort_capping_pvp_flagged`).
const FORT_STAY_MS: u64 = 720_000;
/// How far a fort in view may be from a claim's place to be that claim's fort, m (the fort stands
/// at the claim's place).
const FORT_SAME_M: f32 = 5.0;
/// The faction value of a bot with none.
const NO_FACTION: u8 = 0;
/// The recipe of a chat line (1291, retail `CAP-0049`): the text is the bot's own.
pub const CHAT_RECIPE: &str = "chat_line";
/// The chat line that moves a player to the first layer of the world. Retail has no layers: the
/// client's messages name none but the debug ones of its grid (`AoiComponentServerFacet_
/// DebugAssignGridLayer`). Our server gives every player this line, no rank needed
/// (`bins/sim/src/world/layer_switch.rs`), and its first layer is 1 (`nw_bus::LayerId::FIRST`,
/// the one layer of a world without more). On layer 1 already, the move costs no wait.
pub const FIRST_LAYER_LINE: &str = "!layer 1";
/// How long the bot waits for a move to the first layer before it asks again, ms: the server
/// refuses a move in a fight, while dead or while the player travels.
const LAYER_AGAIN_MS: u64 = 60_000;

/// One step of a task with fellows.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// What the bot does.
    pub next: QuestNext,
    /// Whether the bot waits for a fellow or for the game, which is no stall of the task.
    pub waits: bool,
}

impl Step {
    const fn goes(next: QuestNext) -> Self {
        Self { next, waits: false }
    }

    /// The step `next`, which waits for a fellow or for the game: no stall of the task.
    pub const fn waits(next: QuestNext) -> Self {
        Self { next, waits: true }
    }
}

/// What the group of a game mode does next.
#[derive(Debug, Clone, PartialEq)]
pub enum Grouping {
    /// It gathers: the bot plays this step.
    Gather(Step),
    /// It goes in, a group of this many players.
    Go(usize),
}

/// A kill trade with one foe: the deaths each one had when it began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Trade {
    foe: usize,
    own_deaths: u32,
    foe_deaths: u32,
}

/// The fort the bot takes, and since when it stands in it, ms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Fort {
    claim: usize,
    arrived_ms: Option<u64>,
}

/// The fellows of one bot: its place on the fleet's board and what it plays with them.
#[derive(Debug, Clone)]
pub struct Fellows {
    /// The fleet's board and the bot's seat on it.
    board: Option<(Arc<Meetings>, usize)>,
    /// The shapes of the territories: a task's area is every territory that holds its place.
    plots: Option<Arc<TerritoryPlots>>,
    trade: Option<Trade>,
    /// Since when the bot looks for a fellow it did not find, ms.
    alone_since_ms: Option<u64>,
    /// When the bot may switch its flag again, ms.
    flag_ms: u64,
    /// When the bot may ask for the first layer again, ms.
    layer_ms: u64,
    /// Whether the bot switched its flag on for a step.
    flagged: bool,
    /// When the bot may invite each character again, ms.
    invited_ms: BTreeMap<String, u64>,
    /// When the bot may accept, or leave, again, ms.
    answered_ms: u64,
    /// The game mode the bot gathers a group for, since when, and whether the bot was in a group
    /// already then.
    gathering: Option<(String, u64, bool)>,
    /// The game mode the bot's group goes into, and the group's size then.
    going: Option<(String, usize)>,
    /// Whether the bot made its group for a step: it leaves it after.
    grouped: bool,
    fort: Option<Fort>,
    /// The claims whose fort the bot tried with no take.
    forts_tried: BTreeSet<usize>,
    /// The fort task's progress the bot saw last.
    fort_progress: Option<u32>,
    /// The lines the bot said, each once.
    said: BTreeSet<String>,
    lines: Vec<String>,
}

impl Default for Fellows {
    fn default() -> Self {
        Self::new()
    }
}

impl Fellows {
    /// The fellows of a bot with no fleet: it plays every step alone.
    pub const fn new() -> Self {
        Self {
            board: None,
            plots: None,
            trade: None,
            alone_since_ms: None,
            flag_ms: 0,
            layer_ms: 0,
            flagged: false,
            invited_ms: BTreeMap::new(),
            answered_ms: 0,
            gathering: None,
            going: None,
            grouped: false,
            fort: None,
            forts_tried: BTreeSet::new(),
            fort_progress: None,
            said: BTreeSet::new(),
            lines: Vec::new(),
        }
    }

    /// The fellows of bot `seat` of the fleet whose board is `board`.
    pub fn in_fleet(board: Arc<Meetings>, seat: usize) -> Self {
        Self {
            board: Some((board, seat)),
            ..Self::new()
        }
    }

    /// These fellows, with the territory shapes `plots` that bound the area of a task.
    #[must_use]
    pub fn with_plots(self, plots: Arc<TerritoryPlots>) -> Self {
        Self {
            plots: Some(plots),
            ..self
        }
    }

    /// Whether `here` is in the area of the task place `at`: in every plotted territory whose
    /// shape holds `at` (the server counts a bound kill by the territory of the task's `POITag`,
    /// and a citadel's is under its region's), else within [`AREA_REACH_M`] of it.
    fn in_area(&self, at: [f32; 2], here: [f32; 2]) -> bool {
        let mut shapes = self
            .plots
            .iter()
            .flat_map(|plots| &plots.territories)
            .map(|territory| territory.corners.as_slice())
            .filter(|corners| polygon_holds(corners, at))
            .peekable();
        if shapes.peek().is_none() {
            return distance(here, at) <= AREA_REACH_M;
        }
        shapes.all(|corners| polygon_holds(corners, here))
    }

    /// The lines said since the last call.
    pub fn take_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.lines)
    }

    fn say_once(&mut self, line: String) {
        if self.said.insert(line.clone()) {
            self.lines.push(line);
        }
    }

    /// The board and the seat, when the fleet has another bot.
    fn board(&self, task: &str) -> Result<(Arc<Meetings>, usize), String> {
        self.board
            .clone()
            .filter(|(board, _)| board.has_others())
            .ok_or_else(|| {
                format!("task {task} needs other players, and the fleet has no other bot")
            })
    }

    /// The step of a bot that found no `fellow` for `task`: it waits for one with a list of
    /// quests (`waits`); else it fails after [`FELLOW_WAIT_MS`].
    fn no_fellow(
        &mut self,
        task: &str,
        fellow: &str,
        waits: bool,
        now_ms: u64,
    ) -> Result<Step, String> {
        if waits {
            self.say_once(format!(
                "task {task} waits for {fellow}: no other bot of the fleet asks for it yet"
            ));
            return Ok(Step::waits(QuestNext::Stand));
        }
        let since = *self.alone_since_ms.get_or_insert(now_ms);
        if now_ms.saturating_sub(since) >= FELLOW_WAIT_MS {
            return Err(format!(
                "task {task} needs {fellow}, and no other bot of the fleet asked for it in {} s",
                FELLOW_WAIT_MS / MS_PER_S
            ));
        }
        Ok(Step::waits(QuestNext::Stand))
    }

    /// The switch of the PvP flag that a step with foes needs; `None` while the flag is on or
    /// waits, or while the bot waits for the last switch, or with no faction.
    fn flag_up(&mut self, scene: &Scene<'_>) -> Option<QuestNext> {
        let own = scene.world.own_flags();
        if own.pvp || own.ffa || own.pending || own.faction == NO_FACTION {
            return None;
        }
        if scene.now_ms < self.flag_ms {
            return None;
        }
        self.flag_ms = scene.now_ms + FLAG_AGAIN_MS;
        self.flagged = true;
        Some(play(FLAG_RECIPE, Vec::new(), scene.here))
    }

    /// The step of `task`, which counts kills of players, with a foe of the fleet. `area`: the
    /// task's place in a free-for-all area, where the two meet. `waits`: the bot waits for a foe.
    ///
    /// # Errors
    ///
    /// Returns the reason when the bot cannot trade kills.
    pub fn trade_kills(
        &mut self,
        scene: &Scene<'_>,
        task: &str,
        area: Option<[f32; 2]>,
        waits: bool,
    ) -> Result<Step, String> {
        let (board, seat) = self.board(task)?;
        let world = scene.world;
        let own = world.own_flags();
        if area.is_none() && own.faction == NO_FACTION {
            return Err(format!(
                "task {task} needs kills of players, and the bot has no faction to flag for"
            ));
        }
        let Some(character) = world.social().own() else {
            return Ok(Step::waits(QuestNext::Stand));
        };
        let arrived = area.is_none_or(|at| self.in_area(at, scene.here));
        board.ask(
            seat,
            Ask {
                need: Need::Foe { at: area },
                character: character.to_owned(),
                faction: own.faction,
                place: scene.here,
                deaths: world.own_deaths(),
                arrived,
            },
        );
        // The flag goes on in the area only: a flagged bot on its way there fights every
        // flagged foe it meets (live 2026-12-31 09:32:02 UTC: two bots of one fleet fought at
        // (6377, 747), 1,000 m before the citadel, and a kill there does not count).
        if let Some(at) = area.filter(|_| !arrived) {
            return Ok(Step::goes(QuestNext::Walk {
                to: at.into(),
                arrive_m: AREA_REACH_M,
            }));
        }
        if let Some(next) = self.flag_up(scene) {
            return Ok(Step::goes(next));
        }
        let Some((foe, foe_ask)) = board.foe_of(seat) else {
            self.trade = None;
            return self.no_fellow(task, "a foe", waits, scene.now_ms);
        };
        self.alone_since_ms = None;
        // In the area before its foe: the bot waits at its edge, out of the camp inside it.
        if !foe_ask.arrived {
            return Ok(Step::waits(QuestNext::Stand));
        }
        let trade = match self.trade {
            Some(trade) if trade.foe == foe => trade,
            _ => Trade {
                foe,
                own_deaths: world.own_deaths(),
                foe_deaths: foe_ask.deaths,
            },
        };
        self.trade = Some(trade);
        let kills = foe_ask.deaths.saturating_sub(trade.foe_deaths);
        let killed = world.own_deaths().saturating_sub(trade.own_deaths);
        let attacks = kills < killed || (kills == killed && seat < foe);
        let flagged = own.pvp || own.ffa;
        let seen = world
            .opponents()
            .filter_map(|(_, seen)| seen.place)
            .map(|place| [place.x, place.y])
            .find(|place| distance(*place, foe_ask.place) <= FOE_SEEN_M);
        // At the foe's place with no foe in view: the two may be on two layers. Both go to the
        // first one.
        if seen.is_none()
            && distance(scene.here, foe_ask.place) <= MEET_M
            && scene.now_ms >= self.layer_ms
        {
            self.layer_ms = scene.now_ms + LAYER_AGAIN_MS;
            return Ok(Step::goes(first_layer(scene.here)));
        }
        let next = match seen {
            Some(at) if attacks && flagged => QuestNext::Fight { at },
            _ if flagged && !attacks && distance(scene.here, foe_ask.place) <= MEET_M => {
                QuestNext::Stand
            }
            _ => QuestNext::Walk {
                to: foe_ask.place.into(),
                arrive_m: MEET_M,
            },
        };
        Ok(Step::goes(next))
    }

    /// The step of a fort take, whose task counted `progress`: the flag, the way to the nearest
    /// fort that the bot's faction does not hold and is open, and the stand in it.
    ///
    /// # Errors
    ///
    /// Returns the reason when no fort may be taken.
    pub fn take_fort(&mut self, scene: &Scene<'_>, progress: u32) -> Result<Step, String> {
        let world = scene.world;
        if world.faction() == NO_FACTION {
            return Err("a fort take needs a faction".to_owned());
        }
        if self
            .fort_progress
            .replace(progress)
            .is_some_and(|seen| seen != progress)
        {
            // The fort was taken: it locks, and every other fort may be tried again.
            self.forts_tried.clear();
            self.fort = None;
        }
        if let Some(next) = self.flag_up(scene) {
            return Ok(Step::goes(next));
        }
        let shut = shut_forts(world);
        let open = |claim: &usize| {
            let held = CLAIM_KEYS
                .get(*claim)
                .and_then(|territory| world.claims().owner(*territory));
            held.is_none_or(|owner| owner.faction != world.faction()) && !shut.contains(claim)
        };
        if self.fort.is_some_and(|fort| !open(&fort.claim)) {
            self.forts_tried
                .extend(self.fort.take().map(|fort| fort.claim));
        }
        let fort = match self.fort {
            Some(fort) => fort,
            None => {
                let nearest = (0..CLAIM_POSITIONS.len())
                    .filter(|claim| open(claim) && !self.forts_tried.contains(claim))
                    .min_by(|a, b| {
                        distance(scene.here, fort_place(*a))
                            .total_cmp(&distance(scene.here, fort_place(*b)))
                    });
                let Some(claim) = nearest else {
                    self.forts_tried.clear();
                    return Err("no fort is open to the bot's faction".to_owned());
                };
                Fort {
                    claim,
                    arrived_ms: None,
                }
            }
        };
        let place = fort_place(fort.claim);
        if distance(scene.here, place) > FORT_REACH_M {
            self.fort = Some(Fort {
                arrived_ms: None,
                ..fort
            });
            return Ok(Step::goes(QuestNext::Walk {
                to: place.into(),
                arrive_m: FORT_REACH_M,
            }));
        }
        let arrived_ms = *self
            .fort
            .insert(fort)
            .arrived_ms
            .get_or_insert(scene.now_ms);
        if scene.now_ms.saturating_sub(arrived_ms) >= FORT_STAY_MS {
            self.forts_tried.insert(fort.claim);
            self.fort = None;
        }
        let next = battle(world, scene.here).unwrap_or(QuestNext::Stand);
        Ok(Step::waits(next))
    }

    /// The step of the group into game mode `mode` (not a matched one).
    pub fn group(&mut self, scene: &Scene<'_>, mode: &GuideMode) -> Grouping {
        let capacity = usize::try_from(mode.capacity).unwrap_or(ALONE);
        let least = usize::try_from(mode.min_group).unwrap_or(ALONE).max(ALONE);
        if capacity <= ALONE {
            return Grouping::Go(ALONE);
        }
        if let Some((going, size)) = &self.going
            && *going == mode.id
        {
            return Grouping::Go(*size);
        }
        let world = scene.world;
        let Some((board, seat)) = self.board.clone().filter(|(board, _)| board.has_others()) else {
            if least > ALONE {
                self.say_once(format!(
                    "{} needs a group of {least}, and the fleet has no other bot: the bot goes \
                     alone, and the server says whether it may",
                    mode.id
                ));
            }
            self.going = Some((mode.id.clone(), ALONE));
            return Grouping::Go(ALONE);
        };
        let Some(character) = world.social().own().map(str::to_owned) else {
            return Grouping::Gather(Step::waits(QuestNext::Stand));
        };
        board.ask(
            seat,
            Ask {
                need: Need::Group {
                    mode: mode.id.clone(),
                    capacity,
                },
                character: character.clone(),
                faction: world.faction(),
                place: scene.here,
                deaths: world.own_deaths(),
                arrived: true,
            },
        );
        let (since_ms, grouped_before) = match &self.gathering {
            Some((gathers, since_ms, before)) if *gathers == mode.id => (*since_ms, *before),
            _ => {
                let before = world.own_group().is_some();
                self.gathering = Some((mode.id.clone(), scene.now_ms, before));
                (scene.now_ms, before)
            }
        };
        let group = board.group_of(seat);
        let social = world.social();
        let own_group = social.fellow(&character).map(|(entity, _)| entity);
        let with_bot = |other: &str| {
            own_group.is_some() && social.fellow(other).map(|(entity, _)| entity) == own_group
        };
        let missing: Vec<&Ask> = group
            .iter()
            .filter(|(member, ask)| *member != seat && !with_bot(&ask.character))
            .map(|(_, ask)| ask)
            .collect();
        let gathered = scene.now_ms.saturating_sub(since_ms) >= GATHER_MS;
        let whole = missing.is_empty() && group.len() >= least.min(capacity);
        if whole || gathered {
            self.gathering = None;
            let size = social.group_size().max(ALONE);
            self.grouped |= size > ALONE && !grouped_before;
            if !whole {
                self.say_once(format!(
                    "{} needs a group of {least}: after {} s the bot goes in a group of {size}, and \
                     the server says whether it may",
                    mode.id,
                    GATHER_MS / MS_PER_S
                ));
            }
            self.going = Some((mode.id.clone(), size));
            return Grouping::Go(size);
        }
        let leads = group.first().is_some_and(|(leader, _)| *leader == seat);
        let next = if leads {
            self.invite(&missing, scene)
        } else {
            let leader = group.first().map(|(_, ask)| ask.character.as_str());
            self.join(world, leader.is_some_and(with_bot), scene)
        };
        if group.len() <= ALONE {
            self.say_once(format!(
                "{} waits for a group: no other bot of the fleet asks for it yet",
                mode.id
            ));
        }
        Grouping::Gather(Step::waits(next))
    }

    /// The leader's invite of the first `missing` member it may invite again.
    fn invite(&mut self, missing: &[&Ask], scene: &Scene<'_>) -> QuestNext {
        let due = missing.iter().find(|ask| {
            self.invited_ms
                .get(&ask.character)
                .is_none_or(|again_ms| scene.now_ms >= *again_ms)
        });
        let Some(member) = due else {
            return QuestNext::Stand;
        };
        self.invited_ms
            .insert(member.character.clone(), scene.now_ms + ASK_AGAIN_MS);
        play(
            INVITE_RECIPE,
            vec![(
                GROUP_INVITE_TYPE_INDEX,
                Fill::Character(member.character.clone()),
            )],
            scene.here,
        )
    }

    /// A member's step: it leaves a group without its leader, then accepts the leader's invite.
    fn join(&mut self, world: &World, with_leader: bool, scene: &Scene<'_>) -> QuestNext {
        if with_leader || scene.now_ms < self.answered_ms {
            return QuestNext::Stand;
        }
        let recipe = if world.own_group().is_some() {
            LEAVE_GROUP_RECIPE
        } else if world.group_invite().is_some() {
            ACCEPT_RECIPE
        } else {
            return QuestNext::Stand;
        };
        self.answered_ms = scene.now_ms + ASK_AGAIN_MS;
        play(recipe, Vec::new(), scene.here)
    }

    /// The step of a bot whose task needs no fellow: it asks for nothing more, switches off the
    /// flag it switched on, and leaves the group it made; `None` with nothing to undo or inside a
    /// game mode.
    pub fn idle(&mut self, scene: &Scene<'_>) -> Option<QuestNext> {
        if let Some((board, seat)) = &self.board {
            board.withdraw(*seat);
        }
        self.trade = None;
        self.alone_since_ms = None;
        self.gathering = None;
        self.going = None;
        self.fort = None;
        self.fort_progress = None;
        let world = scene.world;
        if world.in_arena() {
            return None;
        }
        if self.flagged {
            let own = world.own_flags();
            if !(own.pvp || own.pending) {
                self.flagged = false;
            } else if scene.now_ms >= self.flag_ms {
                self.flag_ms = scene.now_ms + FLAG_AGAIN_MS;
                return Some(play(FLAG_RECIPE, Vec::new(), scene.here));
            }
        }
        if self.grouped {
            if world.own_group().is_none() {
                self.grouped = false;
            } else if scene.now_ms >= self.answered_ms {
                self.answered_ms = scene.now_ms + ASK_AGAIN_MS;
                return Some(play(LEAVE_GROUP_RECIPE, Vec::new(), scene.here));
            }
        }
        None
    }
}

/// Milliseconds in a second.
const MS_PER_S: u64 = 1_000;

/// The chat line [`FIRST_LAYER_LINE`] in area chat, at `here`.
fn first_layer(here: [f32; 2]) -> QuestNext {
    let call = SocialCall::Chat(ChatCall::Send {
        channel: ChatChannel::Area.wire(),
        body: FIRST_LAYER_LINE.to_owned(),
        recipient_name: String::new(),
        links: Vec::new(),
    });
    play(
        CHAT_RECIPE,
        vec![(SEND_CHAT_MESSAGE_TYPE_INDEX, Fill::Social(call))],
        here,
    )
}

/// The place of the fort of claim `claim`, east and north, m.
fn fort_place(claim: usize) -> [f32; 2] {
    let [east, north, _] = CLAIM_POSITIONS[claim];
    [east, north]
}

/// The claims whose fort the bot sees shut: its capture point in view is neither open nor
/// being taken.
fn shut_forts(world: &World) -> BTreeSet<usize> {
    world
        .cards()
        .filter_map(|(_, place, seen)| {
            let (kind, _) = seen.capture?;
            let shut = ![CAPTURE_POINT_OPEN, CAPTURE_POINT_CAPTURING].contains(&kind);
            let claim = (0..CLAIM_POSITIONS.len())
                .find(|claim| distance(place, fort_place(*claim)) <= FORT_SAME_M)?;
            shut.then_some(claim)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use nw_messages::RAW_ID_LEN;

    use nw_formats::territory_plots::PlottedTerritory;

    use super::*;
    use crate::social::Social;
    use crate::world::PvpFlags;

    const RED: u8 = 1;
    const BLUE: u8 = 2;
    const HERE: [f32; 2] = [0.0, 0.0];
    const NEAR: [f32; 2] = [10.0, 0.0];
    const FAR: [f32; 2] = [500.0, 0.0];
    const TASK: &str = "Task_KillPlayers";
    const MODE: &str = "DungeonAmrine";
    const INVITE: [u8; RAW_ID_LEN] = [7; RAW_ID_LEN];

    fn flagged(faction: u8) -> PvpFlags {
        PvpFlags {
            faction,
            pvp: true,
            ..PvpFlags::default()
        }
    }

    fn player(own: PvpFlags, deaths: u32, foe: PvpFlags, at: [f32; 2], name: &str) -> World {
        let mut world = World::flagged_with(own, deaths, &[(foe, at)]);
        world.play_as(name.to_owned());
        world
    }

    fn scene(world: &World, here: [f32; 2], now_ms: u64) -> Scene<'_> {
        Scene {
            world,
            here,
            now_ms,
            near: &[],
        }
    }

    fn pair() -> (Fellows, Fellows) {
        let board = Arc::new(Meetings::new(2));
        (
            Fellows::in_fleet(Arc::clone(&board), 0),
            Fellows::in_fleet(board, 1),
        )
    }

    #[test]
    fn two_foes_trade_kills_one_after_the_other() {
        let (mut first, mut second) = pair();
        let first_world = player(flagged(RED), 0, flagged(BLUE), NEAR, "a");
        let step = first.trade_kills(&scene(&first_world, HERE, 0), TASK, None, false);
        assert_eq!(step, Ok(Step::waits(QuestNext::Stand)), "no foe asked yet");
        let second_world = player(flagged(BLUE), 0, flagged(RED), HERE, "b");
        let step = second.trade_kills(&scene(&second_world, NEAR, 0), TASK, None, false);
        assert_eq!(
            step.map(|step| step.next),
            Ok(QuestNext::Stand),
            "the second bot stands for the first kill"
        );
        let step = first.trade_kills(&scene(&first_world, HERE, 1), TASK, None, false);
        assert_eq!(
            step.map(|step| step.next),
            Ok(QuestNext::Fight { at: NEAR })
        );
        let killed = player(flagged(BLUE), 1, flagged(RED), HERE, "b");
        let step = second.trade_kills(&scene(&killed, NEAR, 2), TASK, None, false);
        assert_eq!(
            step.map(|step| step.next),
            Ok(QuestNext::Fight { at: HERE }),
            "the one that died attacks next"
        );
        let step = first.trade_kills(&scene(&first_world, HERE, 3), TASK, None, false);
        assert_eq!(step.map(|step| step.next), Ok(QuestNext::Stand));
    }

    #[test]
    fn a_bot_switches_its_flag_on_once_and_waits_for_it() {
        let (mut first, _) = pair();
        let off = PvpFlags {
            faction: RED,
            ..PvpFlags::default()
        };
        let world = player(off, 0, flagged(BLUE), NEAR, "a");
        let Ok(Step {
            next: QuestNext::Play { recipe, .. },
            ..
        }) = first.trade_kills(&scene(&world, HERE, 0), TASK, None, true)
        else {
            panic!("the bot switches its flag on");
        };
        assert_eq!(recipe, FLAG_RECIPE);
        let again = first.trade_kills(&scene(&world, HERE, 1), TASK, None, true);
        assert_eq!(
            again,
            Ok(Step::waits(QuestNext::Stand)),
            "it waits for the flag"
        );
        let pending = PvpFlags {
            pending: true,
            ..off
        };
        let world = player(pending, 0, flagged(BLUE), NEAR, "a");
        let later = first.trade_kills(&scene(&world, HERE, FLAG_AGAIN_MS), TASK, None, true);
        assert_eq!(
            later,
            Ok(Step::waits(QuestNext::Stand)),
            "a waiting flag is left alone"
        );
    }

    #[test]
    fn a_bot_with_no_foe_waits_with_a_list_and_goes_on_with_its_own_quests() {
        let world = player(flagged(RED), 0, flagged(BLUE), NEAR, "a");
        let mut alone = Fellows::in_fleet(Arc::new(Meetings::new(1)), 0);
        let alone_step = alone.trade_kills(&scene(&world, HERE, 0), TASK, None, true);
        assert!(alone_step.is_err_and(|why| why.contains("no other bot")));
        let (mut listed, _) = pair();
        for now_ms in [0, FELLOW_WAIT_MS] {
            let step = listed.trade_kills(&scene(&world, HERE, now_ms), TASK, None, true);
            assert_eq!(step, Ok(Step::waits(QuestNext::Stand)));
        }
        assert_eq!(listed.take_lines().len(), 1, "it says so once");
        let (mut own_pick, _) = pair();
        let step = own_pick.trade_kills(&scene(&world, HERE, 0), TASK, None, false);
        assert_eq!(step, Ok(Step::waits(QuestNext::Stand)));
        let step = own_pick.trade_kills(&scene(&world, HERE, FELLOW_WAIT_MS), TASK, None, false);
        assert!(step.is_err_and(|why| why.contains("needs a foe")));
    }

    #[test]
    fn foes_that_see_no_one_at_their_meeting_go_to_the_first_layer() {
        let alone = |faction, name: &str| {
            let mut world = World::flagged_with(flagged(faction), 0, &[]);
            world.play_as(name.to_owned());
            world
        };
        let (mut first, mut second) = pair();
        let second_world = alone(BLUE, "b");
        assert!(
            second
                .trade_kills(&scene(&second_world, NEAR, 0), TASK, None, false)
                .is_ok()
        );
        let first_world = alone(RED, "a");
        let layer = Ok(Step::goes(first_layer(NEAR)));
        assert_eq!(
            first.trade_kills(&scene(&first_world, NEAR, 0), TASK, None, false),
            layer
        );
        assert_eq!(
            first.trade_kills(&scene(&first_world, NEAR, 1), TASK, None, false),
            Ok(Step::goes(QuestNext::Walk {
                to: NEAR.into(),
                arrive_m: MEET_M
            })),
            "it waits for the move"
        );
        assert_eq!(
            first.trade_kills(
                &scene(&first_world, NEAR, LAYER_AGAIN_MS),
                TASK,
                None,
                false
            ),
            layer,
            "a refused move is asked again"
        );
    }

    #[test]
    fn the_foes_of_a_free_for_all_area_meet_in_it() {
        let (mut first, _) = pair();
        let world = player(flagged(RED), 0, flagged(RED), NEAR, "a");
        let step = first.trade_kills(&scene(&world, HERE, 0), TASK, Some(FAR), false);
        assert_eq!(
            step.map(|step| step.next),
            Ok(QuestNext::Walk {
                to: FAR.into(),
                arrive_m: AREA_REACH_M
            })
        );
    }

    /// A bot in a free-for-all area, as the server flags it there.
    fn free_for_all() -> PvpFlags {
        PvpFlags {
            ffa: true,
            ..PvpFlags::default()
        }
    }

    /// Two bots of a fleet that know one territory: a square of 200 m round [`FAR`].
    fn plotted_pair() -> (Fellows, Fellows) {
        const HALF_SIDE_M: f32 = 100.0;
        let [east, north] = FAR;
        let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .map(|(x, y)| [east + x * HALF_SIDE_M, north + y * HALF_SIDE_M]);
        let plots = Arc::new(TerritoryPlots {
            territories: vec![PlottedTerritory {
                corners: corners.to_vec(),
                ..PlottedTerritory::default()
            }],
        });
        let (first, second) = pair();
        (
            first.with_plots(Arc::clone(&plots)),
            second.with_plots(plots),
        )
    }

    #[test]
    fn a_foe_in_the_area_first_waits_at_its_edge_for_the_other() {
        const EDGE: [f32; 2] = [410.0, 0.0];
        const OUTSIDE: [f32; 2] = [390.0, 0.0];
        const IN: [f32; 2] = [420.0, 0.0];
        let (mut first, mut second) = plotted_pair();
        let first_world = player(free_for_all(), 0, free_for_all(), IN, "a");
        let step = first.trade_kills(&scene(&first_world, EDGE, 0), TASK, Some(FAR), false);
        assert_eq!(
            step,
            Ok(Step::waits(QuestNext::Stand)),
            "in the territory 90 m from the task place: no walk into the camp round it"
        );
        let second_world = player(free_for_all(), 0, free_for_all(), EDGE, "b");
        let step = second.trade_kills(&scene(&second_world, OUTSIDE, 0), TASK, Some(FAR), false);
        assert_eq!(
            step.map(|step| step.next),
            Ok(QuestNext::Walk {
                to: FAR.into(),
                arrive_m: AREA_REACH_M
            }),
            "out of the territory: it walks in"
        );
        let unflagged = player(
            PvpFlags {
                faction: RED,
                ..PvpFlags::default()
            },
            0,
            free_for_all(),
            EDGE,
            "b",
        );
        let step = second.trade_kills(&scene(&unflagged, OUTSIDE, 0), TASK, Some(FAR), false);
        assert!(
            matches!(
                step,
                Ok(Step {
                    next: QuestNext::Walk { .. },
                    ..
                })
            ),
            "no flag on the way: {step:?}"
        );
        let step = first.trade_kills(&scene(&first_world, EDGE, 1), TASK, Some(FAR), false);
        assert_eq!(
            step,
            Ok(Step::waits(QuestNext::Stand)),
            "its foe is not in the area yet: it waits, and the wait is no stall"
        );
        let step = second.trade_kills(&scene(&second_world, IN, 2), TASK, Some(FAR), false);
        assert_eq!(
            step.map(|step| step.next),
            Ok(QuestNext::Stand),
            "both in the area: the second bot stands for the first kill"
        );
        let step = first.trade_kills(&scene(&first_world, EDGE, 3), TASK, Some(FAR), false);
        assert_eq!(step.map(|step| step.next), Ok(QuestNext::Fight { at: IN }));
    }

    #[test]
    fn a_fort_take_stands_in_the_nearest_fort_then_tries_the_next() {
        let mut fellows = Fellows::new();
        let world = World::flagged_with(flagged(RED), 0, &[]);
        let first = fort_place(0);
        let step = fellows.take_fort(&scene(&world, first, 0), 0);
        assert!(
            matches!(step, Ok(Step { waits: true, .. })),
            "it stands in it"
        );
        let step = fellows.take_fort(&scene(&world, first, FORT_STAY_MS), 0);
        assert!(step.is_ok());
        let step = fellows.take_fort(&scene(&world, first, FORT_STAY_MS + 1), 0);
        assert!(
            matches!(step, Ok(Step { next: QuestNext::Walk { to, .. }, .. }) if to.place != first),
            "no take there: the next fort"
        );
        let step = fellows.take_fort(&scene(&world, first, FORT_STAY_MS + 2), 1);
        assert!(
            matches!(step, Ok(Step { waits: true, .. })),
            "a take: every fort may be tried again"
        );
        let none = World::flagged_with(PvpFlags::default(), 0, &[]);
        assert!(fellows.take_fort(&scene(&none, first, 0), 0).is_err());
    }

    #[test]
    fn the_bots_of_one_game_mode_group_up_and_go_in_together() {
        let mode = GuideMode {
            id: MODE.to_owned(),
            capacity: 5,
            min_group: 3,
            ..GuideMode::default()
        };
        let (mut leader, mut member) = pair();
        let alone = World::grouping(RED, Social::grouped("a", &[]), None, None);
        let gathers = Grouping::Gather(Step::waits(QuestNext::Stand));
        assert_eq!(leader.group(&scene(&alone, HERE, 0), &mode), gathers);
        assert_eq!(leader.take_lines().len(), 1, "it waits for a group");
        let waiting = World::grouping(RED, Social::grouped("b", &[]), None, None);
        assert_eq!(member.group(&scene(&waiting, NEAR, 0), &mode), gathers);
        let invite = leader.group(&scene(&alone, HERE, 1), &mode);
        let Grouping::Gather(Step {
            next: QuestNext::Play {
                recipe, choices, ..
            },
            ..
        }) = invite
        else {
            panic!("the leader invites: {invite:?}");
        };
        assert_eq!(recipe, INVITE_RECIPE);
        assert_eq!(
            choices.fills,
            [(GROUP_INVITE_TYPE_INDEX, Fill::Character("b".to_owned()))]
        );
        let invited = World::grouping(RED, Social::grouped("b", &[]), None, Some(INVITE));
        let accept = member.group(&scene(&invited, NEAR, 1), &mode);
        assert!(
            matches!(&accept, Grouping::Gather(Step { next: QuestNext::Play { recipe, .. }, .. }) if *recipe == ACCEPT_RECIPE),
            "{accept:?}"
        );
        let both = World::grouping(RED, Social::grouped("a", &["b"]), Some(INVITE), None);
        assert_eq!(leader.group(&scene(&both, HERE, 2), &mode), gathers);
        assert_eq!(
            leader.group(&scene(&both, HERE, GATHER_MS), &mode),
            Grouping::Go(2),
            "two of the three it needs: they go, and the server says whether they may"
        );
        assert_eq!(
            leader.group(&scene(&both, HERE, GATHER_MS + 1), &mode),
            Grouping::Go(2)
        );
        assert_eq!(
            leader.idle(&scene(&both, HERE, GATHER_MS + 2)),
            Some(play(LEAVE_GROUP_RECIPE, Vec::new(), HERE)),
            "after the step it leaves the group it made"
        );
    }

    #[test]
    fn a_bot_with_no_fleet_or_a_solo_mode_goes_alone() {
        let mode = GuideMode {
            id: MODE.to_owned(),
            capacity: 5,
            min_group: 3,
            ..GuideMode::default()
        };
        let world = World::grouping(RED, Social::grouped("a", &[]), None, None);
        let mut alone = Fellows::in_fleet(Arc::new(Meetings::new(1)), 0);
        assert_eq!(
            alone.group(&scene(&world, HERE, 0), &mode),
            Grouping::Go(ALONE)
        );
        assert_eq!(alone.take_lines().len(), 1);
        let solo = GuideMode {
            capacity: 1,
            ..mode
        };
        assert_eq!(
            pair().0.group(&scene(&world, HERE, 0), &solo),
            Grouping::Go(ALONE)
        );
    }

    #[test]
    fn a_bot_switches_off_the_flag_it_switched_on_after_the_step() {
        let (mut first, _) = pair();
        let off = PvpFlags {
            faction: RED,
            ..PvpFlags::default()
        };
        let world = player(off, 0, flagged(BLUE), NEAR, "a");
        assert!(
            first
                .trade_kills(&scene(&world, HERE, 0), TASK, None, true)
                .is_ok()
        );
        let on = player(flagged(RED), 0, flagged(BLUE), NEAR, "a");
        assert_eq!(
            first.idle(&scene(&on, HERE, 1)),
            None,
            "it waits for its last switch"
        );
        assert_eq!(
            first.idle(&scene(&on, HERE, FLAG_AGAIN_MS)),
            Some(play(FLAG_RECIPE, Vec::new(), HERE))
        );
        let world = player(off, 0, flagged(BLUE), NEAR, "a");
        assert_eq!(first.idle(&scene(&world, HERE, 2 * FLAG_AGAIN_MS)), None);
    }
}
