// SPDX-License-Identifier: AGPL-3.0-or-later
//! The quests of a bot: a list of objectives played one after the other, as a player plays them
//! from the client's own data ([`QuestGuide`], written by `content-tool quest-guide`) and the own
//! objectives state the server sends.
//!
//! For each objective the bot walks to an NPC that offers it and talks (interaction kind 63, the
//! accept 3772), plays each active task of the own objectives state that the guide knows (a kill:
//! it fights near the task's place; a talk: it talks with the task's NPC, about its topic; a
//! go-to: it walks to the task's places), then walks to the turn-in NPC and talks (the hand-in
//! 794). Which task counts and when stays the server's: the bot reads the task states back. An
//! objective the bot cannot play gets a report line that says why, and the bot goes on to the
//! next one.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use nw_formats::objectstream::lowercase_crc32;
use nw_formats::player_builds::PlayerBuilds;
use nw_formats::quest_guide::{
    FactionNeed, GuideMission, GuideNpc, GuideObject, GuideObjective, GuideSource, GuideTask,
    QuestGuide, ServiceKind, TaskKind,
};
use nw_formats::territory_plots::TerritoryPlots;
use nw_messages::RAW_ID_LEN;
use nw_messages::client_input::{Bit8, InteractionRequest, TALK_KIND};
use nw_messages::conversation_client::{
    COMPLETE_OBJECTIVE_TYPE_INDEX as HAND_IN_MISSION_TYPE_INDEX, FINISHED_TOPICS_TYPE_INDEX,
    REQUEST_TOPIC_TYPE_INDEX, SELECT_OBJECTIVE_TYPE_INDEX,
};
use nw_messages::facet::{
    ACCEPT_OBJECTIVE_TYPE_INDEX, CANCEL_INTERACTION_TYPE_INDEX, CINEMATIC_ENDED_TYPE_INDEX,
    CINEMATIC_STARTED_TYPE_INDEX, COMPLETE_OBJECTIVE_TYPE_INDEX, CUTSCENE_STARTED_TYPE_INDEX,
    QTE_COMPLETED_TYPE_INDEX, REQUEST_CUTSCENE_TYPE_INDEX, RETURN_TO_MAIN_WORLD_TYPE_INDEX,
    SET_FACTION_TYPE_INDEX, UPDATE_TRACKED_OBJECTIVES_TYPE_INDEX,
};
use nw_messages::facet_of_raw_id;
use nw_messages::level_info::{OPEN_WORLD_LEVEL, TUTORIAL_LEVEL};
use nw_messages::objective_interactor::BOARD_EXPIRATION_NS;
use nw_messages::objectives::{ObjectiveRecord, TaskEntry, TaskWireState};
use nw_messages::time_synch::NS_PER_MS;

use crate::bot::read_table;
use crate::brain::{FIGHT_HEIGHT_M, distance};
use crate::diary::Diary;
use crate::dungeon::{self, WayIn};
use crate::errand::{
    Approach, Counter, Errands, KILL_ROUNDS, ObjectUse, RoundRule, Rounds, Scene, object_raw_id,
};
use crate::events::{gather_event_object, place_of_reward, work_at};
use crate::fellows::{Fellows, Step};
use crate::fish::Fisher;
use crate::gates::GateKeeper;
use crate::gunner::Gunner;
use crate::matches::{Match, MatchKind, TeamWork, battle, own_raid};
use crate::musician::Musician;
use crate::outpost;
use crate::pairs::{ALONE, Meetings};
use crate::pick::{ARTIFACT_KIND, NO_FACTION, Pick, hunting_places, requirement_met};
use crate::sends::{Choices, Fill};
use crate::tour::Tour;
use crate::wall_cannon::WallCannon;
use crate::war;
use crate::ways::{Goal, Way};
use crate::world::World;

/// The recipe of a talk with a quest giver: the accept, the hand-in or neither.
pub const TALK_RECIPE: &str = "talk";
/// The recipe of a talk about one conversation topic.
pub const TOPIC_RECIPE: &str = "talk_topic";
/// How near the bot walks to an NPC before it talks, m (Inferred: the retail newchar talk
/// started a step from the NPC).
pub const TALK_REACH_M: f32 = 2.5;
/// The longest wait for the own objectives state to show an accept or a hand-in, from the start
/// of the talk, ms: the retail talk recipe lasts about 20 s.
pub const ANSWER_WAIT_MS: u64 = 60_000;
/// The longest wait for the server to give an objective that no NPC offers, or for the
/// achievements an objective needs, ms (our choice: the game gives such an objective as its
/// need is met: a quest's end starts its `ObjectiveReward`, as retail started
/// `1625_0701_challengingpharaoh` with no accept, and a met requirement pushes a
/// `PushObjectiveOnReqMet` one).
pub const GIVE_WAIT_MS: u64 = 60_000;
/// How near a go-to place counts as reached, m.
pub const GO_REACH_M: f32 = 3.0;
/// How near the mark of a go-to task the bot walks, m: the area around it may be thin (that of
/// the tutorial's chest is 3 m deep).
const GO_MARK_M: f32 = 1.0;
/// How near the mark of a kill place whose height the data gives the bot walks before it
/// fights there, m (our choice: as near as a go-to place counts as reached).
const KILL_MARK_M: f32 = GO_REACH_M;
/// A floor of a task this near one of its places gives that place's height, m: the data gives
/// a place twice a few mm apart (`06A_MSQ_12_DefeatPirateCaptain_kill_pirateCaptain`).
const FLOOR_MATCH_M: f32 = 0.5;
/// How far from the place of a tutorial fight its enemy may lie dead, m (the captain's arena).
const FIGHT_PLACE_M: f32 = 30.0;
/// How far off the next mark of a quest may be for the bot to walk on to it, m (the marks of the
/// tutorial's ruins are up to 27 m apart).
const WALK_ON_M: f32 = 60.0;
/// The wait at a go-to place for the task to count before the bot tries the next place, ms.
pub const GO_WAIT_MS: u64 = 10_000;
/// How long a go-to task that did not count at its mark goes on before the bot plays the other
/// branch open beside it, ms (live 2026-12-25 22:19:17 UTC: 10 minutes at a wall that the cannon
/// of the other branch opens).
pub const GO_ON_MS: u64 = 30_000;
/// The `KillEnemyType` of a player.
const PLAYER_ENEMY: &str = "Player";
/// The matched game modes whose matches count kills of players for a quest task (Observed: the
/// `GameMode` of the 30 such tasks of the client's objective tasks is one of these).
const KILL_MATCHES: [MatchKind; 3] = [
    MatchKind::Arena,
    MatchKind::OutpostRush,
    MatchKind::CaptureTheFlag,
];
/// The game event of a kill of a player.
const PLAYER_KILL_EVENT: &str = "PlayerKill";
/// The game event of a fort take.
const FORT_TAKEOVER_EVENT: &str = "PvP_FortTakeover";
/// The game events of a fight with players that a task counts.
const PLAYER_EVENTS: [&str; 2] = [PLAYER_KILL_EVENT, FORT_TAKEOVER_EVENT];
/// The trade skill a bot trains with its pole.
const FISHING_SKILL: &str = "Fishing";
/// How near its start a quick course runs, m (Observed: retail `EF_Tour_0` ran 60 m from it).
const COURSE_START_M: f32 = 40.0;
/// How long the bot waits near the start of a quick course for it to run, ms (Observed: retail
/// `EF_Tour_0` ran 1 s after the player sat on its mount).
const COURSE_START_WAIT_MS: u64 = 30_000;
/// A task with no progress for this long stops the objective, ms.
pub const TASK_STALL_MS: u64 = 600_000;
/// A bot that picks its own quests puts one aside when it died this often on it with no progress
/// (our choice; live 2026-12-26 02:51 to 03:20 UTC: 33 deaths on the way to one quest, each after
/// the walk back to the same camp).
const MOST_DEATHS: u32 = 3;
/// A kill task's bot fights the enemies within this distance of the task's place, m.
pub const KILL_AREA_M: f32 = 40.0;
/// The wait at a kill place with no kill before the bot tries the next place, ms (Inferred: a
/// fight with one enemy ends within it; live 2026-12-14: a kill place of the guide had no enemy).
pub const KILL_WAIT_MS: u64 = 60_000;
/// How far out of a place the bot walks to leave it, m (Inferred: past the radius of the quest
/// volumes of the leave tasks).
pub const LEAVE_M: f32 = 80.0;
/// The depth of an errand a task starts.
pub(crate) const FIRST_DEPTH: usize = 0;
/// How long the bot waits for a task to count after its one act, ms.
const ACT_AGAIN_MS: u64 = 10_000;
/// The recipe of a video the client plays, from its start to its end.
const CINEMATIC_RECIPE: &str = "watch_cinematic";
/// The start (6606) and the end (6542) of a video.
pub const CINEMATIC_MESSAGES: [u64; 2] = [CINEMATIC_STARTED_TYPE_INDEX, CINEMATIC_ENDED_TYPE_INDEX];
/// The recipe and the sequence of the block lesson of the tutorial (retail: the same
/// sequence in 18 of 18 lessons of 10 ledgers; its name is Unknown), and its last video with the
/// recipe that plays it and leaves for the open world (502).
const LESSON_RECIPE: &str = "tutorial_lesson";
const BLOCK_LESSON: u32 = 0xf9d8_0a82;
const LAST_VIDEO: &str = "FTUE_Rez";
const LEAVE_TUTORIAL_RECIPE: &str = "leave_tutorial";
/// The recipe of the way out of the tutorial before its end.
pub(crate) const SKIP_TUTORIAL_RECIPE: &str = "skip_tutorial";
/// How long the bot waits for the open world after it asked for it, ms (our choice: the server
/// takes no request before its first time answer).
const SKIP_AGAIN_MS: u64 = 10_000;
/// The recipe of a cutscene, from the request to its end, and the messages that name it.
const CUTSCENE_RECIPE: &str = "watch_cutscene";
const CUTSCENE_MESSAGES: [u64; 2] = [REQUEST_CUTSCENE_TYPE_INDEX, CUTSCENE_STARTED_TYPE_INDEX];
/// The recipes of an open mission board: the take of an offered mission and the hand-in of a
/// finished one.
pub const MISSION_TAKE_RECIPE: &str = "mission_take";
/// The recipe that hands in a mission.
pub const MISSION_HAND_IN_RECIPE: &str = "mission_hand_in";
/// The interact tags of the hand-in of a mission at its board.
const HAND_IN_TAGS: [&str; 2] = ["ReturnToGiver", "ReturnToAnyGiver"];
/// How long after a round at the board the bot looks for new missions, ms (Inferred: retail
/// offered new ones in a later hour, and the missions of one round take most of it).
const BOARD_AGAIN_MS: u64 = 3_600_000;
/// How long the missions a faction board offers hold, ms: after them it offers new ones. A bot
/// that plays for a faction rank goes back then (retail: each of 29 board opens named an
/// expiration 300 s later; two opens 35 s apart held one list, a later open a new one).
const BOARD_OFFERS_MS: u64 = BOARD_EXPIRATION_NS / NS_PER_MS;
/// The recipe of an emote.
pub const EMOTE_RECIPE: &str = "emote";
/// The emote of a task that asks for any: the wave, which every character has for free
/// (`Emote_Wave` of the emote table).
const ANY_EMOTE: &str = "Emote_Wave";
/// The recipe of the talk with a recruiter that joins its faction.
const FACTION_RECIPE: &str = "faction_pick";
/// The mission of an objective that is none.
const NO_MISSION: u32 = 0;
/// Milliseconds in a second.
const MS_PER_S: u64 = 1_000;
/// The report line of an objective that ended as it should.
const DONE: &str = "done";
/// The `Type` of the main story objectives.
pub const MAIN_STORY_KIND: &str = "MainStoryQuest";
/// The negation of an achievement expression (`!Archetype_Warmonger`).
const NEGATION: char = '!';
/// The one sign in an achievement name besides letters and digits.
const ACHIEVEMENT_NAME_MARK: char = '_';

/// What the quests ask of the body next.
#[derive(Debug, Clone, PartialEq)]
pub enum QuestNext {
    /// Walk to `to` until within `arrive_m`, on its floor.
    Walk {
        /// The place.
        to: Goal,
        /// How near counts as there, m.
        arrive_m: f32,
    },
    /// Go through the next node of a quick course, with no stop for an enemy.
    Race {
        /// The node, east and north, m.
        to: [f32; 2],
        /// Whether on the mount.
        mounted: bool,
    },
    /// Fight the enemies within [`KILL_AREA_M`] of `at`; with none in view, walk there.
    Fight {
        /// The task's place.
        at: [f32; 2],
    },
    /// Face `face` and play the recipe `recipe` with `choices`.
    Play {
        /// The recipe's name.
        recipe: &'static str,
        /// The object it names and its own values.
        choices: Choices,
        /// The place of the object it names.
        face: [f32; 2],
        /// How long the recipe's stretched run holds, ms; `None`: as retail played it.
        hold_ms: Option<u64>,
    },
    /// Hit the object at `at` with the weapon.
    Strike {
        /// The object's place.
        at: [f32; 2],
    },
    /// Do `act` with the item of client item index `index` in the bag.
    Item {
        /// What to do.
        act: ItemAct,
        /// The client item index.
        index: u32,
    },
    /// Enter the game mode `mode` and play it.
    Enter {
        /// `GameModeID`.
        mode: String,
        /// How the bot comes into it.
        way_in: WayIn,
        /// Bots of the group that goes; [`crate::pairs::ALONE`] for the bot by itself.
        group_size: usize,
    },
    /// Stand and wait for the server.
    Stand,
    /// Every objective of the list was played.
    Done,
}

impl QuestNext {
    /// The step in few words, for the diary.
    fn brief(&self) -> String {
        match self {
            Self::Walk {
                to: Goal { place: [x, y], .. },
                ..
            } => format!("walk to ({x:.1}, {y:.1})"),
            Self::Fight { at: [x, y] } => format!("fight at ({x:.1}, {y:.1})"),
            Self::Play { recipe, .. } => format!("play {recipe}"),
            step => format!("{step:?}"),
        }
    }
}

/// What a player does with an item of the bag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemAct {
    /// Wear it.
    Wear,
    /// Use it.
    Use,
    /// Salvage it.
    Salvage,
}

/// Where the current objective stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// It has not started: the bot looks whether the objective is active.
    Start,
    /// The bot walks to a giver.
    ToGiver,
    /// The accept went out; it waits for the objective in the own state.
    Accepting,
    /// The bot plays the active tasks.
    Tasks,
    /// The bot walks to the turn-in NPC.
    ToTurnIn,
    /// The hand-in went out; it waits for the objective to leave the own state.
    HandingIn,
}

/// What a talk does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Talk {
    /// Accept the objective of this CRC-32.
    Accept(u32),
    /// Hand in the objective of this CRC-32.
    HandIn(u32),
    /// Pick the conversation topic of this CRC-32.
    Topic(u32),
    /// Talk and close: a talk task with no topic.
    Plain,
}

/// The file name of the quest guide in a level's folder.
const QUEST_GUIDE_FILE: &str = "quest-guide.json";

/// The quest guide of each level, by its folder name (`ftue_v2`), one cache for every bot of
/// the process. A guide is read from its file when a bot first asks for it and stays while a bot
/// holds it; the open world's stays for good. All 34 guides take 176 MiB, the open world's about
/// 45 MiB (measured on the PC 2026-12-31).
#[derive(Debug, Default)]
pub struct LevelGuides {
    /// The guides that stay.
    kept: BTreeMap<String, Arc<QuestGuide>>,
    /// The levels folder, and each level that has a guide file there.
    files: Option<(PathBuf, BTreeSet<String>)>,
    /// The guides read from their file.
    read: Mutex<BTreeMap<String, Weak<QuestGuide>>>,
    /// The first level, by folder name, of each NPC.
    npc_levels: BTreeMap<String, String>,
}

impl LevelGuides {
    /// The guides of the levels folder `levels`: it reads each once for the NPCs, then keeps the
    /// open world's.
    ///
    /// # Errors
    ///
    /// Returns the reason when the folder or a guide does not read, or no level has a guide.
    pub fn of_folder(levels: &Path) -> Result<Self, String> {
        let told = |error: &dyn std::fmt::Display| format!("{}: {error}", levels.display());
        let mut names = BTreeSet::new();
        for entry in std::fs::read_dir(levels).map_err(|error| told(&error))? {
            let entry = entry.map_err(|error| told(&error))?;
            if entry.path().join(QUEST_GUIDE_FILE).is_file() {
                names.insert(entry.file_name().to_string_lossy().into_owned());
            }
        }
        if names.is_empty() {
            return Err(format!("{}: no level has a quest guide", levels.display()));
        }
        let mut guides = Self {
            files: Some((levels.to_path_buf(), names.clone())),
            ..Self::default()
        };
        for level in &names {
            let guide = Arc::new(guides.read_file(level)?);
            guides.note_npcs(&guide);
            if level == OPEN_WORLD_LEVEL.folder {
                guides.kept.insert(level.clone(), guide);
            }
        }
        Ok(guides)
    }

    /// The guide of the level `level`, read from its file when no bot holds it; `None` for a
    /// level with no guide, or with one that no longer reads.
    pub fn get(&self, level: &str) -> Option<Arc<QuestGuide>> {
        if let Some(guide) = self.kept.get(level) {
            return Some(Arc::clone(guide));
        }
        self.files.as_ref()?.1.get(level)?;
        let mut read = self.read.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(guide) = read.get(level).and_then(Weak::upgrade) {
            return Some(guide);
        }
        let guide = Arc::new(self.read_file(level).ok()?);
        read.insert(level.to_owned(), Arc::downgrade(&guide));
        Some(guide)
    }

    /// The guide of the first level by folder name.
    pub fn first(&self) -> Option<Arc<QuestGuide>> {
        let files = self.files.iter().flat_map(|(_, names)| names);
        let first = self.kept.keys().chain(files).min()?;
        self.get(first)
    }

    /// The first level, by folder name, where the NPC `npc` stands.
    pub fn level_of_npc(&self, npc: &str) -> Option<&str> {
        self.npc_levels.get(npc).map(String::as_str)
    }

    /// The guide of the file of the level `level`.
    fn read_file(&self, level: &str) -> Result<QuestGuide, String> {
        let (folder, _) = self.files.as_ref().ok_or("no levels folder")?;
        read_table(&folder.join(level).join(QUEST_GUIDE_FILE))
    }

    /// Notes the NPCs of `guide`, where no level before it has them.
    fn note_npcs(&mut self, guide: &QuestGuide) {
        for npc in &guide.npcs {
            self.npc_levels
                .entry(npc.id.clone())
                .or_insert_with(|| guide.level.clone());
        }
    }
}

impl<const N: usize> From<[(String, Arc<QuestGuide>); N]> for LevelGuides {
    fn from(guides: [(String, Arc<QuestGuide>); N]) -> Self {
        let mut level_guides = Self {
            kept: BTreeMap::from(guides),
            ..Self::default()
        };
        for guide in level_guides.kept.values().cloned().collect::<Vec<_>>() {
            level_guides.note_npcs(&guide);
        }
        level_guides
    }
}

/// The quests of one bot.
#[derive(Debug, Clone)]
pub struct Quester {
    /// The guide of the level the bot is in.
    guide: Arc<QuestGuide>,
    /// The guide of each level, by its folder name.
    guides: Arc<LevelGuides>,
    list: VecDeque<String>,
    /// The bot picks its next quest itself once the list is played.
    pick: Option<Pick>,
    stage: Stage,
    /// When the current stage started, ms.
    since_ms: u64,
    /// The task the bot plays, its progress, and since when that progress holds, ms.
    progress: Option<(u32, u32, u64)>,
    /// Its approach to the place of that task: the wait for progress starts over as it comes
    /// nearer.
    approach: Option<Approach>,
    /// The rounds of the current task's places.
    rounds: Rounds,
    /// The tasks of the objective in hand (CRC-32) that made no progress for [`TASK_STALL_MS`].
    stalled: Vec<u32>,
    /// How often the bot died on the objective in hand since its last progress.
    deaths: u32,
    /// The match the bot queued for last, for a task that counts kills of players in its mode.
    queued: Option<QueuedMatch>,
    /// The task (CRC-32) whose one act the bot did last, and until when it waits for the task to
    /// count before it does it again, ms.
    acted: Option<(u32, u64)>,
    /// The missions (CRC-32) the bot asked its board for in this round; `None` with no round.
    asked: Option<Vec<u32>>,
    /// When the last round at the board ended, ms; `None` before the first one.
    board_ended_ms: Option<u64>,
    /// The faction rank task (CRC-32) for which the bot last went to play a mission, and the
    /// points of that faction then: a mission that did not raise them is not played for it again.
    rank_points: Option<(u32, u64)>,
    /// The mission instance the bot handed in last, and until when it waits for its end, ms.
    handed_in: Option<(u64, u64)>,
    errands: Errands,
    gates: GateKeeper,
    wall_cannon: WallCannon,
    fisher: Fisher,
    musician: Musician,
    /// The tour of the systems no quest needs, when the bot does one.
    tour: Option<Tour>,
    /// Whether the bot played the key lesson of the tutorial.
    lesson_done: bool,
    /// Whether the bot leaves the tutorial at once.
    skips_tutorial: bool,
    /// When it last asked for that.
    skipped_ms: Option<u64>,
    lines: Vec<String>,
    /// The last step, and how many task states the bot had of the objective then.
    last: Option<(QuestNext, usize)>,
    /// The event task with no place (CRC-32) the bot fights for, and where it stood when it began.
    stand: Option<(u32, [f32; 2])>,
    /// The objectives the bot put before the ones that wait for them ([`Self::play_first`]): each
    /// only once, so that one which does not end what waits for it is not played again and again.
    firsts: Vec<String>,
    /// Whether the list is a story to follow ([`Self::in_story_order`]); else it is played in its
    /// order.
    story: bool,
    /// The task of the last step of an objective's tasks.
    task: Option<String>,
    /// Why the tasks before it did not go on in the last step.
    refused: Vec<String>,
    diary: Diary,
}

impl Quester {
    /// The objectives `list` (ids) of `guide`, played in order; interaction ids from `seed`.
    pub fn new(guide: Arc<QuestGuide>, list: Vec<String>, seed: u64) -> Self {
        Self {
            list: list.into(),
            pick: None,
            stage: Stage::Start,
            since_ms: 0,
            progress: None,
            approach: None,
            rounds: Rounds::default(),
            stalled: Vec::new(),
            deaths: 0,
            acted: None,
            asked: None,
            board_ended_ms: None,
            rank_points: None,
            handed_in: None,
            errands: Errands::new(Arc::clone(&guide), seed),
            queued: None,
            gates: GateKeeper::default(),
            wall_cannon: WallCannon::default(),
            fisher: Fisher::default(),
            musician: Musician::default(),
            tour: None,
            lesson_done: false,
            skips_tutorial: false,
            skipped_ms: None,
            lines: Vec::new(),
            last: None,
            stand: None,
            firsts: Vec::new(),
            story: false,
            task: None,
            refused: Vec::new(),
            diary: Diary::default(),
            guide,
            guides: Arc::default(),
        }
    }

    /// This quester whose list is the story of a quest kind ([`Self::list_of_kind`]): it plays
    /// the next step of the chain it is in, and else the start of the next chain
    /// ([`Self::story_first`]), not the list's order.
    #[must_use]
    pub const fn in_story_order(mut self) -> Self {
        self.story = true;
        self
    }

    /// This quester that leaves the tutorial at once.
    #[must_use]
    pub const fn out_of_the_tutorial(mut self) -> Self {
        self.skips_tutorial = true;
        self
    }

    /// This quester with the guide of each level it may enter.
    #[must_use]
    pub fn in_levels(mut self, guides: Arc<LevelGuides>) -> Self {
        self.guides = guides;
        self
    }

    /// This quester of bot `seat` of the fleet whose board is `board`: it plays the steps that
    /// need other players with the other bots ([`Fellows`]), in the areas that the territory
    /// shapes `plots` bound.
    #[must_use]
    pub fn in_fleet(
        mut self,
        board: Arc<Meetings>,
        seat: usize,
        plots: Option<Arc<TerritoryPlots>>,
    ) -> Self {
        let fellows = Fellows::in_fleet(board, seat);
        self.errands.fellows = match plots {
            Some(plots) => fellows.with_plots(plots),
            None => fellows,
        };
        self
    }

    /// The guide of the level the bot is in.
    pub fn guide(&self) -> &QuestGuide {
        &self.guide
    }

    /// Whether the quest guide of the level of `world` has the places of the mobs of the instance
    /// the bot stands in ([`dungeon::instance_enemies`]): the level of a game mode, the tutorial,
    /// or a private instance of the open world.
    pub fn knows_instance(&self, world: &World) -> bool {
        world
            .level_folder()
            .and_then(|level| self.guides.get(level))
            .is_some_and(|guide| !dungeon::instance_enemies(&guide, world).is_empty())
    }

    /// The expedition (`GameModeID`) the bot plays in the level of `world`
    /// ([`dungeon::expedition`]).
    pub fn expedition(&self, world: &World) -> Option<String> {
        let guide = self.guides.get(world.level_folder()?)?;
        dungeon::expedition(&guide, world).map(str::to_owned)
    }

    /// The client item indexes of the artifacts whose own quest is not over: each quest starts
    /// when the bot wears its artifact (`equipping_gear-items` 20.03 s).
    pub fn open_artifacts(&self, world: &World) -> BTreeSet<u32> {
        let guide = self.guides.get(OPEN_WORLD_LEVEL.folder);
        let guide = guide.as_ref().unwrap_or(&self.guide);
        guide
            .objectives
            .iter()
            .filter(|objective| objective.kind.eq_ignore_ascii_case(ARTIFACT_KIND))
            .filter(|objective| {
                !objective
                    .achievement
                    .as_deref()
                    .and_then(|id| guide.achievement(id))
                    .is_some_and(|bit| world.has_achievement(bit))
            })
            .filter_map(|objective| match &objective.tasks.first()?.kind {
                TaskKind::Equip { item } => guide.item_index(item),
                _ => None,
            })
            .collect()
    }

    /// The next step of the work `work` of the bot's team in a match; `None` when there is none
    /// or the bot has no guide of the level.
    pub fn team_work(
        &mut self,
        work: TeamWork<'_>,
        world: &World,
        here: [f32; 2],
        now_ms: u64,
    ) -> Option<QuestNext> {
        if !self.follow_level(world) {
            return None;
        }
        let guide = Arc::clone(&self.guide);
        let scene = Scene {
            world,
            here,
            now_ms,
            near: &[],
        };
        match work {
            TeamWork::Outpost(once) => {
                outpost::work(&guide, &mut self.errands, &scene, own_raid(world), once)
            }
            TeamWork::Flags(flags) => flags.step(&mut self.errands, &scene),
        }
    }

    /// The next step of the work of a war's side ([`war::work`]); `None` when there is none.
    pub fn war_work(
        &mut self,
        gunner: &mut Gunner,
        world: &World,
        here: [f32; 2],
        now_ms: u64,
    ) -> Option<QuestNext> {
        let scene = Scene {
            world,
            here,
            now_ms,
            near: &[],
        };
        war::work(gunner, &mut self.errands, &scene)
    }

    /// The next step of an outing of the bot, by its `step`; the bot stands in a level it has no
    /// guide of.
    pub fn outing_step(
        &mut self,
        step: impl FnOnce(&QuestGuide, &mut Errands, &Scene<'_>) -> QuestNext,
        world: &World,
        here: [f32; 2],
        now_ms: u64,
    ) -> QuestNext {
        if !self.follow_level(world) {
            return QuestNext::Stand;
        }
        let guide = Arc::clone(&self.guide);
        let scene = Scene {
            world,
            here,
            now_ms,
            near: &[],
        };
        step(&guide, &mut self.errands, &scene)
    }

    /// The step that opens the closed gate on the bot's way `ahead` (east and north, m) in the
    /// game mode `mode`, or a gate that holds a floor of it (`held`, by the CRC-32 of its
    /// lowercase name; [`GateKeeper`]); `None` when no gate bars it.
    pub fn open_gate(
        &mut self,
        world: &World,
        here: [f32; 2],
        now_ms: u64,
        mode: &str,
        ahead: &[[f32; 2]],
        held: &[u32],
    ) -> Option<QuestNext> {
        if !self.follow_level(world) {
            return None;
        }
        let guide = Arc::clone(&self.guide);
        let scene = Scene {
            world,
            here,
            now_ms,
            near: &[],
        };
        self.gates.step(
            guide.gates_of(mode)?,
            &mut self.errands,
            &scene,
            ahead,
            held,
        )
    }

    /// The step that opens the wall the bot's `way` stopped at ([`WallCannon`]); `None` when it
    /// stopped at none.
    pub fn open_wall(
        &mut self,
        world: &World,
        here: [f32; 2],
        now_ms: u64,
        way: &mut Way,
    ) -> Option<QuestNext> {
        if !self.follow_level(world) {
            return None;
        }
        let guide = Arc::clone(&self.guide);
        let scene = Scene {
            world,
            here,
            now_ms,
            near: &[],
        };
        self.wall_cannon
            .step(&guide, &mut self.errands, &scene, way)
    }

    /// The gather of an object that the fight at `at` waits for, within [`KILL_AREA_M`] of it
    /// ([`gather_event_object`]), in any game mode's instance: a dungeon run, or a trial that a
    /// quest entered (`99A_MSQ_15_Ritual`: the four Heartforge fires before the guardian);
    /// `None` out of a game mode, or when none is whole in view.
    pub fn gather_fight_object(
        &mut self,
        world: &World,
        here: [f32; 2],
        now_ms: u64,
        at: [f32; 2],
    ) -> Option<QuestNext> {
        world.running_mode()?;
        if !self.follow_level(world) {
            return None;
        }
        let guide = Arc::clone(&self.guide);
        let scene = Scene {
            world,
            here,
            now_ms,
            near: &[],
        };
        gather_event_object(&guide, &mut self.errands, &scene, (at, KILL_AREA_M))
    }

    /// What the bot tries for the gates of the game mode it plays.
    pub const fn gates(&self) -> &GateKeeper {
        &self.gates
    }

    /// The bot is in no game mode: the next one's gates start over.
    pub fn leave_gates(&mut self) {
        self.gates.leave();
    }

    /// Takes the guide of the level the character of `world` is in; whether there is one.
    fn follow_level(&mut self, world: &World) -> bool {
        let Some(level) = world.level_folder() else {
            return true;
        };
        if self.guide.level == level {
            return true;
        }
        let Some(guide) = self.guides.get(level) else {
            return false;
        };
        self.guide = Arc::clone(&guide);
        self.errands.enter_level(guide);
        self.wall_cannon = WallCannon::default();
        self.stage = Stage::Start;
        self.start_over();
        if self.pick.is_some() {
            self.pick = Some(Pick::default());
        }
        true
    }

    /// Forgets what the bot tried for the objective in hand.
    fn start_over(&mut self) {
        self.progress = None;
        self.rounds = Rounds::default();
        self.stalled.clear();
        self.deaths = 0;
        self.stand = None;
    }

    /// The bot died at `now_ms`. The quest in hand is too hard for now when that happens too often:
    /// a bot that picks its own quests goes on with another one.
    pub fn died(&mut self, now_ms: u64) {
        if self.stage == Stage::Start || self.pick.is_none() {
            return;
        }
        self.deaths += 1;
        if self.deaths >= MOST_DEATHS
            && let Some(id) = self.list.front().cloned()
        {
            let why = format!("the bot died {MOST_DEATHS} times and made no progress");
            self.finish(&id, &why, now_ms);
        }
    }

    /// This quester that goes on with quests it picks itself ([`Pick`]) once its list is played.
    #[must_use]
    pub fn on_its_own(mut self) -> Self {
        self.pick = Some(Pick::default());
        self
    }

    /// The objectives of `guide` of the kind `kind` (`Type`), in the order their achievements
    /// unlock them: an objective that needs the achievement of another one comes after it, the
    /// rest keep the order of their required level, then the guide's order.
    pub fn list_of_kind(guide: &QuestGuide, kind: &str) -> Vec<String> {
        let mut of_kind: Vec<&GuideObjective> = guide
            .objectives
            .iter()
            .filter(|objective| objective.kind.eq_ignore_ascii_case(kind))
            .collect();
        of_kind.sort_by_key(|objective| objective.required_level.unwrap_or_default());
        let giver_of: BTreeMap<String, usize> = of_kind
            .iter()
            .enumerate()
            .filter_map(|(index, objective)| {
                Some((objective.achievement.as_ref()?.to_lowercase(), index))
            })
            .collect();
        let mut placed = vec![false; of_kind.len()];
        let mut order = Vec::with_capacity(of_kind.len());
        // Each turn places the first objective (lowest level) whose needs are placed or are no
        // objective of the list; a need loop ends the turns and keeps the rest in that order.
        while let Some(next) = (0..of_kind.len()).find(|index| {
            !placed[*index]
                && of_kind[*index]
                    .required_achievement
                    .as_deref()
                    .map(needed_achievements)
                    .into_iter()
                    .flatten()
                    .filter_map(|need| giver_of.get(&need.to_lowercase()))
                    .all(|giver| placed[*giver])
        }) {
            placed[next] = true;
            order.push(of_kind[next].id.clone());
        }
        order.extend(
            of_kind
                .iter()
                .zip(&placed)
                .filter(|(_, placed)| !**placed)
                .map(|(objective, _)| objective.id.clone()),
        );
        order
    }

    /// In story order ([`Self::in_story_order`]), moves the objective the bot plays next to the
    /// front, of those it can play now (the server gave it, or its needs are met and an NPC of the
    /// level gives it): first the next step of a chain the bot is in (one of its needs is an
    /// achievement the bot has), the nearest first; else the start of a chain, the one made for
    /// the lowest level first (`DifficultyLevel`; none: last), then the nearest. Not before an
    /// objective that the one in hand waits for. Live 2026-12-31: a max-level bot on the
    /// Monarch's Bluffs beach went on with `Quest_18000`, a level 65 objective the server gave
    /// it 3.7 km east (18:51 UTC), and by its lowest level and nearest giver with
    /// `99A_MSQ_01_LearnSoulwardens` (made for level 17, 19:33 UTC), and not with
    /// `12A_MSQ_02_InnTutorial` (level 7).
    fn story_first(&mut self, world: &World, here: [f32; 2]) {
        if !self.story || self.list.front().is_some_and(|id| self.firsts.contains(id)) {
            return;
        }
        let guide = Arc::clone(&self.guide);
        let has = |id: &str| {
            guide
                .achievement(id)
                .is_some_and(|bit| world.has_achievement(bit))
        };
        let open = self
            .list
            .iter()
            .enumerate()
            .filter(|(_, id)| !self.waits_outside(id, world))
            .filter_map(|(index, id)| {
                let objective = objective_or_mission(&guide, id)?;
                let needs = objective.required_achievement.as_deref();
                let starts_chain = !needs.into_iter().flat_map(needed_achievements).any(&has);
                // a chain's start: the lowest level first, one with no level last
                let rank = if starts_chain {
                    (
                        true,
                        objective.difficulty.is_none(),
                        objective.difficulty.unwrap_or_default(),
                    )
                } else {
                    (false, false, 0)
                };
                if record_of(&guide, world, id).is_some() {
                    // the server gave it: as if its giver stood at the bot
                    return Some((index, rank, 0.0));
                }
                let done = objective.achievement.as_deref().is_some_and(has);
                let needs_met = needs.is_none_or(|needs| requirement_met(needs, &has));
                let giver_m = objective
                    .givers
                    .iter()
                    .filter_map(|npc| guide.npc(npc))
                    .map(|npc| distance(here, flat(npc.place)))
                    .min_by(f32::total_cmp)?;
                (!done && needs_met).then_some((index, rank, giver_m))
            });
        let next = open.min_by(|a, b| a.1.cmp(&b.1).then(a.2.total_cmp(&b.2)));
        if let Some((index, _, _)) = next.filter(|(index, _, _)| *index > 0)
            && let Some(id) = self.list.remove(index)
        {
            self.list.push_front(id);
        }
    }

    /// Whether the objective `id` of the open world waits until the bot is back there: the
    /// instance it is in does not know it, or the server did not give it and no NPC of the
    /// instance offers it. The guide of each level lists every objective, with the places of that
    /// level only: the tutorial's names no NPC.
    fn waits_outside(&self, id: &str, world: &World) -> bool {
        let of_open_world = self
            .guides
            .get(OPEN_WORLD_LEVEL.folder)
            .is_some_and(|guide| objective_or_mission(&guide, id).is_some());
        if self.guide.level == OPEN_WORLD_LEVEL.folder || !of_open_world {
            return false;
        }
        objective_or_mission(&self.guide, id).is_none_or(|objective| {
            record_of(&self.guide, world, id).is_none()
                && !objective
                    .givers
                    .iter()
                    .any(|npc| self.guide.npc(npc).is_some())
        })
    }

    /// Moves the first objective of the list that the bot can play where it is to the front.
    fn playable_first(&mut self, world: &World) {
        let playable = self
            .list
            .iter()
            .position(|id| !self.waits_outside(id, world));
        if let Some(id) = playable.and_then(|index| self.list.remove(index)) {
            self.list.push_front(id);
        }
    }

    /// The next step of the fishing at the nearest of `spots`; `None` with no spot.
    fn fish(
        &mut self,
        world: &World,
        spots: impl Iterator<Item = [f32; 2]>,
        here: [f32; 2],
        now_ms: u64,
    ) -> Option<QuestNext> {
        let spot = spots.min_by(|a, b| distance(here, *a).total_cmp(&distance(here, *b)))?;
        Some(self.fisher.next(world.fishing(), spot, here, now_ms))
    }

    /// The step the bot was asked for cannot be done, because of `why`: the task in hand counts
    /// as stalled, and the objective goes on with its other tasks.
    pub fn failed(&mut self, why: &str) {
        if let (Some(id), Some((task, _, _))) = (self.list.front(), self.progress) {
            self.lines.push(format!("{id}: a step failed: {why}"));
            self.stalled.push(task);
        }
    }

    /// One report line for each objective that ended: its id and how it ended.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// The objective in hand and its stage, while one is left.
    pub fn in_hand(&self) -> Option<String> {
        self.list.front().map(|id| match &self.last {
            Some((next, tasks)) => {
                format!(
                    "{id}: in hand ({:?}; {tasks} task states; last {next:?})",
                    self.stage
                )
            }
            None => format!("{id}: in hand ({:?})", self.stage),
        })
    }

    /// Whether every objective of the list was played.
    pub fn done(&self) -> bool {
        self.list.is_empty() && self.pick.is_none()
    }

    /// This quester that also does the tour, one stop at a time between its quests, with the item
    /// table `items`.
    #[must_use]
    pub fn on_tour(mut self, items: Option<Arc<PlayerBuilds>>) -> Self {
        self.tour = Some(Tour::new(items));
        self
    }

    /// The report lines of the nodes and recipes the bot turned down.
    pub fn errand_lines(&self) -> impl Iterator<Item = String> + '_ {
        self.errands.lines()
    }

    /// What the bot decided and when ([`Diary`]).
    pub const fn diary(&self) -> &Diary {
        &self.diary
    }

    /// Whether the tour is between two acts of a stop.
    pub fn tour_acts(&self, now_ms: u64) -> bool {
        self.tour.as_ref().is_some_and(|tour| tour.acts(now_ms))
    }

    /// The report lines of the tour.
    pub fn tour_lines(&self) -> Vec<String> {
        self.tour.as_ref().map(Tour::lines).unwrap_or_default()
    }

    /// The next thing to do at `now_ms`, standing at `here` (east and north, m) in `world`. A bot
    /// that fished puts its pole away before it walks on or waits.
    pub fn step(&mut self, world: &World, here: [f32; 2], now_ms: u64) -> QuestNext {
        self.task = None;
        self.refused.clear();
        let next = self.choose(world, here, now_ms);
        let next = match next {
            QuestNext::Walk { .. } | QuestNext::Stand => self
                .fisher
                .put_away(world.fishing(), here, now_ms)
                .unwrap_or(next),
            _ => next,
        };
        let whose = self.task.as_ref().or(self.list.front());
        let whose = whose.map_or("no quest", String::as_str);
        let refused: String = self
            .refused
            .iter()
            .flat_map(|refused| ["; not ", refused])
            .collect();
        let what = format!("{whose}: {}{refused}", next.brief());
        if let QuestNext::Walk { to, .. } = &next {
            let whose = format!("{whose}{refused}");
            self.diary.note_walk(here, what, whose, to.place);
        } else {
            self.diary.note(here, what);
        }
        next
    }

    /// The way out of the tutorial, again while the bot is still in it.
    fn skip_tutorial(&mut self, here: [f32; 2], now_ms: u64) -> QuestNext {
        let waits = self
            .skipped_ms
            .is_some_and(|skipped_ms| now_ms.saturating_sub(skipped_ms) < SKIP_AGAIN_MS);
        if waits {
            return QuestNext::Stand;
        }
        self.skipped_ms = Some(now_ms);
        QuestNext::Play {
            recipe: SKIP_TUTORIAL_RECIPE,
            choices: Choices {
                fills: vec![(RETURN_TO_MAIN_WORLD_TYPE_INDEX, Fill::SkipTutorial)],
                left_out: vec![CINEMATIC_ENDED_TYPE_INDEX],
                ..Choices::default()
            },
            face: here,
            hold_ms: None,
        }
    }

    /// The next thing the quests and the tour ask for.
    fn choose(&mut self, world: &World, here: [f32; 2], now_ms: u64) -> QuestNext {
        if self.skips_tutorial && world.level_folder() == Some(TUTORIAL_LEVEL.folder) {
            return self.skip_tutorial(here, now_ms);
        }
        if !self.follow_level(world) {
            return QuestNext::Fight { at: here };
        }
        if let Some(next) = self.step_queued(world, here, now_ms) {
            return next;
        }
        if let Some(close) = self.errands.leave_board(here) {
            return close;
        }
        if self.stage == Stage::Start
            && self.guide.level == OPEN_WORLD_LEVEL.folder
            && let Some(tour) = self.tour.as_mut()
        {
            let scene = Scene {
                world,
                here,
                now_ms,
                near: &[],
            };
            if let Some(next) = tour.step(&mut self.errands, &scene) {
                return next;
            }
        }
        loop {
            if self.stage == Stage::Start {
                self.playable_first(world);
                self.story_first(world, here);
            }
            let guide = Arc::clone(&self.guide);
            let playable = |quester: &Self| {
                let first = quester.list.front();
                first
                    .filter(|id| !quester.waits_outside(id, world))
                    .cloned()
            };
            if playable(self).is_none()
                && let Some(pick) = self.pick.as_mut()
            {
                let picked = pick.next(&guide, world, here, now_ms);
                let before_the_board = self.asked.is_none()
                    && picked
                        .as_deref()
                        .is_some_and(|id| comes_first(&guide, world, id));
                if !before_the_board
                    && let Some(next) = self.board_round(world, here, now_ms, BOARD_AGAIN_MS)
                {
                    return next;
                }
                if let Some(picked) = picked {
                    self.list.push_front(picked);
                }
            }
            let Some(id) = playable(self) else {
                // An instance with no quest in it: the bot clears it.
                let enemies = dungeon::instance_enemies(&guide, world);
                let foes = self.rounds.next(enemies, KILL_ROUNDS, here, now_ms);
                if let Some(at) = foes {
                    return QuestNext::Fight { at };
                }
                if self.pick.is_none() {
                    return QuestNext::Done;
                }
                return self
                    .hunt(world, here, now_ms)
                    .map_or(QuestNext::Stand, |at| QuestNext::Fight { at });
            };
            let Some(objective) = objective_or_mission(&guide, &id) else {
                self.finish(&id, "not in the quest guide", now_ms);
                continue;
            };
            let crc = lowercase_crc32(&objective.id);
            let active = record_of(&guide, world, &id);
            // A giver offers a quest only from its level on: under it the bot fights first.
            let under_level = objective
                .required_level
                .filter(|needed| active.is_none() && *needed > world.level());
            let next = match self.stage {
                Stage::Start if under_level.is_some() => {
                    let needed = under_level.unwrap_or_default();
                    if self.stalls(crc, experience(world), now_ms) {
                        Err(format!(
                            "it needs character level {needed}, and the experience did not grow"
                        ))
                    } else {
                        self.grow(world, here, needed, now_ms)
                    }
                }
                Stage::Start => {
                    let stage = if active.is_some() {
                        Stage::Tasks
                    } else {
                        Stage::ToGiver
                    };
                    self.enter(stage, now_ms);
                    continue;
                }
                Stage::ToGiver => {
                    if active.is_some() {
                        self.enter(Stage::Tasks, now_ms);
                        continue;
                    }
                    self.walk_to_giver(world, here, objective, now_ms)
                }
                Stage::Accepting => {
                    if active.is_some() {
                        self.enter(Stage::Tasks, now_ms);
                        continue;
                    }
                    self.wait_answer(&id, "the accept got no objective", now_ms)
                }
                Stage::Tasks => {
                    let Some(record) = active else {
                        self.finish(&id, DONE, now_ms);
                        continue;
                    };
                    self.tasks(world, here, objective, record, now_ms)
                }
                Stage::ToTurnIn => {
                    if active.is_none() {
                        self.finish(&id, DONE, now_ms);
                        continue;
                    }
                    let Some(npc) = objective.turn_in.as_deref().and_then(|npc| guide.npc(npc))
                    else {
                        self.finish(&id, "the turn-in NPC has no place", now_ms);
                        continue;
                    };
                    self.talk(
                        world,
                        here,
                        npc,
                        Talk::HandIn(crc),
                        Stage::HandingIn,
                        now_ms,
                    )
                }
                Stage::HandingIn => {
                    if active.is_none() {
                        self.finish(&id, DONE, now_ms);
                        continue;
                    }
                    self.wait_answer(&id, "the hand-in did not end it", now_ms)
                }
            };
            // An item of the step comes at the end of another objective: the bot plays it first.
            let next = match (next, self.errands.take_wanted_objective()) {
                (Ok(_), Some(wanted)) => self.play_first(&wanted),
                (next, _) => next,
            };
            match next {
                Ok(next) => {
                    let tasks = active.map_or(0, |record| {
                        world
                            .own_tasks()
                            .iter()
                            .filter(|entry| entry.instance == record.instance)
                            .count()
                    });
                    self.last = Some((next.clone(), tasks));
                    return next;
                }
                Err(why) => self.finish(&id, &why, now_ms),
            }
        }
    }

    /// The step to the start of `objective`, which the server did not give the bot yet: the talk
    /// with its nearest giver of the level; a wait while its needed achievements are not met
    /// (`RequiredAchievementId`) or while no NPC offers it (the server gives it: a pushed one, an
    /// earlier quest's `ObjectiveReward`), for [`GIVE_WAIT_MS`]; else why it cannot start. An
    /// objective whose own achievement is set is over: another quest that gives the same one
    /// ended it (`09A_M1_EnterZone_BS` ends the `_EG`, `_SM` and `_RW` ones).
    fn walk_to_giver(
        &mut self,
        world: &World,
        here: [f32; 2],
        objective: &GuideObjective,
        now_ms: u64,
    ) -> Result<QuestNext, String> {
        let guide = Arc::clone(&self.guide);
        let has = |id: &str| {
            guide
                .achievement(id)
                .is_some_and(|bit| world.has_achievement(bit))
        };
        if let Some(own) = objective.achievement.as_deref().filter(|id| has(id)) {
            return Err(format!("its achievement {own} is set already"));
        }
        let waited = now_ms.saturating_sub(self.since_ms) >= GIVE_WAIT_MS;
        let unmet = objective
            .required_achievement
            .as_deref()
            .filter(|needs| !requirement_met(needs, &has));
        if let Some(needs) = unmet {
            return if waited {
                Err(format!("its needs ({needs}) are not met"))
            } else {
                Ok(QuestNext::Stand)
            };
        }
        let giver = objective
            .givers
            .iter()
            .filter_map(|npc| guide.npc(npc))
            .min_by(|a, b| distance(here, flat(a.place)).total_cmp(&distance(here, flat(b.place))));
        if let Some(giver) = giver {
            let accept = Talk::Accept(lowercase_crc32(&objective.id));
            return self.talk(world, here, giver, accept, Stage::Accepting, now_ms);
        }
        if !objective.givers.is_empty() {
            return Err(format!(
                "no NPC with a place offers it ({})",
                objective.givers.join(", ")
            ));
        }
        if waited {
            Err("no NPC offers it, and the server did not give it".to_owned())
        } else {
            Ok(QuestNext::Stand)
        }
    }

    /// Why the bot cannot play the talk task `task` here: its NPC `npc` stands in another level, or
    /// in none. A task
    /// that names a game mode went there first ([`only_in_mode`]): the trial of
    /// `09A_M15_FightArtemis` holds its Morgaine and its Artemis.
    fn npc_elsewhere(&self, npc: &str, task: &GuideTask) -> String {
        let level = self.guides.level_of_npc(npc);
        match level {
            Some(level) => format!(
                "the NPC {npc} of task {} stands in level {level}, not in this one",
                task.id
            ),
            None => format!("the NPC {npc} of task {} has a place in no level", task.id),
        }
    }

    /// The step of the active tasks of `record` (objective `objective`).
    fn tasks(
        &mut self,
        world: &World,
        here: [f32; 2],
        objective: &GuideObjective,
        record: &ObjectiveRecord,
        now_ms: u64,
    ) -> Result<QuestNext, String> {
        let mine: Vec<_> = world
            .own_tasks()
            .iter()
            .filter(|entry| entry.instance == record.instance)
            .collect();
        let mut running: Vec<_> = mine
            .iter()
            .copied()
            .filter(|entry| entry.state == TaskWireState::Active)
            .collect();
        running.sort_by_key(|entry| entry.index);
        let mut known: Vec<(&GuideTask, u32)> = running
            .iter()
            .filter_map(|entry| {
                objective
                    .tasks
                    .iter()
                    .find(|task| lowercase_crc32(&task.id) == entry.task)
                    .map(|task| (task, entry.progress))
            })
            .collect();
        // The server lists a task only once it has progress: with none running, the first task of
        // the tree that is not listed yet is the next one, at 0.
        if known.is_empty() {
            let done: Vec<u32> = mine.iter().map(|entry| entry.task).collect();
            known.extend(
                next_tasks(&objective.tasks, &done)
                    .into_iter()
                    .map(|task| (task, 0)),
            );
        }
        if self.guide.level == TUTORIAL_LEVEL.folder
            && let Some(over) = known
                .iter()
                .map(|(task, _)| *task)
                .find(|task| ended_unkilled(&self.guide, world, task))
        {
            let listed: Vec<u32> = mine
                .iter()
                .map(|entry| entry.task)
                .filter(|listed| *listed != lowercase_crc32(&over.id))
                .collect();
            known = next_tasks(&objective.tasks, &listed)
                .into_iter()
                .filter(|task| task.id != over.id)
                .map(|task| (task, 0))
                .collect();
        }
        if known.is_empty() {
            if running.is_empty() && objective.turn_in.is_some() {
                self.enter(Stage::ToTurnIn, now_ms);
                return Ok(QuestNext::Stand);
            }
            return if self.stalls(0, 0, now_ms) {
                Err("no task the guide knows runs, and it did not end".to_owned())
            } else {
                Ok(QuestNext::Stand)
            };
        }
        let artifact = objective.kind.eq_ignore_ascii_case(ARTIFACT_KIND);
        if artifact {
            known = artifact_tasks(&objective.tasks, &mine);
        }
        // A task the bot plays comes before one the server ends by itself.
        known.sort_by_key(|(task, _)| waits_on_server(task));
        let mut why = None;
        let open: Vec<u32> = known
            .iter()
            .map(|(task, _)| lowercase_crc32(&task.id))
            .collect();
        for (task, progress) in known {
            let crc = lowercase_crc32(&task.id);
            if self.stalled.contains(&crc) {
                continue;
            }
            // The clock and the rounds stay those of the task the bot plays: a task it cannot
            // play gives them back (else a refused task beside a waited one starts the wait over
            // at each step, and the wait never ends).
            let held = self
                .progress
                .filter(|(held, _, _)| *held != crc)
                .map(|slot| (slot, self.rounds.clone()));
            let stalls = self.stalls(crc, clock_progress(task, progress, world), now_ms);
            let gives_way = matches!(task.kind, TaskKind::Go)
                && self
                    .rounds
                    .missed_for(now_ms)
                    .is_some_and(|missed_ms| missed_ms >= GO_ON_MS)
                && open
                    .iter()
                    .any(|other| *other != crc && !self.stalled.contains(other));
            if stalls || gives_way {
                self.stalled.push(crc);
                why.get_or_insert_with(|| format!("task {} made no progress", task.id));
                continue;
            }
            if self
                .acted
                .is_some_and(|(acted, until)| acted == crc && now_ms < until)
            {
                return Ok(QuestNext::Stand);
            }
            match self.play(world, here, task, (record, progress), now_ms) {
                Ok(next) => {
                    if Approach::nears(&mut self.approach, &next, here)
                        && let Some((_, _, since_ms)) = &mut self.progress
                    {
                        *since_ms = now_ms;
                    }
                    if acts_once(&task.kind)
                        && matches!(next, QuestNext::Play { .. } | QuestNext::Item { .. })
                    {
                        self.acted = Some((crc, now_ms + ACT_AGAIN_MS));
                    }
                    self.task = Some(task.id.clone());
                    return Ok(next);
                }
                Err(reason) => {
                    if let Some((slot, rounds)) = held {
                        self.progress = Some(slot);
                        self.rounds = rounds;
                    }
                    self.refused.push(format!("{}: {reason}", task.id));
                    if artifact {
                        // the other perks are open too, and this one would start their rounds over
                        self.stalled.push(crc);
                    }
                    why.get_or_insert(reason);
                }
            }
        }
        Err(why.unwrap_or_else(|| "no task made progress".to_owned()))
    }

    /// Whether the level has a mission board of the bot's faction.
    fn has_own_board(&self, world: &World) -> bool {
        self.guide.services.iter().any(|service| {
            service.kind == ServiceKind::FactionBoard && service.faction == Some(world.faction())
        })
    }

    /// One step of a round at the board of the bot's faction: the way there, then the take of
    /// each offered mission the bot can do; `None` when it is over, or when `again_ms` did not
    /// pass since the last round.
    fn board_round(
        &mut self,
        world: &World,
        here: [f32; 2],
        now_ms: u64,
        again_ms: u64,
    ) -> Option<QuestNext> {
        let due = self
            .board_ended_ms
            .is_none_or(|ended| ended.saturating_add(again_ms) <= now_ms);
        if !due || !self.has_own_board(world) {
            return None;
        }
        let scene = Scene {
            world,
            here,
            now_ms,
            near: &[],
        };
        let asked = self.asked.get_or_insert_default();
        match self
            .errands
            .open(&scene, Counter::Service(ServiceKind::FactionBoard))
        {
            Ok(Some(next)) => return Some(next),
            Ok(None) => {}
            Err(why) => {
                self.lines.push(format!("the mission board: {why}"));
                self.asked = None;
                self.board_ended_ms = Some(now_ms);
                return None;
            }
        }
        let offer = world.board_offers().iter().zip(0_u8..).find(|(offer, _)| {
            offer.available
                && !asked.contains(&offer.mission)
                && self
                    .guide
                    .mission_of_crc(offer.mission)
                    .is_some_and(|mission| open_mission(mission, world))
        });
        let Some((offer, index)) = offer else {
            self.asked = None;
            self.board_ended_ms = Some(now_ms);
            return None;
        };
        asked.push(offer.mission);
        Some(QuestNext::Play {
            recipe: MISSION_TAKE_RECIPE,
            choices: Choices {
                fills: vec![(SELECT_OBJECTIVE_TYPE_INDEX, Fill::Mission(index))],
                ..Choices::default()
            },
            face: here,
            hold_ms: None,
        })
    }

    /// The hand-in of the mission of `record` at its board.
    fn hand_in_mission(
        &mut self,
        scene: &Scene<'_>,
        record: &ObjectiveRecord,
    ) -> Result<QuestNext, String> {
        let board = if record.community_goal {
            ServiceKind::TownBoard
        } else {
            ServiceKind::FactionBoard
        };
        if let Some(next) = self.errands.open(scene, Counter::Service(board))? {
            return Ok(next);
        }
        if self
            .handed_in
            .is_some_and(|(instance, until)| instance == record.instance && scene.now_ms < until)
        {
            return Ok(QuestNext::Stand);
        }
        self.handed_in = Some((record.instance, scene.now_ms + ACT_AGAIN_MS));
        Ok(QuestNext::Play {
            recipe: MISSION_HAND_IN_RECIPE,
            choices: Choices {
                fills: vec![(
                    HAND_IN_MISSION_TYPE_INDEX,
                    Fill::MissionInstance(record.instance),
                )],
                ..Choices::default()
            },
            face: scene.here,
            hold_ms: None,
        })
    }

    /// The next step of `task` of the objective `record`, of which `progress` counted.
    fn play(
        &mut self,
        world: &World,
        here: [f32; 2],
        task: &GuideTask,
        (record, progress): (&ObjectiveRecord, u32),
        now_ms: u64,
    ) -> Result<QuestNext, String> {
        let guide = Arc::clone(&self.guide);
        let scene = Scene {
            world,
            here,
            now_ms,
            near: &task.places,
        };
        let missing = task.count.saturating_sub(progress).max(1);
        let in_tutorial = guide.level == TUTORIAL_LEVEL.folder;
        self.lines.extend(self.errands.fellows.take_lines());
        if !with_fellows(task)
            && let Some(next) = self.errands.fellows.idle(&scene)
        {
            return Ok(next);
        }
        // the places are those of the open world, and only what is done in the game mode counts;
        // in a private instance of the guide's level the bot is in the mode already
        let inside = dungeon::instance_enemies(&guide, world);
        if let Some(mode) = task.mode.as_deref()
            && inside.is_empty()
            && only_in_mode(&guide, task)
        {
            match self.errands.enter(&scene, mode) {
                Err(why) if matches!(task.kind, TaskKind::Kill { .. }) => return Err(why),
                Err(_) => {}
                next => return next,
            }
        }
        // a player fights the mobs of his instance out before he walks on or out
        if matches!(task.kind, TaskKind::Go | TaskKind::Leave)
            && let Some(at) = instance_foe(&guide, world, here)
        {
            return Ok(QuestNext::Fight { at });
        }
        match &task.kind {
            // The first sailor fights only once the client told that the block lesson is over.
            TaskKind::Kill { .. } if in_tutorial && !self.lesson_done => {
                self.lesson_done = true;
                Ok(QuestNext::Play {
                    recipe: LESSON_RECIPE,
                    choices: Choices {
                        fills: vec![(QTE_COMPLETED_TYPE_INDEX, Fill::Prompt(BLOCK_LESSON))],
                        ..Choices::default()
                    },
                    face: here,
                    hold_ms: None,
                })
            }
            TaskKind::CinematicEnd { name }
                if in_tutorial && name.eq_ignore_ascii_case(LAST_VIDEO) =>
            {
                Ok(watch(
                    &scene,
                    LEAVE_TUTORIAL_RECIPE,
                    &CINEMATIC_MESSAGES,
                    name,
                ))
            }
            TaskKind::Interact { tag: Some(tag) }
                if record.mission != NO_MISSION && HAND_IN_TAGS.contains(&tag.as_str()) =>
            {
                self.hand_in_mission(&scene, record)
            }
            TaskKind::Kill { enemy, .. } if enemy == PLAYER_ENEMY => match &task.mode {
                Some(mode) => self.queue_for_kills(&scene, task, mode, progress),
                // Its one place in the data is a settlement, a sanctuary: the kills count anywhere.
                None => self.trade_kills(&scene, task, None),
            },
            TaskKind::Kill { .. } | TaskKind::ControlPoint
                if guide.places_of(task).next().is_some() =>
            {
                let places: Vec<[f32; 2]> = guide.places_of(task).collect();
                let at = self
                    .rounds
                    .next(&places, KILL_ROUNDS, here, now_ms)
                    .ok_or_else(|| format!("task {} has no place", task.id))?;
                Ok(self.fight_on_mark(&scene, task, at))
            }
            TaskKind::Kill { .. } | TaskKind::Interact { .. } | TaskKind::Cyclic { .. } => self
                .errands
                .work_any(&scene, &task.id, progress, &task.sources, missing),
            // Its place is in a free-for-all area, where the two foes meet.
            TaskKind::Event { event } if event == PLAYER_KILL_EVENT => {
                self.trade_kills(&scene, task, task.places.first().copied())
            }
            TaskKind::Event { event } if event == FORT_TAKEOVER_EVENT => {
                let step = self.errands.fellows.take_fort(&scene, progress)?;
                Ok(self.fellow_step(step, now_ms))
            }
            TaskKind::Event { event } if task.sources.is_empty() => {
                self.fight_for(&scene, task, event, record.mission != NO_MISSION)
            }
            TaskKind::Event { .. } => {
                self.errands
                    .work_any(&scene, &task.id, progress, &task.sources, missing)
            }
            TaskKind::Talk { npc, topic } => {
                let npc = guide
                    .npc(npc)
                    .ok_or_else(|| self.npc_elsewhere(npc, task))?;
                let talk = topic
                    .as_deref()
                    .map_or(Talk::Plain, |topic| Talk::Topic(lowercase_crc32(topic)));
                self.talk(world, here, npc, talk, Stage::Tasks, now_ms)
            }
            TaskKind::Go => {
                let on = record_objective(&guide, record)
                    .and_then(|objective| walk_on(&objective.tasks, task));
                let places: Vec<_> = task.places.iter().copied().chain(on).collect();
                self.go(&scene, task, &places, GO_WAIT_MS)
            }
            TaskKind::Patrol { seconds } => self.go(
                &scene,
                task,
                &task.places,
                u64::from(*seconds) * MS_PER_S + GO_WAIT_MS,
            ),
            TaskKind::Leave => Ok(leave(task, here)),
            TaskKind::Have { item: None } if in_tutorial => self.errands.take_satchel(&scene),
            TaskKind::Have { item } => {
                let item = item
                    .as_deref()
                    .ok_or_else(|| format!("task {} names no item", task.id))?;
                self.errands.collect(
                    &scene,
                    (&task.id, progress),
                    (item, task.count),
                    &task.sources,
                )
            }
            TaskKind::Equip { item } => self.item(&scene, (item, &task.sources), ItemAct::Wear),
            TaskKind::UseItem { item } => self.item(&scene, (item, &task.sources), ItemAct::Use),
            TaskKind::Salvage { item } => {
                self.item(&scene, (item, &task.sources), ItemAct::Salvage)
            }
            TaskKind::Craft { recipes } => {
                let mut why = format!("no recipe of task {} is in the guide", task.id);
                for recipe in recipes.iter().filter_map(|id| guide.recipe(id)) {
                    match self.errands.craft(&scene, recipe, missing, FIRST_DEPTH) {
                        Ok(next) => return Ok(next),
                        Err(reason) => why = reason,
                    }
                }
                Err(why)
            }
            TaskKind::Play if !inside.is_empty() => self
                .rounds
                .next(inside, KILL_ROUNDS, here, now_ms)
                .map(|at| QuestNext::Fight { at })
                .ok_or_else(|| format!("the instance of task {} has no enemy", task.id)),
            TaskKind::Play => match &task.mode {
                Some(mode) => self.errands.enter(&scene, mode),
                None => Err(format!("task {} names no game mode", task.id)),
            },
            // The server gives the objective at the task's start and ends the task with it
            // (`TaskObjective`): the bot plays it once it has it, and then comes back.
            TaskKind::Objective { objective } => {
                if record_of(&guide, world, objective).is_some() {
                    self.play_first(objective)
                } else {
                    Ok(QuestNext::Stand)
                }
            }
            TaskKind::Level {
                progression: Some(progression),
                ..
            } if progression.eq_ignore_ascii_case(FISHING_SKILL) => {
                let spots = guide
                    .objectives
                    .iter()
                    .flat_map(|objective| &objective.tasks)
                    .filter(|task| matches!(task.kind, TaskKind::Fish { .. }))
                    .flat_map(|task| task.places.iter().copied());
                self.fish(world, spots, here, now_ms)
                    .ok_or_else(|| "the data has no place to fish".to_owned())
            }
            TaskKind::Level {
                progression: None,
                target,
            } => self.grow(world, here, *target, now_ms),
            // The other progressions of the data's level tasks are the faction reputations
            // (`Covenant` of the rank quests `98_C_*_RankUp`): the missions of its board raise them.
            TaskKind::Level {
                progression: Some(progression),
                target,
            } => self.raise_rank(world, here, task, (progression, *target), now_ms),
            TaskKind::Course {
                course,
                nodes,
                mounted,
                ..
            } => {
                let race_to = |to| QuestNext::Race {
                    to,
                    mounted: *mounted,
                };
                if let Some(section) = world.course_section(lowercase_crc32(course)) {
                    return nodes
                        .get(usize::from(section))
                        .map(|node| race_to(*node))
                        .ok_or_else(|| format!("the data has no node {section} of {course}"));
                }
                let start = nodes
                    .first()
                    .ok_or_else(|| format!("the data has no path of {course}"))?;
                let rule = RoundRule {
                    reach_m: COURSE_START_M,
                    wait_ms: COURSE_START_WAIT_MS,
                    roam: false,
                };
                self.rounds
                    .next(std::slice::from_ref(start), rule, here, now_ms)
                    .map(|to| {
                        if distance(here, to) > COURSE_START_M {
                            QuestNext::Walk {
                                to: to.into(),
                                arrive_m: COURSE_START_M,
                            }
                        } else {
                            race_to(to)
                        }
                    })
                    .ok_or_else(|| format!("{course} did not run at its start"))
            }
            TaskKind::CinematicStart { name } | TaskKind::CinematicEnd { name } => {
                Ok(watch(&scene, CINEMATIC_RECIPE, &CINEMATIC_MESSAGES, name))
            }
            TaskKind::Cutscene { name, .. } => {
                Ok(watch(&scene, CUTSCENE_RECIPE, &CUTSCENE_MESSAGES, name))
            }
            TaskKind::Achievement { .. } if !task.sources.is_empty() => {
                self.errands
                    .work_any(&scene, &task.id, progress, &task.sources, missing)
            }
            // An achievement that the end of another objective gives: the bot plays that one
            // first, also when the task has a mark (the trials of the rank quests: the mark of
            // `98_M_0102_d_02_TaskAchievement_TrialComplete_Ravager_V2` is their giver). Else
            // its mark is where the server sets it, or a task of the same objective or the
            // server gives it.
            TaskKind::Achievement { expression } => {
                match self.giving_objective(world, expression) {
                    Some(needed) => self.play_first(&needed),
                    None if !task.places.is_empty() => {
                        self.go(&scene, task, &task.places, GO_WAIT_MS)
                    }
                    None => Ok(QuestNext::Stand),
                }
            }
            // The server's script counts each object of the puzzle once: the bot uses the next
            // one it did not use a moment ago, and stands by while the script ends the task.
            TaskKind::Script { .. } => {
                let unused = unused_sources(&self.errands, &scene, &guide, &task.sources);
                if unused.is_empty() {
                    Ok(QuestNext::Stand)
                } else {
                    self.errands
                        .work_any(&scene, &task.id, progress, &unused, missing)
                }
            }
            TaskKind::Unlock { .. } | TaskKind::Server { .. } | TaskKind::Other { .. } => {
                Ok(QuestNext::Stand)
            }
            TaskKind::Screen { screen } => self.errands.screen(&scene, screen),
            TaskKind::Emote { emote } => {
                let mut next = at_place(&scene, EMOTE_RECIPE, Vec::new());
                if let QuestNext::Play { choices, .. } = &mut next {
                    let emote = emote.as_deref().unwrap_or(ANY_EMOTE);
                    choices.emote = Some(lowercase_crc32(emote));
                }
                Ok(next)
            }
            TaskKind::Fish { .. } => self
                .fish(world, task.places.iter().copied(), here, now_ms)
                .ok_or_else(|| format!("fishing task {} has no place", task.id)),
            TaskKind::Faction { npc } => self.join_faction(&scene, npc),
            TaskKind::Song { song } => {
                let song = guide
                    .song(song)
                    .ok_or_else(|| format!("song {song} is not in the guide"))?;
                match task.places.first() {
                    Some(place) if distance(here, *place) > GO_REACH_M => Ok(QuestNext::Walk {
                        to: (*place).into(),
                        arrive_m: GO_REACH_M,
                    }),
                    _ => self.musician.next(&mut self.errands, &scene, song),
                }
            }
            TaskKind::ControlPoint => match (battle(world, here), task.places.first()) {
                (Some(next), _) => Ok(next),
                (None, Some(place)) if distance(here, *place) > GO_REACH_M => Ok(QuestNext::Walk {
                    to: (*place).into(),
                    arrive_m: GO_REACH_M,
                }),
                (None, Some(_)) => Ok(QuestNext::Stand),
                (None, None) => Err(format!("control point task {} has no place", task.id)),
            },
            TaskKind::HouseScore => self.errands.buy_house(&scene),
        }
    }

    /// The kill trade of `task`, which counts kills of players, with a foe of the fleet
    /// ([`Fellows::trade_kills`]); `area`: the task's place in a free-for-all area. A bot with a
    /// list of quests waits for a foe; one that picks its own goes on without one.
    fn trade_kills(
        &mut self,
        scene: &Scene<'_>,
        task: &GuideTask,
        area: Option<[f32; 2]>,
    ) -> Result<QuestNext, String> {
        let waits = self.pick.is_none();
        let step = self
            .errands
            .fellows
            .trade_kills(scene, &task.id, area, waits)?;
        // A death in a kill trade is a step of the trade, not a quest too hard for the bot.
        self.deaths = 0;
        Ok(self.fellow_step(step, scene.now_ms))
    }

    /// The match of `task`, which counts kills of players in the matched game mode `mode` and
    /// counted `progress`: the bot queues alone, as a player does from the player-versus-player
    /// screen ([`Match`]), so the matchmaker may put the bots of the fleet on both teams. After a
    /// match it queues again while the task misses kills.
    ///
    /// # Errors
    ///
    /// Returns the reason when no queue of the bot serves `mode`, when the last match stopped,
    /// or when a whole match counted no kill.
    fn queue_for_kills(
        &mut self,
        scene: &Scene<'_>,
        task: &GuideTask,
        mode: &str,
        progress: u32,
    ) -> Result<QuestNext, String> {
        let Some(kind) = MatchKind::of_mode(mode).filter(|kind| KILL_MATCHES.contains(kind)) else {
            return Err(format!(
                "task {} needs kills of players in {mode}, which no queue of the bot serves",
                task.id
            ));
        };
        if let Some(last) = self.queued.take().filter(|last| last.task == task.id) {
            if last.game.refusal().is_some() {
                return Err(format!("task {}: {}", task.id, last.game.line()));
            }
            if progress <= last.progress {
                return Err(format!(
                    "task {} counted no kill of a player in a whole match ({})",
                    task.id,
                    last.game.line()
                ));
            }
        }
        self.lines
            .push(format!("task {}: queues for {mode} at {progress}", task.id));
        self.queued = Some(QueuedMatch {
            task: task.id.clone(),
            progress,
            game: Match::new(kind, ALONE),
        });
        Ok(self
            .step_queued(scene.world, scene.here, scene.now_ms)
            .unwrap_or(QuestNext::Stand))
    }

    /// The next step of the match the bot queued for, with its team's work; `None` with no
    /// match or once it is over.
    fn step_queued(&mut self, world: &World, here: [f32; 2], now_ms: u64) -> Option<QuestNext> {
        let mut queued = self.queued.take()?;
        if queued.game.over() {
            self.queued = Some(queued);
            return None;
        }
        let mut next = queued.game.step(world, here, now_ms);
        if let Some(work) = queued.game.at_work()
            && let Some(step) = self.team_work(work, world, here, now_ms)
        {
            next = step;
        }
        let over = queued.game.over();
        self.task = Some(queued.task.clone());
        self.queued = Some(queued);
        // A death in a match is a step of the match, not a quest too hard for the bot.
        self.deaths = 0;
        (!over).then(|| self.fellow_step(Step::waits(next), now_ms))
    }

    /// The next step of `step`, of a task with fellows: a wait for a fellow or for the game is no
    /// stall of the task.
    fn fellow_step(&mut self, step: Step, now_ms: u64) -> QuestNext {
        if step.waits
            && let Some((_, _, since_ms)) = &mut self.progress
        {
            *since_ms = now_ms;
        }
        step.next
    }

    /// The fight that ends with the game event `event` of `task`: at an event of the map that gives
    /// it, else in the instance of the task's game mode at its mobs ([`mode_enemies`]) with the
    /// touch pickups there ([`Errands::fight_with_pickups`]), else at
    /// the places of the task or of the level's mobs, else where the bot stood when the task
    /// began. A mission (`of_mission`) names an event of the map and nothing else.
    fn fight_for(
        &mut self,
        scene: &Scene<'_>,
        task: &GuideTask,
        event: &str,
        of_mission: bool,
    ) -> Result<QuestNext, String> {
        let guide = Arc::clone(&self.guide);
        if let Some(at) = place_of_reward(&guide, scene.world, scene.here, event) {
            return Ok(work_at(&guide, &mut self.errands, scene, at));
        }
        let in_mode = mode_enemies(&guide, scene.world, task);
        let places = match in_mode {
            Some(enemies) => enemies,
            None if task.places.is_empty() => &guide.enemies,
            None => &task.places,
        };
        let at = self
            .rounds
            .next(places, KILL_ROUNDS, scene.here, scene.now_ms);
        if let Some(at) = at {
            // in a game mode's instance the touch pickups by its mobs are part of the fight
            return Ok(if in_mode.is_some() {
                self.errands.fight_with_pickups(scene, at)
            } else {
                QuestNext::Fight { at }
            });
        }
        if of_mission {
            return Err(format!(
                "no event on the map that the bot can beat gives {event}"
            ));
        }
        let crc = lowercase_crc32(&task.id);
        let at = match self.stand {
            Some((of, at)) if of == crc => at,
            _ => scene.here,
        };
        self.stand = Some((crc, at));
        Ok(QuestNext::Fight { at })
    }

    /// The talk with the recruiter `npc` that joins its faction: the one the objective in hand is
    /// closed to.
    fn join_faction(&mut self, scene: &Scene<'_>, npc: &str) -> Result<QuestNext, String> {
        let guide = Arc::clone(&self.guide);
        let faction = self
            .list
            .front()
            .and_then(|id| guide.objective(id))
            .and_then(|objective| match objective.required_faction {
                Some(FactionNeed::NotOf(faction)) => Some(faction),
                Some(FactionNeed::Of(_)) | None => None,
            })
            .ok_or("the objective names no faction to join")?;
        let recruiter = guide
            .npc(npc)
            .ok_or_else(|| format!("the recruiter {npc} has no place"))?;
        let object = GuideObject {
            place: recruiter.place,
            id: recruiter.actor,
            tags: Vec::new(),
        };
        let mut next = self.errands.use_object(
            scene,
            &object,
            ObjectUse {
                recipe: FACTION_RECIPE,
                kind: TALK_KIND,
                name: &recruiter.name,
                gatherable: None,
                hold_ms: 0,
            },
            vec![(SET_FACTION_TYPE_INDEX, Fill::Faction(faction))],
        )?;
        if let QuestNext::Play { choices, .. } = &mut next {
            choices.left_out.push(UPDATE_TRACKED_OBJECTIVES_TYPE_INDEX);
        }
        Ok(next)
    }

    /// Does `act` with one of item `item`, once it is in the bag: the task's own sources `own`
    /// come before those of the item.
    fn item(
        &mut self,
        scene: &Scene<'_>,
        (item, own): (&str, &[GuideSource]),
        act: ItemAct,
    ) -> Result<QuestNext, String> {
        let index = self
            .guide
            .item_index(item)
            .ok_or_else(|| format!("item {item} has no client item index"))?;
        if act == ItemAct::Wear && scene.world.wears(index) {
            return Ok(QuestNext::Stand);
        }
        let next = self.errands.obtain(scene, item, 1, own, FIRST_DEPTH)?;
        Ok(next.unwrap_or(QuestNext::Item { act, index }))
    }

    /// The fight at `at`, a place of `task`. Where the data gives the place's height
    /// ([`GuideTask::floors`]), the bot first stands on its mark and then fights there: from
    /// another floor the hunt goes after the enemies of its own floor only
    /// (`06A_MSQ_12_DefeatPirateCaptain_kill_pirateCaptain`, live 2026-12-31 17:29 to 17:39 UTC:
    /// the captain stood on a deck 8 m over the shore, and the bot hit 14 other mobs and never
    /// him; the retail player walked up onto the deck to him).
    fn fight_on_mark(&mut self, scene: &Scene<'_>, task: &GuideTask, at: [f32; 2]) -> QuestNext {
        let goal = floor_goal(task, at);
        let on_mark = distance(scene.here, at) <= KILL_MARK_M
            && scene
                .world
                .own_place()
                .is_none_or(|feet| goal.is_on_floor(feet.z()));
        if goal.height_m.is_none() || on_mark {
            self.rounds.fight_at(at);
        }
        if self.rounds.fights_at(at) {
            return QuestNext::Fight { at };
        }
        // the wait at the place starts on its mark
        self.rounds.progress();
        QuestNext::Walk {
            to: goal,
            arrive_m: KILL_MARK_M,
        }
    }

    /// The walk of a go-to task: each of its places in turn, `wait_ms` at each, until the task
    /// counts. A place whose height the data gives ([`GuideTask::floors`]) is reached only on
    /// its floor: a quest volume over or under the bot does not hold it (`9401_Goto_Cave`, a cave
    /// 14 m under the rock the bot stood on, live 2026-12-31).
    fn go(
        &mut self,
        scene: &Scene<'_>,
        task: &GuideTask,
        places: &[[f32; 2]],
        wait_ms: u64,
    ) -> Result<QuestNext, String> {
        let rule = RoundRule {
            reach_m: GO_REACH_M,
            wait_ms,
            roam: false,
        };
        let here = scene.here;
        let place = self
            .rounds
            .next(places, rule, here, scene.now_ms)
            .ok_or_else(|| {
                format!(
                    "task {} did not count at any of its {} places",
                    task.id,
                    places.len()
                )
            })?;
        let goal = floor_goal(task, place);
        let off_floor = scene
            .world
            .own_place()
            .is_some_and(|feet| !goal.is_on_floor(feet.z()));
        if off_floor {
            // not there yet: the wait at the place starts on its floor
            self.rounds.progress();
        }
        Ok(if off_floor || distance(here, place) > GO_MARK_M {
            QuestNext::Walk {
                to: goal,
                arrive_m: GO_MARK_M,
            }
        } else {
            QuestNext::Stand
        })
    }

    /// The fight for experience until the character has level `target`: at the enemies of the
    /// quests a little under its level ([`Self::hunt`]), as a bot that picks its own quests
    /// fights while no quest is open to it.
    fn grow(
        &mut self,
        world: &World,
        here: [f32; 2],
        target: u32,
        now_ms: u64,
    ) -> Result<QuestNext, String> {
        self.hunt(world, here, now_ms)
            .map(|at| QuestNext::Fight { at })
            .ok_or_else(|| {
                format!(
                    "it needs character level {target}, and no quest near level {} has enemies \
                     with a place",
                    world.level()
                )
            })
    }

    /// The hunting place the bot fights at now: the places of [`hunting_places`] in rounds, as
    /// the places of a kill task, so a place whose enemies are dead gives way to the next one
    /// (live 2026-12-31 07:51 to 09:03: the one nearest place gave 2 kills in 10 minutes).
    fn hunt(&mut self, world: &World, here: [f32; 2], now_ms: u64) -> Option<[f32; 2]> {
        let places = hunting_places(&self.guide, world);
        self.rounds.next(&places, KILL_ROUNDS, here, now_ms)
    }

    /// Puts the objective `needed`, which the one in hand waits for, at the front of the list:
    /// the bot plays it, and then the one in hand again, as a player does. Each objective goes
    /// first only once ([`Self::firsts`]).
    fn play_first(&mut self, needed: &str) -> Result<QuestNext, String> {
        if objective_or_mission(&self.guide, needed).is_none() {
            return Err(format!(
                "it needs the objective {needed} first, which is not in the quest guide"
            ));
        }
        let in_hand = self
            .list
            .front()
            .is_some_and(|id| id.eq_ignore_ascii_case(needed));
        if in_hand
            || self
                .firsts
                .iter()
                .any(|first| first.eq_ignore_ascii_case(needed))
        {
            return Err(format!(
                "it needs the objective {needed} first, which did not end what it waits for"
            ));
        }
        self.firsts.push(needed.to_owned());
        Ok(self.put_first(needed))
    }

    /// Puts the objective or mission `id` at the front of the list, to play it now.
    fn put_first(&mut self, id: &str) -> QuestNext {
        self.list.retain(|listed| !listed.eq_ignore_ascii_case(id));
        self.list.push_front(id.to_owned());
        self.stage = Stage::Start;
        self.start_over();
        QuestNext::Stand
    }

    /// The next step of the faction rank task `task`, which needs `target` points of the faction
    /// reputation `progression`: as a player raises it, the bot plays the missions of its faction
    /// it has, one at a time, and takes new ones at its faction's board when it has none. A
    /// mission's success event pays the reputation (data: `FactionMission_C_06_EXP_01_quest`
    /// ends with `Faction++V2_25`, `FactionReputation` 1085); a mission that did not raise it
    /// ends the task.
    fn raise_rank(
        &mut self,
        world: &World,
        here: [f32; 2],
        task: &GuideTask,
        (progression, target): (&str, u32),
        now_ms: u64,
    ) -> Result<QuestNext, String> {
        let needs = format!("it needs {target} points of {progression}");
        if world.faction() == NO_FACTION {
            return Err(format!("{needs}, and the character has no faction"));
        }
        let crc = lowercase_crc32(&task.id);
        let (_, points) = world.progression(progression);
        let mission = world
            .own_objectives()
            .iter()
            .filter(|record| record.mission != NO_MISSION)
            .find_map(|record| self.guide.mission_of_crc(record.mission))
            .map(|mission| mission.id.clone());
        if let Some(mission) = mission {
            if self.rank_points == Some((crc, points)) {
                return Err(format!(
                    "{needs}, and the mission it played last did not raise them"
                ));
            }
            self.rank_points = Some((crc, points));
            return Ok(self.put_first(&mission));
        }
        if !self.has_own_board(world) {
            return Err(format!(
                "{needs}, and the level has no board of its faction"
            ));
        }
        Ok(self
            .board_round(world, here, now_ms, BOARD_OFFERS_MS)
            .unwrap_or(QuestNext::Stand))
    }

    /// The objective of the guide, other than the one in hand, that gives an achievement that
    /// `expression` needs and the character of `world` does not hold ([`gives_achievement`]). An
    /// achievement that a task of the objective in hand unlocks comes from no other one: its
    /// check is one branch of a choice, which ends when the player did that step before
    /// (`99B_MSQ_10_d_03_01_01_SoulTrialCompleteCheck` waits for `02_UndercroftComplete`, which
    /// `99B_MSQ_10_d_03_02_01_UndercroftComplete` of the same objective unlocks; else the bot
    /// took the twin `99B_MSQ_10_cleansefort_alt`, which unlocks it too, with the same giver).
    fn giving_objective(&self, world: &World, expression: &str) -> Option<String> {
        let in_hand = self.list.front()?;
        let own = objective_or_mission(&self.guide, in_hand);
        needed_achievements(expression)
            .filter(|name| {
                !self
                    .guide
                    .achievement(name)
                    .is_some_and(|bit| world.has_achievement(bit))
            })
            .filter(|name| !own.is_some_and(|own| gives_achievement(own, name)))
            .find_map(|name| {
                self.guide.objectives.iter().find(|objective| {
                    !objective.id.eq_ignore_ascii_case(in_hand)
                        && gives_achievement(objective, name)
                })
            })
            .map(|objective| objective.id.clone())
    }

    /// Whether the task `crc` (0: none the guide knows) made no progress past `progress` for
    /// [`TASK_STALL_MS`]. Progress and a new task start the wait and the rounds over.
    fn stalls(&mut self, crc: u32, progress: u32, now_ms: u64) -> bool {
        match self.progress {
            Some((held_crc, held, since)) if held_crc == crc && held == progress => {
                now_ms.saturating_sub(since) >= TASK_STALL_MS
            }
            held => {
                if held.is_some_and(|(held_crc, _, _)| held_crc == crc) {
                    self.rounds.progress();
                    self.errands.counted(now_ms);
                    self.deaths = 0;
                } else {
                    self.rounds = Rounds::default();
                }
                self.progress = Some((crc, progress, now_ms));
                false
            }
        }
    }

    /// The walk to `npc` and the talk `talk` with it; after the talk the objective is at `then`.
    fn talk(
        &mut self,
        world: &World,
        here: [f32; 2],
        npc: &GuideNpc,
        talk: Talk,
        then: Stage,
        now_ms: u64,
    ) -> Result<QuestNext, String> {
        let place = flat(npc.place);
        if !self
            .errands
            .reached(world, here, now_ms, npc.place, TALK_REACH_M)
        {
            return Ok(QuestNext::Walk {
                to: npc.place.into(),
                arrive_m: TALK_REACH_M,
            });
        }
        let target = object_raw_id(world, npc.actor, npc.place).ok_or_else(|| {
            format!(
                "the NPC {} is not in view and has no actor id in the quest guide",
                npc.id
            )
        })?;
        let recipe = match talk {
            Talk::Topic(_) => TOPIC_RECIPE,
            Talk::Accept(_) | Talk::HandIn(_) | Talk::Plain => TALK_RECIPE,
        };
        let choices = self.talk_choices(target, &npc.name, talk);
        self.enter(then, now_ms);
        Ok(QuestNext::Play {
            recipe,
            choices,
            face: place,
            hold_ms: None,
        })
    }

    /// The choices of the talk `talk` with the object `target` named `name`: the interaction
    /// names it, its end names the same interaction, and the talk's own messages carry the
    /// objective or the topic; the messages the talk does not have stay out. The bot pins no
    /// objective (1458 stays out).
    fn talk_choices(&mut self, target: [u8; RAW_ID_LEN], name: &str, talk: Talk) -> Choices {
        let target_entity = facet_of_raw_id(&target);
        let interaction = self.errands.interaction_id();
        let request = InteractionRequest {
            target,
            target_entity,
            interaction,
            kind: TALK_KIND,
            gatherable: None,
        };
        let mut fills = vec![(
            CANCEL_INTERACTION_TYPE_INDEX,
            Fill::InteractionEnd {
                target,
                target_entity,
                interaction,
            },
        )];
        let mut left_out = vec![UPDATE_TRACKED_OBJECTIVES_TYPE_INDEX];
        match talk {
            Talk::Accept(objective) => {
                fills.push((ACCEPT_OBJECTIVE_TYPE_INDEX, Fill::Objective(objective)));
                left_out.push(COMPLETE_OBJECTIVE_TYPE_INDEX);
            }
            Talk::HandIn(objective) => {
                fills.push((COMPLETE_OBJECTIVE_TYPE_INDEX, Fill::Objective(objective)));
                left_out.push(ACCEPT_OBJECTIVE_TYPE_INDEX);
            }
            Talk::Topic(topic) => {
                fills.push((REQUEST_TOPIC_TYPE_INDEX, Fill::Topic(topic)));
                fills.push((FINISHED_TOPICS_TYPE_INDEX, Fill::Topic(topic)));
            }
            Talk::Plain => {
                left_out.extend([ACCEPT_OBJECTIVE_TYPE_INDEX, COMPLETE_OBJECTIVE_TYPE_INDEX]);
            }
        }
        Choices {
            interaction: Bit8::of_interaction(request, name.as_bytes()).ok(),
            fills,
            left_out,
            ..Choices::default()
        }
    }

    /// Stands for the answer to a talk; fails with `why` after [`ANSWER_WAIT_MS`].
    fn wait_answer(&self, id: &str, why: &str, now_ms: u64) -> Result<QuestNext, String> {
        if now_ms.saturating_sub(self.since_ms) >= ANSWER_WAIT_MS {
            return Err(format!("{why} ({id})"));
        }
        Ok(QuestNext::Stand)
    }

    fn enter(&mut self, stage: Stage, now_ms: u64) {
        self.stage = stage;
        self.since_ms = now_ms;
    }

    /// Ends objective `id` with the report line `why` and goes on to the next one.
    fn finish(&mut self, id: &str, why: &str, now_ms: u64) {
        if why != DONE
            && let Some(pick) = self.pick.as_mut()
        {
            pick.put_aside(id, now_ms);
        }
        self.lines.push(format!("{id}: {why}"));
        self.list.pop_front();
        self.stage = Stage::Start;
        self.start_over();
    }
}

/// Whether `objective` sets the achievement `name`: at its end, or with a task that unlocks it
/// (`C10A_M3_OxenListenedTo` of `C10A_M3_MedusaRaidVector` sets `C10A_ListenToOxen`, which a task
/// of `C10A_M1_CutlassKeys` waits for).
fn gives_achievement(objective: &GuideObjective, name: &str) -> bool {
    objective
        .achievement
        .as_deref()
        .is_some_and(|gives| gives.eq_ignore_ascii_case(name))
        || objective.tasks.iter().any(|task| {
            matches!(&task.kind, TaskKind::Unlock { achievement } if achievement.eq_ignore_ascii_case(name))
        })
}

/// The objective `id` of `guide`, or the template of its mission `id`.
fn objective_or_mission<'g>(guide: &'g QuestGuide, id: &str) -> Option<&'g GuideObjective> {
    guide
        .objective(id)
        .or_else(|| guide.mission(id).map(|mission| &mission.objective))
}

/// The own record of the objective or the mission `id`, while it is active.
pub fn record_of<'w>(
    guide: &QuestGuide,
    world: &'w World,
    id: &str,
) -> Option<&'w ObjectiveRecord> {
    let crc = lowercase_crc32(id);
    let mission = guide.objective(id).is_none() && guide.mission(id).is_some();
    world.own_objectives().iter().find(|record| {
        if mission {
            record.mission == crc
        } else {
            record.objective == crc
        }
    })
}

/// Whether the bot plays `id` before it looks for missions: what it has already, and the main
/// story.
fn comes_first(guide: &QuestGuide, world: &World, id: &str) -> bool {
    record_of(guide, world, id).is_some()
        || guide
            .objective(id)
            .is_some_and(|objective| objective.kind.eq_ignore_ascii_case(MAIN_STORY_KIND))
}

/// Whether the bot of `world` takes the mission `mission` when a board offers it.
fn open_mission(mission: &GuideMission, world: &World) -> bool {
    let (least, most) = mission.levels;
    !mission.pvp
        && least.is_none_or(|least| least <= world.level())
        && most.is_none_or(|most| world.level() <= most)
        && mission
            .faction
            .is_none_or(|needed| needed.met_by(world.faction()))
}

/// A match the bot queued for, for a task that counts kills of players in its game mode.
#[derive(Debug, Clone)]
struct QueuedMatch {
    /// The task's id.
    task: String,
    /// What the task counted when the bot queued.
    progress: u32,
    game: Match,
}

/// Whether `task` is played with other players ([`Fellows`]): kills of players, a fort take, or a
/// game mode of its own or of a source.
fn with_fellows(task: &GuideTask) -> bool {
    let fights_players = match &task.kind {
        TaskKind::Kill { enemy, .. } => enemy == PLAYER_ENEMY,
        TaskKind::Event { event } => PLAYER_EVENTS.contains(&event.as_str()),
        _ => false,
    };
    fights_players
        || task.mode.is_some()
        || task
            .sources
            .iter()
            .any(|source| matches!(source, GuideSource::Play { .. }))
}

/// Whether nothing in the level of `guide` serves `task`, which has a game mode: some of its steps
/// are done at the door (`09A_M12_FightMedusa` talks with Taurus 4 m from it).
fn only_in_mode(guide: &QuestGuide, task: &GuideTask) -> bool {
    let is_here = |source: &GuideSource| match source {
        GuideSource::Kill { enemy } => !guide.spawns_of(enemy).is_empty(),
        GuideSource::Gather { gatherable, .. } => guide
            .gatherable(gatherable)
            .is_some_and(|gatherable| !gatherable.objects.is_empty()),
        GuideSource::Chest | GuideSource::Play { .. } => false,
        _ => true,
    };
    match &task.kind {
        TaskKind::Kill { enemy, .. } => enemy != PLAYER_ENEMY,
        TaskKind::Event { event } if PLAYER_EVENTS.contains(&event.as_str()) => false,
        TaskKind::Go => task.places.is_empty(),
        TaskKind::Talk { npc, .. } => guide.npc(npc).is_none(),
        TaskKind::Event { .. }
        | TaskKind::Interact { .. }
        | TaskKind::Cyclic { .. }
        | TaskKind::Achievement { .. } => !task.sources.iter().any(is_here),
        TaskKind::Have { item: Some(item) } => {
            let mut sources = task.sources.iter().chain(guide.item_sources(item));
            !sources.any(is_here)
        }
        _ => false,
    }
}

/// Whether the bot does the one act of a task of kind `kind` and then waits for it to count.
const fn acts_once(kind: &TaskKind) -> bool {
    matches!(
        kind,
        TaskKind::Screen { .. }
            | TaskKind::Emote { .. }
            | TaskKind::Faction { .. }
            | TaskKind::CinematicStart { .. }
            | TaskKind::CinematicEnd { .. }
            | TaskKind::Cutscene { .. }
            | TaskKind::Equip { .. }
            | TaskKind::UseItem { .. }
            | TaskKind::Salvage { .. }
    )
}

/// The recipe `recipe` with `fills` at the first place of the task, or the walk there.
fn at_place(scene: &Scene<'_>, recipe: &'static str, fills: Vec<(u64, Fill)>) -> QuestNext {
    match scene.near.first() {
        Some(place) if distance(scene.here, *place) > GO_REACH_M => QuestNext::Walk {
            to: (*place).into(),
            arrive_m: GO_REACH_M,
        },
        _ => QuestNext::Play {
            recipe,
            choices: Choices {
                fills,
                ..Choices::default()
            },
            face: scene.here,
            hold_ms: None,
        },
    }
}

/// The recipe `recipe` that watches the video or cutscene `name`, which its `messages` name.
fn watch(scene: &Scene<'_>, recipe: &'static str, messages: &[u64], name: &str) -> QuestNext {
    let scene_id = lowercase_crc32(name);
    let fills = messages
        .iter()
        .map(|message| (*message, Fill::Scene(scene_id)))
        .collect();
    at_place(scene, recipe, fills)
}

/// The objective of `guide` that `record` is of.
fn record_objective<'g>(
    guide: &'g QuestGuide,
    record: &ObjectiveRecord,
) -> Option<&'g GuideObjective> {
    guide
        .objectives
        .iter()
        .find(|objective| lowercase_crc32(&objective.id) == record.objective)
}

/// Where a player walks on to when nothing counts at the mark of the go-to task `task`: the mark
/// of the next go-to task of `tasks`, within [`WALK_ON_M`]. The area that counts may lie behind
/// the mark (the ruins door of the tutorial: its mark is 9 m from the middle of its area).
fn walk_on(tasks: &[GuideTask], task: &GuideTask) -> Option<[f32; 2]> {
    let mark = *task.places.last()?;
    tasks
        .iter()
        .skip_while(|other| other.id != task.id)
        .skip(1)
        .filter(|other| matches!(other.kind, TaskKind::Go))
        .find_map(|other| other.places.first().copied())
        .filter(|on| distance(mark, *on) <= WALK_ON_M)
}

/// The tasks of `tasks` (a tree's leaves in order) that come next when those of `listed` (CRC-32
/// of the lowercase ids) are over: the first one that is still open, and the tasks of the other
/// branches beside it where one branch is enough ([`GuideTask::choices`]). A branch with every
/// task over closes the branches beside it.
fn next_tasks<'t>(tasks: &'t [GuideTask], listed: &[u32]) -> Vec<&'t GuideTask> {
    let over = |task: &GuideTask| listed.contains(&lowercase_crc32(&task.id));
    let closed = |task: &GuideTask| {
        task.choices.iter().any(|(container, branch)| {
            let mut finished: BTreeMap<usize, bool> = BTreeMap::new();
            for beside in tasks {
                for (other, at) in &beside.choices {
                    if other == container && at != branch {
                        *finished.entry(*at).or_insert(true) &= over(beside);
                    }
                }
            }
            finished.into_values().any(|finished| finished)
        })
    };
    let open: Vec<&GuideTask> = tasks
        .iter()
        .filter(|task| !over(task) && !closed(task))
        .collect();
    let Some((first, later)) = open.split_first() else {
        return Vec::new();
    };
    let beside = later.iter().filter(|task| {
        task.choices.iter().any(|(container, branch)| {
            first
                .choices
                .iter()
                .any(|(other, at)| other == container && at != branch)
        })
    });
    std::iter::once(first).chain(beside).copied().collect()
}

/// Whether the enemy of the kill task `task`, one branch of a choice, lies dead and did not count:
/// the tutorial's captain ends by himself, and the client goes on with the cutscene of the other
/// branch (`newchar-retail-2026-09-18`).
fn ended_unkilled(guide: &QuestGuide, world: &World, task: &GuideTask) -> bool {
    matches!(task.kind, TaskKind::Kill { .. })
        && !task.choices.is_empty()
        && guide
            .places_of(task)
            .any(|place| world.has_dead_mob(place, FIGHT_PLACE_M))
}

/// The open tasks of an artifact's tree `tasks` (wear it, three perks, its upgrade) and what
/// counted of each, by the own `entries`: all perks run at once while the artifact is worn, though
/// the server lists one only once it counted (`artifact_perk_unlock` 16.13 to 494.88 s).
fn artifact_tasks<'t>(tasks: &'t [GuideTask], entries: &[&TaskEntry]) -> Vec<(&'t GuideTask, u32)> {
    let entry = |task: &GuideTask| {
        let crc = lowercase_crc32(&task.id);
        entries.iter().find(|entry| entry.task == crc)
    };
    let open = |task: &&GuideTask| {
        entry(task).is_none_or(|entry| {
            !matches!(
                entry.state,
                TaskWireState::Complete | TaskWireState::CompleteActive
            )
        })
    };
    let [wear, perks @ .., upgrade] = tasks else {
        return Vec::new();
    };
    let mut next: Vec<&GuideTask> = perks.iter().filter(open).collect();
    if next.is_empty() {
        next.push(upgrade);
    } else if open(&wear) {
        next = vec![wear];
    }
    next.into_iter()
        .map(|task| (task, entry(task).map_or(0, |entry| entry.progress)))
        .collect()
}

/// What counts as progress of `task`, of which `progress` counted, on the stall clock
/// ([`TASK_STALL_MS`]): for a character level the experience, which grows long before the level
/// does; for a faction rank the points of its reputation; else what counted.
fn clock_progress(task: &GuideTask, progress: u32, world: &World) -> u32 {
    match &task.kind {
        TaskKind::Level {
            progression: None, ..
        } => experience(world),
        TaskKind::Level {
            progression: Some(progression),
            ..
        } if !progression.eq_ignore_ascii_case(FISHING_SKILL) => {
            let (_, points) = world.progression(progression);
            u32::try_from(points).unwrap_or(u32::MAX)
        }
        _ => progress,
    }
}

/// The own experience of `world`; nothing before the server sent it.
fn experience(world: &World) -> u32 {
    world.growth().experience().unwrap_or_default()
}

/// Whether the server ends `task` by itself, with nothing the bot can do for it.
const fn waits_on_server(task: &GuideTask) -> bool {
    match &task.kind {
        TaskKind::Achievement { .. } | TaskKind::Event { .. } | TaskKind::Script { .. } => {
            task.sources.is_empty()
        }
        TaskKind::Unlock { .. } | TaskKind::Server { .. } | TaskKind::Other { .. } => true,
        _ => false,
    }
}

/// Where the mobs of the game mode of `task` stand while the bot is in its instance: in the
/// guide's own level, or in the level of the mode, whose guide holds them
/// ([`dungeon::instance_enemies`]). The task's pin is the door in the open world, no place in the
/// instance: `Quest_18025_Task_6` (`17_MSQ_DraculaFinal_GlobalSuccess`) names the open-world
/// (3306.6, 5598.9) in the guide of `nw_trial_dw_dracula`, whose mob stands at (1167, 900); the
/// pin of `Quest_18018_Task_18` stands 47 m and 53 m off two of the four `QuestWolf` mobs.
fn mode_enemies<'g>(
    guide: &'g QuestGuide,
    world: &World,
    task: &GuideTask,
) -> Option<&'g [[f32; 2]]> {
    task.mode.as_ref()?;
    let inside = dungeon::instance_enemies(guide, world);
    (!inside.is_empty()).then_some(inside)
}

/// The place of the nearest living mob in view where the mobs of the bot's instance stand
/// ([`dungeon::instance_enemies`]): within [`KILL_AREA_M`] of one of their places and
/// [`FIGHT_HEIGHT_M`] of the bot's feet. Retail `99a_msq_15_ritual-The-Ritual`: the player
/// walked out of the Heartforge arena only once its fight was over (game mode state 2 at
/// 211.5 s, out at 278 s).
fn instance_foe(guide: &QuestGuide, world: &World, here: [f32; 2]) -> Option<[f32; 2]> {
    let stand = dungeon::instance_enemies(guide, world);
    let feet_z = world.own_place().map(|feet| feet.z());
    world
        .enemies()
        .filter_map(|(_, seen)| seen.place)
        .filter(|place| feet_z.is_none_or(|z| (place.z() - z).abs() <= FIGHT_HEIGHT_M))
        .map(|place| [place.x, place.y])
        .filter(|place| stand.iter().any(|at| distance(*at, *place) <= KILL_AREA_M))
        .min_by(|a, b| distance(here, *a).total_cmp(&distance(here, *b)))
}

/// The sources of `sources` that the bot may use now: each gather of an object that it did not
/// use a moment ago and that is not spent ([`Errands::may_use`]), and each source of another
/// kind.
fn unused_sources(
    errands: &Errands,
    scene: &Scene<'_>,
    guide: &QuestGuide,
    sources: &[GuideSource],
) -> Vec<GuideSource> {
    sources
        .iter()
        .filter(|source| match source {
            GuideSource::Gather { gatherable, .. } => {
                guide.gatherable(gatherable).is_some_and(|known| {
                    known
                        .objects
                        .iter()
                        .any(|object| errands.may_use(scene, object))
                })
            }
            _ => true,
        })
        .cloned()
        .collect()
}

/// The walk out of the places of `task`: straight away from the nearest one, until [`LEAVE_M`]
/// off.
fn leave(task: &GuideTask, here: [f32; 2]) -> QuestNext {
    let nearest = task
        .places
        .iter()
        .map(|place| (distance(here, *place), *place))
        .min_by(|(a, _), (b, _)| a.total_cmp(b));
    let Some((away, place)) = nearest else {
        return QuestNext::Stand;
    };
    if away >= LEAVE_M {
        return QuestNext::Stand;
    }
    // On the very place each way leads out.
    let [east, north] = if away > 0.0 {
        [(here[0] - place[0]) / away, (here[1] - place[1]) / away]
    } else {
        [1.0, 0.0]
    };
    QuestNext::Walk {
        to: [
            place[0] + east * (LEAVE_M + GO_REACH_M),
            place[1] + north * (LEAVE_M + GO_REACH_M),
        ]
        .into(),
        arrive_m: GO_REACH_M,
    }
}

/// The goal of `place`, a place of `task`, with the height of its floor when the data gives one
/// ([`GuideTask::floors`], [`FLOOR_MATCH_M`]).
fn floor_goal(task: &GuideTask, place: [f32; 2]) -> Goal {
    Goal {
        place,
        height_m: task
            .floors
            .iter()
            .find(|floor| distance(flat(**floor), place) <= FLOOR_MATCH_M)
            .map(|[_, _, height_m]| *height_m),
    }
}

/// East and north of `place`, m.
pub(crate) const fn flat(place: [f32; 3]) -> [f32; 2] {
    [place[0], place[1]]
}

/// The achievements a `RequiredAchievementExpression` needs: every name in it that is not
/// negated (`A && !B || (C)` needs `A` and `C`). An `||` asks for one of its names; the list
/// order waits for all of them, which only moves the objective later.
fn needed_achievements(expression: &str) -> impl Iterator<Item = &str> {
    expression
        .split(|c: char| {
            !(c.is_ascii_alphanumeric() || c == ACHIEVEMENT_NAME_MARK || c == NEGATION)
        })
        .filter(|name| !name.is_empty() && !name.starts_with(NEGATION))
}

#[cfg(test)]
mod tests {
    use nw_formats::quest_guide::{
        GuideGates, GuideGatherable, GuideItem, GuideMode, GuideService,
    };
    use nw_messages::objective_interactor::MissionParams;

    use super::*;
    use crate::errand::{BOARD_CLOSE_RECIPE, FACTION_BOARD_RECIPE, USE_REACH_M};

    const QUEST: &str = "01_Intro";
    const KILL: &str = "01_Intro_Kill";
    const GIVER: &str = "01_Giver";
    const GIVER_ACTOR: u64 = 0xcd48_5509_1949_635f;
    const INSTANCE: u64 = 77;
    const GIVER_PLACE: [f32; 3] = [100.0, 0.0, 0.0];
    const KILL_PLACE: [f32; 2] = [0.0, 200.0];

    #[test]
    fn a_level_guide_is_read_when_asked_and_shared_while_held() {
        const DUNGEON: &str = "nw_dungeon_test";
        const NPC: &str = "NPC_Test";
        let levels = tempfile::tempdir().expect("a folder");
        let write = |level: &str, guide: &QuestGuide| {
            let folder = levels.path().join(level);
            std::fs::create_dir(&folder).expect("a level folder");
            let text = serde_json::to_vec(guide).expect("a guide");
            std::fs::write(folder.join(QUEST_GUIDE_FILE), text).expect("written");
        };
        let open_world = QuestGuide {
            level: OPEN_WORLD_LEVEL.folder.to_owned(),
            ..QuestGuide::default()
        };
        let dungeon = QuestGuide {
            level: DUNGEON.to_owned(),
            npcs: vec![GuideNpc {
                id: NPC.to_owned(),
                name: String::new(),
                place: [0.0; 3],
                actor: None,
            }],
            ..QuestGuide::default()
        };
        write(OPEN_WORLD_LEVEL.folder, &open_world);
        write(DUNGEON, &dungeon);
        let guides = LevelGuides::of_folder(levels.path()).expect("the guides");
        assert_eq!(guides.level_of_npc(NPC), Some(DUNGEON));
        assert_eq!(guides.get("nw_no_guide"), None);
        let held = guides.get(DUNGEON).expect("read when asked");
        assert_eq!(*held, dungeon);
        let again = guides.get(DUNGEON).expect("in memory");
        assert!(Arc::ptr_eq(&held, &again), "one copy for every bot");
        drop((held, again));
        assert_eq!(
            guides.read.lock().expect("the cache")[DUNGEON].strong_count(),
            0
        );
        assert_eq!(
            guides.first().map(|guide| guide.level.clone()).as_deref(),
            Some(OPEN_WORLD_LEVEL.folder)
        );
    }

    #[test]
    fn an_expedition_is_known_by_its_level_when_the_guide_has_its_mobs() {
        const LEVEL: &str = "nw_dungeon_windsward_00";
        const EXPEDITION: &str = "DungeonAmrine";
        let expedition_in = |enemies| {
            let level = QuestGuide {
                enemies,
                gates: vec![GuideGates {
                    modes: vec!["Arena3v3".to_owned(), EXPEDITION.to_owned()],
                    ..GuideGates::default()
                }],
                ..QuestGuide::default()
            };
            let guides = LevelGuides::from([(LEVEL.to_owned(), Arc::new(level))]);
            let quester = Quester::new(Arc::default(), Vec::new(), 1).in_levels(Arc::new(guides));
            let world = World::default().in_instance(LEVEL, INSTANCE, GIVER_PLACE);
            quester.expedition(&world)
        };
        assert_eq!(expedition_in(vec![KILL_PLACE]).as_deref(), Some(EXPEDITION));
        assert_eq!(expedition_in(Vec::new()), None);
    }

    fn objective(id: &str, need: Option<&str>, gives: Option<&str>) -> GuideObjective {
        GuideObjective {
            id: id.to_owned(),
            kind: MAIN_STORY_KIND.to_owned(),
            required_achievement: need.map(str::to_owned),
            achievement: gives.map(str::to_owned),
            givers: vec![GIVER.to_owned()],
            turn_in: Some(GIVER.to_owned()),
            tasks: vec![GuideTask {
                id: KILL.to_owned(),
                kind: TaskKind::Kill {
                    enemy: "Grunt".to_owned(),
                    bound: false,
                },
                count: 2,
                places: vec![KILL_PLACE],
                ..GuideTask::default()
            }],
            ..GuideObjective::default()
        }
    }

    fn guide() -> Arc<QuestGuide> {
        Arc::new(QuestGuide {
            level: "level".to_owned(),
            objectives: vec![objective(QUEST, None, None)],
            npcs: vec![GuideNpc {
                id: GIVER.to_owned(),
                name: "@01_Giver".to_owned(),
                place: GIVER_PLACE,
                actor: Some(GIVER_ACTOR),
            }],
            ..QuestGuide::default()
        })
    }

    fn active(state: TaskWireState) -> World {
        World::with_objectives(
            vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)],
            vec![TaskEntry {
                instance: INSTANCE,
                index: 1,
                task: lowercase_crc32(KILL),
                progress: 0,
                state,
            }],
        )
    }

    #[test]
    fn the_main_story_follows_its_achievements() {
        let guide = QuestGuide {
            objectives: vec![
                GuideObjective {
                    required_level: Some(60),
                    ..objective("late", None, None)
                },
                objective("third", Some("Second_done && !Archetype_Musketeer"), None),
                objective(
                    "second",
                    Some("(first_done || other_done)"),
                    Some("second_done"),
                ),
                objective("first", None, Some("first_done")),
                GuideObjective {
                    kind: "Side".to_owned(),
                    ..objective("side", None, None)
                },
            ],
            ..QuestGuide::default()
        };
        assert_eq!(
            Quester::list_of_kind(&guide, MAIN_STORY_KIND),
            vec!["first", "second", "third", "late"]
        );
    }

    #[test]
    fn a_bot_of_a_story_plays_the_objective_the_server_gave_it_first() {
        let mut quester =
            Quester::new(guide(), vec!["other".to_owned(), QUEST.to_owned()], 3).in_story_order();
        let world = World::with_objectives(
            vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)],
            Vec::new(),
        );
        assert_eq!(
            quester.step(&world, [0.0, 0.0], 0),
            QuestNext::Fight { at: KILL_PLACE },
            "no task has progress yet, so the server lists none: the bot plays the first one"
        );
        assert!(quester.lines().is_empty(), "no objective ended");
        assert_eq!(
            quester.in_hand(),
            Some(format!(
                "{QUEST}: in hand (Tasks; 0 task states; last Fight {{ at: {KILL_PLACE:?} }})"
            ))
        );
    }

    #[test]
    fn a_race_goes_to_the_node_the_server_names_next() {
        const COURSE: &str = "EF_Tour_0";
        const START: [f32; 2] = [100.0, 0.0];
        const CHECKPOINT: [f32; 2] = [200.0, 0.0];
        let mut guide = Arc::unwrap_or_clone(guide());
        guide.objectives[0].tasks[0].kind = TaskKind::Course {
            course: COURSE.to_owned(),
            section: None,
            nodes: vec![START, CHECKPOINT],
            mounted: true,
        };
        let mut quester = Quester::new(Arc::new(guide), vec![QUEST.to_owned()], 3);
        let mut world = World::with_objectives(
            vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)],
            Vec::new(),
        );
        assert_eq!(
            quester.step(&world, [0.0, 0.0], 0),
            QuestNext::Walk {
                to: START.into(),
                arrive_m: COURSE_START_M
            }
        );
        world.run_course(lowercase_crc32(COURSE), 1);
        assert_eq!(
            quester.step(&world, START, 1),
            QuestNext::Race {
                to: CHECKPOINT,
                mounted: true
            }
        );
    }

    #[test]
    fn a_kill_task_tries_its_next_place_when_no_enemy_dies() {
        const EMPTY_PLACE: [f32; 2] = [0.0, 100.0];
        let mut guide = Arc::unwrap_or_clone(guide());
        guide.objectives[0].tasks[0].places = vec![KILL_PLACE, EMPTY_PLACE];
        let mut quester = Quester::new(Arc::new(guide), vec![QUEST.to_owned()], 3);
        let world = World::with_objectives(
            vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)],
            Vec::new(),
        );
        assert_eq!(
            quester.step(&world, EMPTY_PLACE, 0),
            QuestNext::Fight { at: EMPTY_PLACE },
            "the nearest place first"
        );
        assert_eq!(
            quester.step(&world, EMPTY_PLACE, KILL_WAIT_MS - 1),
            QuestNext::Fight { at: EMPTY_PLACE }
        );
        quester.step(&world, EMPTY_PLACE, KILL_WAIT_MS);
        assert_eq!(
            quester.step(&world, EMPTY_PLACE, KILL_WAIT_MS + 1),
            QuestNext::Fight { at: KILL_PLACE },
            "no kill there for the wait: the next place"
        );
        quester.step(&world, KILL_PLACE, KILL_WAIT_MS + 2);
        quester.step(&world, KILL_PLACE, 2 * KILL_WAIT_MS + 2);
        assert_eq!(
            quester.step(&world, KILL_PLACE, 2 * KILL_WAIT_MS + 3),
            QuestNext::Fight { at: KILL_PLACE },
            "after the last place it starts over, nearest first"
        );
    }

    #[test]
    fn a_bot_takes_plays_and_hands_in_a_kill_quest() {
        let mut quester = Quester::new(guide(), vec![QUEST.to_owned()], 3);
        let far = [0.0, 0.0];
        let at_giver = [GIVER_PLACE[0], GIVER_PLACE[1]];
        assert_eq!(
            quester.step(&World::default(), far, 0),
            QuestNext::Walk {
                to: GIVER_PLACE.into(),
                arrive_m: TALK_REACH_M
            }
        );
        let QuestNext::Play {
            recipe, choices, ..
        } = quester.step(&World::default(), at_giver, 1)
        else {
            panic!("the bot talks with the giver");
        };
        assert_eq!(recipe, TALK_RECIPE);
        assert_eq!(
            choices.fill(ACCEPT_OBJECTIVE_TYPE_INDEX),
            Some(&Fill::Objective(lowercase_crc32(QUEST)))
        );
        assert!(!choices.sends(COMPLETE_OBJECTIVE_TYPE_INDEX));
        assert!(!choices.sends(UPDATE_TRACKED_OBJECTIVES_TYPE_INDEX));
        let named = choices
            .interaction
            .as_ref()
            .and_then(Bit8::interaction)
            .expect("the talk names the NPC");
        let mut giver = [0; RAW_ID_LEN];
        giver[..size_of::<u64>()].copy_from_slice(&GIVER_ACTOR.to_le_bytes());
        assert_eq!(named.target, giver, "no card in view: the data's id");
        assert_eq!(named.kind, TALK_KIND);
        assert_eq!(
            quester.step(&World::default(), at_giver, 2),
            QuestNext::Stand
        );
        assert_eq!(
            quester.step(&active(TaskWireState::Active), at_giver, 3),
            QuestNext::Fight { at: KILL_PLACE }
        );
        assert_eq!(
            quester.step(&active(TaskWireState::Complete), KILL_PLACE, 4),
            QuestNext::Stand,
            "the kills counted: the bot turns to the turn-in NPC"
        );
        let world = active(TaskWireState::Complete);
        let QuestNext::Play { choices, .. } = quester.step(&world, at_giver, 5) else {
            panic!("the bot hands the quest in");
        };
        assert_eq!(
            choices.fill(COMPLETE_OBJECTIVE_TYPE_INDEX),
            Some(&Fill::Objective(lowercase_crc32(QUEST)))
        );
        assert!(!choices.sends(ACCEPT_OBJECTIVE_TYPE_INDEX));
        assert_eq!(
            quester.step(&World::default(), at_giver, 6),
            QuestNext::Done
        );
        assert_eq!(quester.lines(), [format!("{QUEST}: done")]);
        assert!(quester.done());
    }

    #[test]
    fn an_objective_the_bot_cannot_play_says_why_and_the_next_one_starts() {
        let mut no_actor = (*guide()).clone();
        no_actor.npcs[0].actor = None;
        let mut quester = Quester::new(
            Arc::new(no_actor),
            vec!["missing".to_owned(), QUEST.to_owned()],
            3,
        );
        let at_giver = [GIVER_PLACE[0], GIVER_PLACE[1]];
        assert_eq!(
            quester.step(&World::default(), at_giver, 0),
            QuestNext::Done
        );
        assert_eq!(
            quester.lines(),
            [
                "missing: not in the quest guide".to_owned(),
                format!(
                    "{QUEST}: the NPC {GIVER} is not in view and has no actor id in the quest guide"
                ),
            ]
        );
    }

    #[test]
    fn a_bot_plays_its_kill_before_a_server_task_and_waits_on_a_server_task_alone() {
        const UNLOCK: &str = "01_Intro_Unlock";
        let mut with_unlock = objective(QUEST, None, None);
        with_unlock.tasks.insert(
            0,
            GuideTask {
                id: UNLOCK.to_owned(),
                kind: TaskKind::Other {
                    name: "TaskUnlockAchievement".to_owned(),
                },
                count: 1,
                ..GuideTask::default()
            },
        );
        let guide = Arc::new(QuestGuide {
            objectives: vec![with_unlock],
            ..(*guide()).clone()
        });
        let entry = |index, task: &str| TaskEntry {
            instance: INSTANCE,
            index,
            task: lowercase_crc32(task),
            progress: 0,
            state: TaskWireState::Active,
        };
        let record = || vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)];
        let mut quester = Quester::new(Arc::clone(&guide), vec![QUEST.to_owned()], 3);
        let both = World::with_objectives(record(), vec![entry(0, UNLOCK), entry(1, KILL)]);
        assert_eq!(
            quester.step(&both, KILL_PLACE, 0),
            QuestNext::Fight { at: KILL_PLACE }
        );
        let unlock_alone = World::with_objectives(record(), vec![entry(0, UNLOCK)]);
        assert_eq!(quester.step(&unlock_alone, KILL_PLACE, 1), QuestNext::Stand);
        assert!(
            quester.lines().is_empty(),
            "the bot waits on the server's task"
        );
    }

    /// The first step at [`STOOD`] of a bot whose objective, or the mission `mission`, has the one
    /// task `task`, with what it said.
    fn step_of(task: GuideTask, mission: bool) -> (QuestNext, Quester) {
        let mut only = objective(QUEST, None, None);
        only.tasks = vec![GuideTask {
            id: KILL.to_owned(),
            ..task
        }];
        let guide = QuestGuide {
            objectives: vec![only],
            modes: vec![GuideMode {
                id: TRIAL.to_owned(),
                capacity: 1,
                door: Some(GuideObject {
                    place: DOOR,
                    ..GuideObject::default()
                }),
                ..GuideMode::default()
            }],
            ..(*guide()).clone()
        };
        let mut record = ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE);
        if mission {
            record.mission = 1;
        }
        let entry = TaskEntry {
            instance: INSTANCE,
            index: 1,
            task: lowercase_crc32(KILL),
            progress: 0,
            state: TaskWireState::Active,
        };
        let world = World::with_objectives(vec![record], vec![entry]);
        let mut quester = Quester::new(Arc::new(guide), vec![QUEST.to_owned()], 3);
        (quester.step(&world, STOOD, 0), quester)
    }

    const TRIAL: &str = "QuestAdiana";
    const DOOR: [f32; 3] = [40.0, 0.0, 0.0];
    const STOOD: [f32; 2] = [7.0, 8.0];

    /// `QuestApophis` runs in a private instance of the open world itself: inside it the bot
    /// fights at its script's mob places and does not go to its door again.
    #[test]
    fn a_trial_in_the_open_world_s_own_instance_is_fought_at_its_mob_places() {
        const TRIAL_MOBS: [f32; 2] = [4724.0, 9052.0];
        let mut only = objective(QUEST, None, None);
        only.tasks = vec![GuideTask {
            id: KILL.to_owned(),
            kind: TaskKind::Play,
            mode: Some(TRIAL.to_owned()),
            count: 1,
            ..GuideTask::default()
        }];
        let guide = QuestGuide {
            level: OPEN_WORLD_LEVEL.folder.to_owned(),
            objectives: vec![only],
            modes: vec![GuideMode {
                id: TRIAL.to_owned(),
                capacity: 1,
                door: Some(GuideObject {
                    place: DOOR,
                    ..GuideObject::default()
                }),
                enemies: vec![TRIAL_MOBS],
                ..GuideMode::default()
            }],
            ..(*guide()).clone()
        };
        let entry = TaskEntry {
            instance: INSTANCE,
            index: 1,
            task: lowercase_crc32(KILL),
            progress: 0,
            state: TaskWireState::Active,
        };
        let record = || vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)];
        let stood = [STOOD[0], STOOD[1], 0.0];
        let world = |phase| {
            World::with_objectives(record(), vec![entry])
                .in_instance(OPEN_WORLD_LEVEL.folder, phase, stood)
                .in_mode(TRIAL)
        };
        let guide = Arc::new(guide);
        let mut inside = Quester::new(Arc::clone(&guide), vec![QUEST.to_owned()], 3);
        assert_eq!(
            inside.step(&world(INSTANCE), STOOD, 0),
            QuestNext::Fight { at: TRIAL_MOBS }
        );
        let mut outside = Quester::new(guide, vec![QUEST.to_owned()], 3);
        let door = [DOOR[0], DOOR[1]];
        assert!(
            matches!(outside.step(&world(0), STOOD, 0), QuestNext::Walk { to, .. } if to.place == door),
            "outside the instance it goes to the door"
        );
    }

    /// `Quest_18025_Task_6` waits for `17_MSQ_DraculaFinal_GlobalSuccess` of `QuestDracula`; the
    /// guide of its level `nw_trial_dw_dracula` gives it the open-world pin (3306.6, 5598.9),
    /// and its mob stands at (1167, 900).
    #[test]
    fn a_game_mode_s_event_is_fought_at_its_mobs_and_not_at_its_open_world_pin() {
        const LEVEL: &str = "nw_trial_dw_dracula";
        const TRIAL_MOBS: [f32; 2] = [1167.0, 900.0];
        const PIN: [f32; 2] = [3306.6, 5598.9];
        let mut only = objective(QUEST, None, None);
        only.tasks = vec![GuideTask {
            id: KILL.to_owned(),
            kind: TaskKind::Event {
                event: "17_MSQ_DraculaFinal_GlobalSuccess".to_owned(),
            },
            mode: Some("QuestDracula".to_owned()),
            count: 1,
            places: vec![PIN],
            ..GuideTask::default()
        }];
        let guide = QuestGuide {
            level: LEVEL.to_owned(),
            objectives: vec![only],
            enemies: vec![TRIAL_MOBS],
            ..(*guide()).clone()
        };
        let entry = TaskEntry {
            instance: INSTANCE,
            index: 1,
            task: lowercase_crc32(KILL),
            progress: 0,
            state: TaskWireState::Active,
        };
        let record = vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)];
        let world = World::with_objectives(record, vec![entry]).in_instance(
            LEVEL,
            INSTANCE,
            [STOOD[0], STOOD[1], 0.0],
        );
        let mut quester = Quester::new(Arc::new(guide), vec![QUEST.to_owned()], 3);
        assert_eq!(
            quester.step(&world, STOOD, 0),
            QuestNext::Fight { at: TRIAL_MOBS }
        );
    }

    /// `99B_MSQ_10_d_03_01_01_SoulTrialCompleteCheck` waits for `02_UndercroftComplete`, which a
    /// later task of `99B_MSQ_10_cleansefort` unlocks and its twin `_alt` unlocks too: the bot
    /// stands by the check and does not take the twin.
    #[test]
    fn an_achievement_the_objective_in_hand_unlocks_is_played_for_in_no_other_one() {
        const UNLOCKED: &str = "02_UndercroftComplete";
        const TWIN: &str = "01_Intro_alt";
        let unlock = GuideTask {
            id: "01_Intro_Unlock".to_owned(),
            kind: TaskKind::Unlock {
                achievement: UNLOCKED.to_owned(),
            },
            count: 1,
            ..GuideTask::default()
        };
        let mut parent = objective(QUEST, None, None);
        parent.tasks[0].kind = TaskKind::Achievement {
            expression: UNLOCKED.to_owned(),
        };
        // the check has no mark in the data
        parent.tasks[0].places.clear();
        parent.tasks.push(unlock.clone());
        let mut twin = objective(TWIN, None, None);
        twin.tasks.push(unlock);
        let guide = Arc::new(QuestGuide {
            objectives: vec![parent, twin],
            ..(*guide()).clone()
        });
        let mut quester = Quester::new(guide, vec![QUEST.to_owned()], 3);
        let world = active(TaskWireState::Active);
        assert_eq!(quester.step(&world, FAR, 0), QuestNext::Stand);
        assert_eq!(quester.step(&world, FAR, 1), QuestNext::Stand);
        assert!(
            quester
                .in_hand()
                .is_some_and(|line| line.starts_with(QUEST)),
            "{:?}",
            quester.in_hand()
        );
    }

    #[test]
    fn a_step_in_a_trial_goes_to_its_door_and_one_outside_does_not() {
        let to_the_door = |kind: TaskKind, places: &[[f32; 2]]| {
            let task = GuideTask {
                kind,
                mode: Some(TRIAL.to_owned()),
                count: 1,
                places: places.to_vec(),
                ..GuideTask::default()
            };
            let door = [DOOR[0], DOOR[1]];
            matches!(step_of(task, false).0, QuestNext::Walk { to, .. } if to.place == door)
        };
        let talk = |npc: &str| TaskKind::Talk {
            npc: npc.to_owned(),
            topic: None,
        };
        assert!(to_the_door(TaskKind::Go, &[]));
        assert!(!to_the_door(TaskKind::Go, &[KILL_PLACE]));
        assert!(!to_the_door(TaskKind::Leave, &[STOOD]));
        assert!(to_the_door(talk("09a_Morgaine_EP"), &[]));
        assert!(!to_the_door(talk(GIVER), &[]), "it stands in this level");
        let ends = TaskKind::Event {
            event: "Wave_Complete".to_owned(),
        };
        assert!(to_the_door(ends, &[]));
    }

    #[test]
    fn a_fight_with_no_place_is_fought_where_it_began_and_a_breach_at_the_map() {
        let event = |event: &str| GuideTask {
            kind: TaskKind::Event {
                event: event.to_owned(),
            },
            count: 1,
            ..GuideTask::default()
        };
        let (next, _) = step_of(event("Wave_Complete"), false);
        assert_eq!(next, QuestNext::Fight { at: STOOD });
        let (next, quester) = step_of(event("Darkness_Any_GlobalSuccess"), true);
        assert_eq!(next, QuestNext::Done);
        assert!(
            quester.lines()[0].contains("no event on the map"),
            "{:?}",
            quester.lines()
        );
        let (next, quester) = step_of(event(PLAYER_KILL_EVENT), false);
        assert_eq!(next, QuestNext::Done);
        assert!(
            quester.lines()[0].contains("the fleet has no other bot"),
            "{:?}",
            quester.lines()
        );
    }

    /// A quester of bot 0 of a fleet of two, whose one quest has the one task `task` with
    /// `progress`, and the world of its character.
    fn fleet_quester(task: GuideTask, progress: u32) -> (Quester, World) {
        let mut only = objective(QUEST, None, None);
        only.tasks = vec![task];
        let guide = QuestGuide {
            objectives: vec![only],
            ..(*guide()).clone()
        };
        let entry = TaskEntry {
            instance: INSTANCE,
            index: 1,
            task: lowercase_crc32(KILL),
            progress,
            state: TaskWireState::Active,
        };
        let mut world = World::with_objectives(
            vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)],
            vec![entry],
        );
        world.play_as("a".to_owned());
        let quester = Quester::new(Arc::new(guide), vec![QUEST.to_owned()], 3).in_fleet(
            Arc::new(Meetings::new(2)),
            0,
            None,
        );
        (quester, world)
    }

    #[test]
    fn a_kill_of_players_goes_to_its_free_for_all_area_to_meet_a_foe_of_the_fleet() {
        const AREA: [f32; 2] = [5401.976, 739.7903];
        let task = GuideTask {
            id: KILL.to_owned(),
            kind: TaskKind::Event {
                event: PLAYER_KILL_EVENT.to_owned(),
            },
            count: 3,
            places: vec![AREA],
            ..GuideTask::default()
        };
        let (mut quester, world) = fleet_quester(task, 0);
        let next = quester.step(&world, STOOD, 0);
        assert!(
            matches!(&next, QuestNext::Walk { to, .. } if to.place == AREA),
            "{next:?}"
        );
    }

    #[test]
    fn kills_of_players_in_a_matched_mode_queue_for_its_match() {
        let task = GuideTask {
            id: KILL.to_owned(),
            kind: TaskKind::Kill {
                enemy: PLAYER_ENEMY.to_owned(),
                bound: false,
            },
            count: 10,
            mode: Some(MatchKind::OutpostRush.mode().to_owned()),
            ..GuideTask::default()
        };
        let (mut quester, world) = fleet_quester(task.clone(), 0);
        let next = quester.step(&world, STOOD, 0);
        assert!(
            matches!(&next, QuestNext::Play { recipe, .. } if *recipe == "opr_queue"),
            "{next:?}"
        );
        assert!(
            quester
                .lines()
                .iter()
                .any(|line| line.contains("queues for OutpostRush"))
        );
        let unmatched = GuideTask {
            mode: Some("DungeonAmrine".to_owned()),
            ..task
        };
        let (mut quester, world) = fleet_quester(unmatched, 0);
        assert_eq!(quester.step(&world, STOOD, 0), QuestNext::Done);
        assert!(
            quester.lines()[0].contains("which no queue of the bot serves"),
            "{:?}",
            quester.lines()
        );
    }

    #[test]
    fn a_task_with_no_progress_stops_its_objective() {
        let mut quester = Quester::new(guide(), vec![QUEST.to_owned()], 3);
        let world = active(TaskWireState::Active);
        assert_eq!(
            quester.step(&world, KILL_PLACE, 0),
            QuestNext::Fight { at: KILL_PLACE }
        );
        assert_eq!(
            quester.step(&world, KILL_PLACE, TASK_STALL_MS),
            QuestNext::Done
        );
        assert_eq!(
            quester.lines(),
            [format!("{QUEST}: task {KILL} made no progress")]
        );
    }

    #[test]
    fn a_go_to_task_that_does_not_count_gives_way_to_the_other_branch() {
        const PEAK: &str = "01_Intro_GoToPeak";
        const PICK: u32 = 1;
        let mut fork = objective(QUEST, None, None);
        fork.tasks[0].choices = vec![(PICK, 1)];
        fork.tasks.insert(
            0,
            GuideTask {
                id: PEAK.to_owned(),
                kind: TaskKind::Go,
                count: 1,
                places: vec![KILL_PLACE, [KILL_PLACE[0] + WALK_ON_M, KILL_PLACE[1]]],
                choices: vec![(PICK, 0)],
                ..GuideTask::default()
            },
        );
        let guide = Arc::new(QuestGuide {
            objectives: vec![fork],
            ..(*guide()).clone()
        });
        let entry = |index, task: &str| TaskEntry {
            instance: INSTANCE,
            index,
            task: lowercase_crc32(task),
            progress: 0,
            state: TaskWireState::Active,
        };
        let world = World::with_objectives(
            vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)],
            vec![entry(1, PEAK), entry(2, KILL)],
        );
        let mut quester = Quester::new(guide, vec![QUEST.to_owned()], 3);
        let mut step = |now_ms| quester.step(&world, KILL_PLACE, now_ms);
        assert_eq!(step(0), QuestNext::Stand);
        step(GO_WAIT_MS);
        assert!(matches!(
            step(GO_WAIT_MS + GO_ON_MS - 1),
            QuestNext::Walk { .. }
        ));
        assert_eq!(
            step(GO_WAIT_MS + GO_ON_MS),
            QuestNext::Fight { at: KILL_PLACE }
        );
    }

    #[test]
    fn a_captain_that_lies_dead_ends_his_branch() {
        const PLACE: [f32; 2] = [484.5, 218.9];
        const BODY: [f32; 3] = [488.2, 215.7, 22.2];
        let kill = GuideTask {
            kind: TaskKind::Kill {
                enemy: "Damned_Commander_FTUE".to_owned(),
                bound: false,
            },
            places: vec![PLACE],
            choices: vec![(1, 0)],
            ..GuideTask::default()
        };
        let mut world = World::with_creature([1; RAW_ID_LEN], [2; RAW_ID_LEN], BODY);
        assert!(
            !ended_unkilled(&QuestGuide::default(), &world, &kill),
            "he fights"
        );
        world.kill_all();
        assert!(ended_unkilled(&QuestGuide::default(), &world, &kill));
        let sailor = GuideTask {
            choices: Vec::new(),
            ..kill
        };
        assert!(
            !ended_unkilled(&QuestGuide::default(), &world, &sailor),
            "his kill counts"
        );
    }

    #[test]
    fn a_place_is_left_from_the_one_of_its_marks_that_is_nearest() {
        const FAR: [f32; 2] = [1000.0, 0.0];
        let task = GuideTask {
            places: vec![FAR, [0.0, 0.0]],
            ..GuideTask::default()
        };
        assert_eq!(
            leave(&task, [10.0, 0.0]),
            QuestNext::Walk {
                to: [LEAVE_M + GO_REACH_M, 0.0].into(),
                arrive_m: GO_REACH_M,
            }
        );
        assert_eq!(leave(&task, [LEAVE_M, 0.0]), QuestNext::Stand);
    }

    #[test]
    fn one_finished_branch_of_a_choice_closes_the_others() {
        const PICK: u32 = 1;
        let task = |id: &str, branch: Option<usize>| GuideTask {
            id: id.to_owned(),
            choices: branch.map(|branch| (PICK, branch)).into_iter().collect(),
            ..GuideTask::default()
        };
        let tasks = [
            task("rapier", Some(0)),
            task("musket", Some(0)),
            task("bow", Some(1)),
            task("spear", Some(1)),
            task("door", None),
        ];
        let next = |listed: &[&str]| -> Vec<String> {
            let listed: Vec<u32> = listed.iter().map(|id| lowercase_crc32(id)).collect();
            next_tasks(&tasks, &listed)
                .into_iter()
                .map(|task| task.id.clone())
                .collect()
        };
        assert_eq!(next(&[]), ["rapier", "bow", "spear"]);
        assert_eq!(next(&["bow"]), ["rapier", "spear"]);
        assert_eq!(next(&["bow", "spear"]), ["door"]);
        assert!(next(&["bow", "spear", "door"]).is_empty());
    }

    #[test]
    fn a_bot_walks_on_to_the_next_mark_when_nothing_counts_at_the_first() {
        const DOOR: [f32; 2] = [717.6, 371.0];
        const FIGHT: [f32; 2] = [692.5, 381.3];
        let task = |id: &str, kind: TaskKind, places: &[[f32; 2]]| GuideTask {
            id: id.to_owned(),
            kind,
            places: places.to_vec(),
            ..GuideTask::default()
        };
        let far = [FIGHT[0] - WALK_ON_M - 1.0, FIGHT[1]];
        let kill = TaskKind::Kill {
            enemy: "Corrupted".to_owned(),
            bound: false,
        };
        let tasks = [
            task("door", TaskKind::Go, &[DOOR]),
            task("guard", kill, &[far]),
            task("fight", TaskKind::Go, &[FIGHT]),
            task("far", TaskKind::Go, &[far]),
        ];
        assert_eq!(walk_on(&tasks, &tasks[0]), Some(FIGHT));
        assert_eq!(walk_on(&tasks, &tasks[2]), None);
        assert_eq!(walk_on(&tasks, &tasks[3]), None);
    }

    /// The faction of the missions of the tests.
    const FACTION: u8 = 2;
    /// A mission the bot may take, and its objective template.
    const MISSION: &str = "FM_C_01_quest";
    const MISSION_TEMPLATE: &str = "FM_template";
    /// The hand-in task of a mission.
    const RETURN: &str = "M_ReturnToGiver";

    /// The board of [`FACTION`], at the giver's place.
    fn faction_board() -> GuideService {
        GuideService {
            kind: ServiceKind::FactionBoard,
            name: "@01_Giver".to_owned(),
            object: GuideObject {
                place: GIVER_PLACE,
                id: Some(GIVER_ACTOR),
                tags: Vec::new(),
            },
            faction: Some(FACTION),
        }
    }

    /// The hand-in of a mission at its board.
    fn return_task() -> GuideTask {
        GuideTask {
            id: RETURN.to_owned(),
            kind: TaskKind::Interact {
                tag: Some(HAND_IN_TAGS[0].to_owned()),
            },
            count: 1,
            ..GuideTask::default()
        }
    }

    /// The mission `id` from level `least` on, whose one task is `task`.
    fn mission(id: &str, least: Option<u32>, task: GuideTask) -> GuideMission {
        GuideMission {
            id: id.to_owned(),
            levels: (least, None),
            objective: GuideObjective {
                id: MISSION_TEMPLATE.to_owned(),
                tasks: vec![task],
                ..GuideObjective::default()
            },
            ..GuideMission::default()
        }
    }

    /// The board's offer of the mission `id`.
    fn offer(id: &str) -> MissionParams {
        MissionParams {
            mission: lowercase_crc32(id),
            available: true,
            ..MissionParams::default()
        }
    }

    /// The own record of the taken mission `id`, of the instance `instance`.
    fn taken(id: &str, instance: u64) -> ObjectiveRecord {
        ObjectiveRecord {
            mission: lowercase_crc32(id),
            ..ObjectiveRecord::available(lowercase_crc32(MISSION_TEMPLATE), instance)
        }
    }

    #[test]
    fn a_bot_takes_the_missions_of_its_faction_board_and_hands_one_in() {
        const LATER: &str = "FM_C_02_quest";
        let guide = Arc::new(QuestGuide {
            services: vec![faction_board()],
            missions: vec![
                mission(MISSION, None, return_task()),
                mission(LATER, Some(60), return_task()),
            ],
            ..QuestGuide::default()
        });
        let here = [GIVER_PLACE[0], GIVER_PLACE[1]];
        let world = World::at_board(FACTION, vec![offer(LATER), offer(MISSION)], Vec::new());
        let mut quester = Quester::new(Arc::clone(&guide), Vec::new(), 1).on_its_own();
        let mut played = Vec::new();
        let mut choices = Vec::new();
        for step in 0..8_u64 {
            if let QuestNext::Play {
                recipe, choices: c, ..
            } = quester.step(&world, here, step * 3_000)
            {
                played.push(recipe);
                choices.push(c);
            }
        }
        assert_eq!(
            played,
            [
                TALK_RECIPE,
                FACTION_BOARD_RECIPE,
                MISSION_TAKE_RECIPE,
                BOARD_CLOSE_RECIPE
            ]
        );
        assert_eq!(
            choices[2].fill(SELECT_OBJECTIVE_TYPE_INDEX),
            Some(&Fill::Mission(1)),
            "the first offer needs a higher level"
        );
        let world = World::at_board(FACTION, Vec::new(), vec![taken(MISSION, INSTANCE)]);
        let handed_in =
            (8..16_u64).find_map(|step| match quester.step(&world, here, step * 3_000) {
                QuestNext::Play {
                    recipe: MISSION_HAND_IN_RECIPE,
                    choices,
                    ..
                } => choices.fill(HAND_IN_MISSION_TYPE_INDEX).cloned(),
                _ => None,
            });
        assert_eq!(handed_in, Some(Fill::MissionInstance(INSTANCE)));
    }

    #[test]
    fn a_list_of_the_open_world_waits_while_the_bot_is_in_an_instance() {
        const LEVEL: &str = "nw_dungeon_windsward_00";
        let open_world = QuestGuide {
            level: OPEN_WORLD_LEVEL.folder.to_owned(),
            ..QuestGuide::clone(&guide())
        };
        let instance = QuestGuide {
            level: LEVEL.to_owned(),
            enemies: vec![KILL_PLACE],
            ..QuestGuide::default()
        };
        let guides = LevelGuides::from([
            (open_world.level.clone(), Arc::new(open_world.clone())),
            (LEVEL.to_owned(), Arc::new(instance)),
        ]);
        let mut quester = Quester::new(Arc::new(open_world), vec![QUEST.to_owned()], 1)
            .in_levels(Arc::new(guides));
        let inside = World::default().in_instance(LEVEL, INSTANCE, GIVER_PLACE);
        let here = flat(GIVER_PLACE);
        assert_eq!(
            quester.step(&inside, here, 0),
            QuestNext::Fight { at: KILL_PLACE }
        );
        assert!(!quester.done() && quester.lines().is_empty());

        let outside = World::default().in_instance(OPEN_WORLD_LEVEL.folder, INSTANCE, GIVER_PLACE);
        quester.step(&outside, here, 1);
        assert!(quester.lines().is_empty(), "the quest is played now");
        assert_eq!(quester.stage, Stage::Accepting);
    }

    #[test]
    fn the_tutorial_keeps_the_open_world_list_while_nothing_there_offers_it() {
        let open_world = QuestGuide {
            level: OPEN_WORLD_LEVEL.folder.to_owned(),
            ..QuestGuide::clone(&guide())
        };
        let tutorial = QuestGuide {
            level: TUTORIAL_LEVEL.folder.to_owned(),
            objectives: open_world.objectives.clone(),
            enemies: vec![KILL_PLACE],
            ..QuestGuide::default()
        };
        let guides = LevelGuides::from([
            (open_world.level.clone(), Arc::new(open_world.clone())),
            (tutorial.level.clone(), Arc::new(tutorial)),
        ]);
        let mut quester = Quester::new(Arc::new(open_world), vec![QUEST.to_owned()], 1)
            .in_levels(Arc::new(guides));
        let here = flat(GIVER_PLACE);
        let inside = World::default().in_instance(TUTORIAL_LEVEL.folder, INSTANCE, GIVER_PLACE);
        assert_eq!(
            quester.step(&inside, here, 0),
            QuestNext::Fight { at: KILL_PLACE },
            "the tutorial's guide names no giver of it: the bot fights where it is"
        );
        assert!(
            quester.lines().is_empty() && !quester.done(),
            "the list stays"
        );

        let given =
            active(TaskWireState::Active).in_instance(TUTORIAL_LEVEL.folder, INSTANCE, GIVER_PLACE);
        quester.step(&given, here, 1);
        assert_eq!(
            quester.stage,
            Stage::Tasks,
            "the server gave it in the tutorial"
        );
    }

    #[test]
    fn an_objective_whose_achievement_is_set_ends_with_no_talk() {
        const DONE_ACHIEVEMENT: &str = "Intro_Done";
        const DONE_BIT: u32 = 5;
        let mut guide = QuestGuide::clone(&guide());
        guide.objectives[0].achievement = Some(DONE_ACHIEVEMENT.to_owned());
        guide
            .achievements
            .insert(DONE_ACHIEVEMENT.to_lowercase(), DONE_BIT);
        let mut quester = Quester::new(Arc::new(guide), vec![QUEST.to_owned()], 3);
        let world = World::with_progress(1, &[DONE_BIT]);
        assert_eq!(quester.step(&world, [0.0, 0.0], 0), QuestNext::Done);
        assert_eq!(
            quester.lines(),
            [format!(
                "{QUEST}: its achievement {DONE_ACHIEVEMENT} is set already"
            )]
        );
    }

    const BEACH: [f32; 2] = [7287.9, 3127.6];
    const PAYNE: &str = "12_SerPayneBennett";
    const PAYNE_PLACE: [f32; 3] = [7420.605, 3623.176, 0.0];
    const DUPONT: &str = "06_MarcelDupont01";
    const DUPONT_PLACE: [f32; 3] = [9326.735, 2598.652, 0.0];
    const YONAS: &str = "99A_Yonas";
    const YONAS_PLACE: [f32; 3] = [7400.0, 3200.0, 0.0];
    const URDA: &str = "12_Urda";
    const URDA_PLACE: [f32; 3] = [7600.0, 3300.0, 0.0];
    const VECTOR: &str = "Quest_18000";
    const INN: &str = "12A_MSQ_02_InnTutorial";
    const KNIFE: &str = "12_skinningknife";
    const OFF_BEACH: &str = "S_getoffbeach_mb";
    const OFF_BEACH_BIT: u32 = 9;
    const MAX_LEVEL: u32 = 70;

    /// The main story around the Monarch's Bluffs beach, with the places of the live run: the
    /// starts of the Windsward (no level in the data), Monarch's Bluffs (7), Soulwarden (17) and
    /// Reekwater (70) chains, and the beach's next step.
    fn beach_story() -> QuestGuide {
        let npc = |id: &str, place| GuideNpc {
            id: id.to_owned(),
            name: format!("@{id}"),
            place,
            actor: None,
        };
        let start = |id: &str, giver: &str, difficulty| GuideObjective {
            givers: vec![giver.to_owned()],
            difficulty,
            ..objective(id, None, None)
        };
        QuestGuide {
            objectives: vec![
                GuideObjective {
                    required_level: Some(65),
                    difficulty: Some(70),
                    givers: Vec::new(),
                    ..objective(VECTOR, Some("!05A_PQ_Vector"), Some("05A_PQ_Vector"))
                },
                start("06A_MSQ_01_Quartermaster", DUPONT, None),
                start(INN, PAYNE, Some(7)),
                start("99A_MSQ_01_LearnSoulwardens", YONAS, Some(17)),
                GuideObjective {
                    givers: vec![URDA.to_owned()],
                    difficulty: Some(1),
                    ..objective(KNIFE, Some(OFF_BEACH), Some("S_skinningknife_mb"))
                },
            ],
            npcs: vec![
                npc(DUPONT, DUPONT_PLACE),
                npc(PAYNE, PAYNE_PLACE),
                npc(YONAS, YONAS_PLACE),
                npc(URDA, URDA_PLACE),
            ],
            achievements: [(OFF_BEACH.to_lowercase(), OFF_BEACH_BIT)]
                .into_iter()
                .collect(),
            ..QuestGuide::default()
        }
    }

    fn walk_to(giver: [f32; 3]) -> QuestNext {
        QuestNext::Walk {
            to: giver.into(),
            arrive_m: TALK_REACH_M,
        }
    }

    /// Live 2026-12-31: a level 70 bot of the main story on the Monarch's Bluffs beach went on
    /// with `Quest_18000`, which the server gave it 3.7 km east (18:51 UTC), and then with the
    /// nearer `99A_MSQ_01_LearnSoulwardens` (19:33 UTC).
    #[test]
    fn the_main_story_goes_on_with_the_chain_the_bot_stands_in() {
        let guide = Arc::new(beach_story());
        let list = Quester::list_of_kind(&guide, MAIN_STORY_KIND);
        assert_eq!(
            list.first().map(String::as_str),
            Some("06A_MSQ_01_Quartermaster")
        );
        let story = |list: Vec<String>| Quester::new(Arc::clone(&guide), list, 3).in_story_order();
        let given = World::with_objectives(
            vec![ObjectiveRecord::available(
                lowercase_crc32(VECTOR),
                INSTANCE,
            )],
            Vec::new(),
        );
        assert_eq!(
            story(list.clone()).step(&given, BEACH, 0),
            walk_to(PAYNE_PLACE),
            "the start of the chain made for the lowest level, and not the far one the \
             server gave"
        );
        let off_beach = World::with_progress(MAX_LEVEL, &[OFF_BEACH_BIT]);
        assert_eq!(
            story(list).step(&off_beach, BEACH, 0),
            walk_to(URDA_PLACE),
            "the next step of the beach's chain comes first"
        );
    }

    /// Live 2026-12-31 20:00 UTC: the bot entered `QuestHeartforge` through its door for
    /// `99A_MSQ_15_Ritual` and never lit the fires, so its fight stayed in `Wave_02 - Objective:
    /// Light_Fires`. A trial a quest entered is no dungeon run: the fire comes before the fight
    /// there too.
    #[test]
    fn a_trial_a_quest_entered_lights_its_fire_before_the_fight() {
        const TRIAL: &str = "QuestHeartforge";
        const FIRE: &str = "Heartforge_Encounter_Battery";
        const ASSET: [u8; RAW_ID_LEN] = [7; RAW_ID_LEN];
        const GUARDIAN: [f32; 2] = [9551.279, 3143.061];
        const PILLAR: [f32; 2] = [9545.0, 3150.0];
        let guide = QuestGuide {
            gatherables: vec![GuideGatherable {
                id: FIRE.to_owned(),
                ..GuideGatherable::default()
            }],
            event_objects: [(crate::scan::hex(&ASSET), FIRE.to_owned())].into(),
            ..QuestGuide::default()
        };
        let mut quester = Quester::new(Arc::new(guide), vec![QUEST.to_owned()], 3);
        let pillar = [(ASSET, Some(nw_messages::HEALTHY_GATHERABLE), PILLAR)];
        let world = World::in_made_run(
            crate::run_map::RunMap::default(),
            crate::matches::MatchView::default(),
            &pillar,
        )
        .in_mode(TRIAL);
        assert!(
            matches!(
                quester.gather_fight_object(&world, GUARDIAN, 0, GUARDIAN),
                Some(QuestNext::Walk { to, arrive_m }) if to.place == PILLAR && arrive_m == USE_REACH_M
            ),
            "the fire first"
        );
    }

    /// Live 2026-12-31 (director log): the Heartforge guardian `...978` stood in its arena, and
    /// the bot stood at the exit 49 m off on its way out of the trial (20:02:23 to 20:06:23
    /// UTC). The data and the mob are of that run.
    #[test]
    fn a_trial_s_mob_in_view_is_fought_before_the_bot_walks_on() {
        const TRIAL: &str = "QuestHeartforge";
        const PHASE: u64 = 7;
        const GUARDIAN: [f32; 3] = [9551.279, 3143.061, 134.241];
        const EXIT: [f32; 3] = [9534.0, 3189.0, 135.043];
        const BELOW_M: f32 = 9.3;
        const OUT_OF_ARENA_M: f32 = 45.0;
        // the phase of the open world: no instance
        const OPEN_WORLD_PHASE: u64 = 0;
        let guide = QuestGuide {
            level: OPEN_WORLD_LEVEL.folder.to_owned(),
            modes: vec![GuideMode {
                id: TRIAL.to_owned(),
                enemies: vec![flat(GUARDIAN)],
                ..GuideMode::default()
            }],
            ..QuestGuide::default()
        };
        let exit = flat(EXIT);
        let with_mob = |place: [f32; 3], phase| {
            World::with_creature([1; RAW_ID_LEN], [2; RAW_ID_LEN], place)
                .in_instance(OPEN_WORLD_LEVEL.folder, phase, EXIT)
                .in_mode(TRIAL)
        };
        assert_eq!(
            instance_foe(&guide, &with_mob(GUARDIAN, PHASE), exit),
            Some(flat(GUARDIAN))
        );
        let mut dead = with_mob(GUARDIAN, PHASE);
        dead.kill_all();
        assert_eq!(instance_foe(&guide, &dead, exit), None, "the fight is over");
        let [x, y, z] = GUARDIAN;
        let below = with_mob([x, y, z - BELOW_M], PHASE);
        assert_eq!(
            instance_foe(&guide, &below, exit),
            None,
            "no fight on another floor"
        );
        let away = with_mob([x + OUT_OF_ARENA_M, y, z], PHASE);
        assert_eq!(
            instance_foe(&guide, &away, exit),
            None,
            "a mob of the open world"
        );
        let outside = with_mob(GUARDIAN, OPEN_WORLD_PHASE);
        assert_eq!(instance_foe(&guide, &outside, exit), None, "no instance");
    }

    /// Live 2026-12-31 19:35 UTC: a bot with a list of quests from `12A_MSQ_02_InnTutorial` on
    /// played the Windsward beach steps of its list there, the nearest.
    #[test]
    fn a_list_of_quests_is_played_in_its_order() {
        let guide = Arc::new(beach_story());
        let list = vec![INN.to_owned(), KNIFE.to_owned(), VECTOR.to_owned()];
        let world = World::with_objectives(
            vec![ObjectiveRecord::available(
                lowercase_crc32(VECTOR),
                INSTANCE,
            )],
            Vec::new(),
        );
        let mut quester = Quester::new(guide, list, 3);
        assert_eq!(
            quester.step(&world, flat(URDA_PLACE), 0),
            walk_to(PAYNE_PLACE)
        );
    }

    #[test]
    fn an_objective_waits_for_its_needs_and_then_ends_without_them() {
        const NEED: &str = "First_Done";
        const NEED_BIT: u32 = 4;
        let mut guide = QuestGuide::clone(&guide());
        guide.objectives[0].required_achievement = Some(NEED.to_owned());
        guide.achievements.insert(NEED.to_lowercase(), NEED_BIT);
        let guide = Arc::new(guide);
        let far = [0.0, 0.0];

        let mut met = Quester::new(Arc::clone(&guide), vec![QUEST.to_owned()], 3);
        assert_eq!(
            met.step(&World::with_progress(1, &[NEED_BIT]), far, 0),
            QuestNext::Walk {
                to: GIVER_PLACE.into(),
                arrive_m: TALK_REACH_M
            },
            "its needs are met: the bot walks to the giver"
        );

        let mut unmet = Quester::new(guide, vec![QUEST.to_owned()], 3);
        let world = World::default();
        assert_eq!(unmet.step(&world, far, 0), QuestNext::Stand);
        assert_eq!(unmet.step(&world, far, GIVE_WAIT_MS - 1), QuestNext::Stand);
        assert_eq!(unmet.step(&world, far, GIVE_WAIT_MS), QuestNext::Done);
        assert_eq!(
            unmet.lines(),
            [format!("{QUEST}: its needs ({NEED}) are not met")]
        );
    }

    #[test]
    fn an_objective_no_npc_offers_waits_for_the_server_to_give_it() {
        let mut guide = QuestGuide::clone(&guide());
        guide.objectives[0].givers.clear();
        let guide = Arc::new(guide);
        let far = [0.0, 0.0];

        let mut given = Quester::new(Arc::clone(&guide), vec![QUEST.to_owned()], 3);
        assert_eq!(given.step(&World::default(), far, 0), QuestNext::Stand);
        assert_eq!(
            given.step(&active(TaskWireState::Active), far, 1),
            QuestNext::Fight { at: KILL_PLACE },
            "the server gave it: the bot plays it"
        );

        let mut not_given = Quester::new(guide, vec![QUEST.to_owned()], 3);
        assert_eq!(not_given.step(&World::default(), far, 0), QuestNext::Stand);
        assert_eq!(
            not_given.step(&World::default(), far, GIVE_WAIT_MS),
            QuestNext::Done
        );
        assert_eq!(
            not_given.lines(),
            [format!(
                "{QUEST}: no NPC offers it, and the server did not give it"
            )]
        );
    }

    #[test]
    fn an_objective_whose_givers_have_no_place_names_them_at_once() {
        const UNPLACED: &str = "09a_Morgaine_EG";
        let mut guide = QuestGuide::clone(&guide());
        guide.objectives[0].givers = vec![UNPLACED.to_owned()];
        let mut quester = Quester::new(Arc::new(guide), vec![QUEST.to_owned()], 3);
        assert_eq!(
            quester.step(&World::default(), [0.0, 0.0], 0),
            QuestNext::Done
        );
        assert_eq!(
            quester.lines(),
            [format!(
                "{QUEST}: no NPC with a place offers it ({UNPLACED})"
            )]
        );
    }

    #[test]
    fn a_talk_with_an_npc_of_another_level_names_that_level() {
        const FAR_NPC: &str = "09a_Morgaine_EP";
        const FAR_LEVEL: &str = "nw_ori_fl_questadiana";
        let mut open_world = QuestGuide {
            level: OPEN_WORLD_LEVEL.folder.to_owned(),
            ..QuestGuide::clone(&guide())
        };
        open_world.objectives[0].tasks[0].kind = TaskKind::Talk {
            npc: FAR_NPC.to_owned(),
            topic: None,
        };
        let trial = QuestGuide {
            level: FAR_LEVEL.to_owned(),
            npcs: vec![GuideNpc {
                id: FAR_NPC.to_owned(),
                ..guide().npcs[0].clone()
            }],
            ..QuestGuide::default()
        };
        let guides = LevelGuides::from([
            (open_world.level.clone(), Arc::new(open_world.clone())),
            (FAR_LEVEL.to_owned(), Arc::new(trial)),
        ]);
        let mut quester = Quester::new(Arc::new(open_world), vec![QUEST.to_owned()], 3)
            .in_levels(Arc::new(guides));
        let world = World::with_objectives(
            vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)],
            Vec::new(),
        );
        assert_eq!(quester.step(&world, [0.0, 0.0], 0), QuestNext::Done);
        assert_eq!(
            quester.lines(),
            [format!(
                "{QUEST}: the NPC {FAR_NPC} of task {KILL} stands in level {FAR_LEVEL}, not in \
                 this one"
            )]
        );
    }

    #[test]
    fn a_tutorial_skip_goes_out_again_only_while_the_bot_is_still_in_the_tutorial() {
        let here = flat(GIVER_PLACE);
        let tutorial = World::default().in_instance(TUTORIAL_LEVEL.folder, INSTANCE, GIVER_PLACE);
        let outside = World::default().in_instance(OPEN_WORLD_LEVEL.folder, INSTANCE, GIVER_PLACE);
        let mut quester = Quester::new(guide(), vec![QUEST.to_owned()], 1).out_of_the_tutorial();
        let QuestNext::Play {
            recipe, choices, ..
        } = quester.step(&tutorial, here, 0)
        else {
            panic!("no way out of the tutorial");
        };
        assert_eq!(recipe, SKIP_TUTORIAL_RECIPE);
        assert_eq!(
            choices.fill(RETURN_TO_MAIN_WORLD_TYPE_INDEX),
            Some(&Fill::SkipTutorial)
        );
        assert!(!choices.sends(CINEMATIC_ENDED_TYPE_INDEX));
        assert_eq!(
            quester.step(&tutorial, here, SKIP_AGAIN_MS - 1),
            QuestNext::Stand
        );
        assert!(matches!(
            quester.step(&tutorial, here, SKIP_AGAIN_MS),
            QuestNext::Play { .. }
        ));
        assert!(!matches!(
            quester.step(&outside, here, 2 * SKIP_AGAIN_MS),
            QuestNext::Play {
                recipe: SKIP_TUTORIAL_RECIPE,
                ..
            }
        ));
    }

    #[test]
    fn a_quest_of_the_instance_comes_before_an_accepted_one_of_the_open_world() {
        const LEVEL: &str = "nw_dungeon_windsward_00";
        const INSIDE_QUEST: &str = "inside";
        let open_world = QuestGuide {
            level: OPEN_WORLD_LEVEL.folder.to_owned(),
            ..QuestGuide::clone(&guide())
        };
        let instance = QuestGuide {
            level: LEVEL.to_owned(),
            objectives: vec![objective(INSIDE_QUEST, None, None)],
            ..QuestGuide::clone(&guide())
        };
        let guides = LevelGuides::from([
            (open_world.level.clone(), Arc::new(open_world.clone())),
            (LEVEL.to_owned(), Arc::new(instance)),
        ]);
        let list = vec![QUEST.to_owned(), INSIDE_QUEST.to_owned()];
        let mut quester = Quester::new(Arc::new(open_world), list, 1).in_levels(Arc::new(guides));
        let inside = active(TaskWireState::Active).in_instance(LEVEL, INSTANCE, GIVER_PLACE);
        quester.step(&inside, flat(GIVER_PLACE), 0);
        assert_eq!(quester.list, [INSIDE_QUEST, QUEST]);
        assert_eq!(quester.stage, Stage::Accepting);
    }

    #[test]
    fn an_artifact_is_worn_then_each_perk_is_tried_and_the_upgrade_comes_last() {
        const ARTIFACT: &str = "Objective_Artifact_Blade";
        const BLADE: &str = "Artifact_Blade";
        const BLADE_INDEX: u32 = 7;
        const DONE_BIT: u32 = 3;
        let task = |id: &str, kind| GuideTask {
            id: id.to_owned(),
            kind,
            count: 1,
            ..GuideTask::default()
        };
        let kill = |enemy: &str| TaskKind::Kill {
            enemy: enemy.to_owned(),
            bound: false,
        };
        let guide = Arc::new(QuestGuide {
            objectives: vec![GuideObjective {
                id: ARTIFACT.to_owned(),
                kind: ARTIFACT_KIND.to_owned(),
                achievement: Some("Blade_Done".to_owned()),
                tasks: vec![
                    task(
                        "Wear",
                        TaskKind::Equip {
                            item: BLADE.to_owned(),
                        },
                    ),
                    task("Perk1", kill(PLAYER_ENEMY)),
                    GuideTask {
                        places: vec![KILL_PLACE],
                        ..task("Perk2", kill("Grunt"))
                    },
                    task(
                        "Upgrade",
                        TaskKind::Achievement {
                            expression: "Blade_Made".to_owned(),
                        },
                    ),
                ],
                ..GuideObjective::default()
            }],
            items: vec![GuideItem {
                id: BLADE.to_owned(),
                index: Some(BLADE_INDEX),
                sources: Vec::new(),
            }],
            achievements: [("blade_done".to_owned(), DONE_BIT)].into(),
            ..QuestGuide::default()
        });
        let entry = |index, id: &str, state| TaskEntry {
            instance: INSTANCE,
            index,
            task: lowercase_crc32(id),
            progress: 1,
            state,
        };
        let names = |entries: &[TaskEntry]| {
            let entries: Vec<&TaskEntry> = entries.iter().collect();
            artifact_tasks(&guide.objectives[0].tasks, &entries)
                .into_iter()
                .map(|(task, _)| task.id.as_str())
                .collect::<Vec<_>>()
        };
        let worn = entry(1, "Wear", TaskWireState::CompleteActive);
        let perks = [
            entry(2, "Perk1", TaskWireState::Complete),
            entry(3, "Perk2", TaskWireState::Complete),
        ];
        assert_eq!(names(&[]), ["Wear"]);
        assert_eq!(names(&[worn]), ["Perk1", "Perk2"]);
        assert_eq!(
            names(&perks),
            ["Upgrade"],
            "the upgrade takes the item off, and it stays off"
        );
        let world = World::with_objectives(
            vec![ObjectiveRecord::available(
                lowercase_crc32(ARTIFACT),
                INSTANCE,
            )],
            vec![worn],
        );
        let mut quester = Quester::new(Arc::clone(&guide), Vec::new(), 3).on_its_own();
        for now_ms in [0, 1] {
            assert_eq!(
                quester.step(&world, KILL_PLACE, now_ms),
                QuestNext::Fight { at: KILL_PLACE },
                "kills of players are not the bot's to get"
            );
        }
        assert_eq!(
            quester.open_artifacts(&world),
            BTreeSet::from([BLADE_INDEX])
        );
    }

    #[test]
    fn a_bot_on_its_own_leaves_a_quest_that_kills_it_again_and_again() {
        let world = active(TaskWireState::Active);
        let mut quester = Quester::new(guide(), Vec::new(), 3).on_its_own();
        quester.died(0);
        assert!(quester.lines().is_empty(), "no quest is in hand yet");
        quester.step(&world, KILL_PLACE, 0);
        for _ in 1..MOST_DEATHS {
            quester.died(1);
        }
        assert!(quester.lines().is_empty());
        quester.died(2);
        assert_eq!(quester.lines().len(), 1);
        assert!(quester.lines()[0].starts_with(QUEST));

        let mut listed = Quester::new(guide(), vec![QUEST.to_owned()], 3);
        listed.step(&world, KILL_PLACE, 0);
        for _ in 0..=MOST_DEATHS {
            listed.died(1);
        }
        assert!(listed.in_hand().is_some(), "its list names this quest");
    }

    #[test]
    fn a_bot_on_its_own_puts_a_quest_aside_that_does_not_go_on() {
        let mut quester = Quester::new(guide(), Vec::new(), 3).on_its_own();
        let world = active(TaskWireState::Active);
        assert_eq!(
            quester.step(&world, KILL_PLACE, 0),
            QuestNext::Fight { at: KILL_PLACE }
        );
        quester.step(&world, KILL_PLACE, TASK_STALL_MS);
        assert_eq!(
            quester.lines(),
            [format!("{QUEST}: task {KILL} made no progress")]
        );
        assert!(!quester.done(), "it goes on by itself");
    }

    const HUNT: &str = "01_Hunt";
    const HUNT_LEVEL: u32 = 1;
    const HUNT_PLACE: [f32; 2] = [-50.0, 0.0];
    const SUB: &str = "02_Sub";
    const SUB_KILL: &str = "02_Sub_Kill";
    const SUB_INSTANCE: u64 = 78;
    const SUB_PLACE: [f32; 2] = [0.0, -200.0];
    const FAR: [f32; 2] = [0.0, 0.0];

    /// [`guide`] with `objectives` and a quest of the first level, whose enemies at
    /// [`HUNT_PLACE`] the bot fights for experience.
    fn hunting_guide(objectives: Vec<GuideObjective>) -> Arc<QuestGuide> {
        let mut hunt = objective(HUNT, None, None);
        hunt.kind = "Journey".to_owned();
        hunt.required_level = Some(HUNT_LEVEL);
        hunt.tasks[0].places = vec![HUNT_PLACE];
        Arc::new(QuestGuide {
            objectives: objectives.into_iter().chain([hunt]).collect(),
            ..(*guide()).clone()
        })
    }

    fn running(instance: u64, task: &str) -> TaskEntry {
        TaskEntry {
            instance,
            index: 1,
            task: lowercase_crc32(task),
            progress: 0,
            state: TaskWireState::Active,
        }
    }

    #[test]
    fn a_quest_over_the_own_level_waits_while_the_bot_fights_for_experience() {
        const NEEDED: u32 = 5;
        let late = || GuideObjective {
            required_level: Some(NEEDED),
            ..objective(QUEST, None, None)
        };
        let mut quester = Quester::new(hunting_guide(vec![late()]), vec![QUEST.to_owned()], 3);
        let under = World::with_progress(HUNT_LEVEL, &[]);
        assert_eq!(
            quester.step(&under, FAR, 0),
            QuestNext::Fight { at: HUNT_PLACE }
        );
        assert_eq!(
            quester.step(&World::with_progress(NEEDED, &[]), FAR, 1),
            QuestNext::Walk {
                to: GIVER_PLACE.into(),
                arrive_m: TALK_REACH_M
            }
        );

        let mut stuck = Quester::new(hunting_guide(vec![late()]), vec![QUEST.to_owned()], 3);
        stuck.step(&under, FAR, 0);
        assert_eq!(stuck.step(&under, FAR, TASK_STALL_MS), QuestNext::Done);
        assert_eq!(
            stuck.lines(),
            [format!(
                "{QUEST}: it needs character level {NEEDED}, and the experience did not grow"
            )]
        );
    }

    /// live 2026-12-31 07:51 to 09:03: the bot waited at its one nearest hunting place, 2 kills
    /// in 10 minutes
    #[test]
    fn a_hunting_place_with_no_kill_gives_way_to_the_next_one() {
        const NEEDED: u32 = 5;
        const NEXT_PLACE: [f32; 2] = [-100.0, 0.0];
        let late = GuideObjective {
            required_level: Some(NEEDED),
            ..objective(QUEST, None, None)
        };
        let mut guide = Arc::unwrap_or_clone(hunting_guide(vec![late]));
        let hunt = guide
            .objectives
            .iter_mut()
            .find(|objective| objective.id == HUNT)
            .expect("hunt");
        hunt.tasks[0].places.push(NEXT_PLACE);
        let mut quester = Quester::new(Arc::new(guide), vec![QUEST.to_owned()], 3);
        let under = World::with_progress(HUNT_LEVEL, &[]);
        assert_eq!(
            quester.step(&under, HUNT_PLACE, 0),
            QuestNext::Fight { at: HUNT_PLACE }
        );
        quester.step(&under, HUNT_PLACE, KILL_WAIT_MS);
        assert_eq!(
            quester.step(&under, HUNT_PLACE, KILL_WAIT_MS + 1),
            QuestNext::Fight { at: NEXT_PLACE },
            "no kill at the first place in its wait"
        );
    }

    #[test]
    fn a_level_task_is_fought_for_at_the_enemies_of_the_own_level() {
        let mut levelled = objective(QUEST, None, None);
        levelled.tasks[0].kind = TaskKind::Level {
            progression: None,
            target: 5,
        };
        let mut quester = Quester::new(hunting_guide(vec![levelled]), vec![QUEST.to_owned()], 3);
        let world = active(TaskWireState::Active);
        assert_eq!(
            quester.step(&world, KILL_PLACE, 0),
            QuestNext::Fight { at: HUNT_PLACE }
        );
        assert_eq!(
            quester.step(&world, KILL_PLACE, TASK_STALL_MS),
            QuestNext::Done,
            "no experience came in all that time"
        );
    }

    #[test]
    fn an_objective_a_quest_gives_is_played_first_and_then_the_quest_again() {
        let mut parent = objective(QUEST, None, None);
        parent.tasks[0].kind = TaskKind::Objective {
            objective: SUB.to_owned(),
        };
        let mut sub = objective(SUB, None, None);
        sub.tasks[0].id = SUB_KILL.to_owned();
        sub.tasks[0].places = vec![SUB_PLACE];
        let guide = Arc::new(QuestGuide {
            objectives: vec![parent, sub],
            ..(*guide()).clone()
        });
        let parent_record = || ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE);
        let not_given =
            World::with_objectives(vec![parent_record()], vec![running(INSTANCE, KILL)]);
        let given = World::with_objectives(
            vec![
                parent_record(),
                ObjectiveRecord::available(lowercase_crc32(SUB), SUB_INSTANCE),
            ],
            vec![running(INSTANCE, KILL), running(SUB_INSTANCE, SUB_KILL)],
        );
        let mut quester = Quester::new(guide, vec![QUEST.to_owned()], 3);
        assert_eq!(
            quester.step(&not_given, KILL_PLACE, 0),
            QuestNext::Stand,
            "the server gives it"
        );
        assert_eq!(quester.step(&given, KILL_PLACE, 1), QuestNext::Stand);
        assert_eq!(
            quester.step(&given, KILL_PLACE, 2),
            QuestNext::Fight { at: SUB_PLACE }
        );
        assert_eq!(quester.step(&not_given, KILL_PLACE, 3), QuestNext::Stand);
        assert_eq!(quester.lines(), [format!("{SUB}: done")]);
        assert!(
            quester
                .in_hand()
                .is_some_and(|line| line.starts_with(QUEST)),
            "{:?}",
            quester.in_hand()
        );
    }

    #[test]
    fn an_achievement_the_end_of_another_quest_gives_is_played_for_first() {
        const GIVES: &str = "02_Sub_Done";
        let mut parent = objective(QUEST, None, None);
        parent.tasks[0].kind = TaskKind::Achievement {
            expression: GIVES.to_owned(),
        };
        let guide = Arc::new(QuestGuide {
            objectives: vec![parent, objective(SUB, None, Some(GIVES))],
            ..(*guide()).clone()
        });
        let mut quester = Quester::new(guide, vec![QUEST.to_owned()], 3);
        let world = active(TaskWireState::Active);
        assert_eq!(quester.step(&world, FAR, 0), QuestNext::Stand);
        assert_eq!(
            quester.step(&world, FAR, 1),
            QuestNext::Walk {
                to: GIVER_PLACE.into(),
                arrive_m: TALK_REACH_M
            },
            "the bot takes the other quest, though it has this one"
        );
        assert!(quester.in_hand().is_some_and(|line| line.starts_with(SUB)));
    }

    /// `C10A_M1_ListenToOxen` waits for `C10A_ListenToOxen`, which the task
    /// `C10A_M3_OxenListenedTo` of `C10A_M3_MedusaRaidVector` unlocks, not its end.
    #[test]
    fn an_achievement_a_task_of_another_quest_unlocks_is_played_for_first() {
        const UNLOCKED: &str = "02_Sub_Heard";
        let mut parent = objective(QUEST, None, None);
        parent.tasks[0].kind = TaskKind::Achievement {
            expression: UNLOCKED.to_owned(),
        };
        let mut sub = objective(SUB, None, None);
        sub.tasks.push(GuideTask {
            id: "02_Sub_Unlock".to_owned(),
            kind: TaskKind::Unlock {
                achievement: UNLOCKED.to_owned(),
            },
            count: 1,
            ..GuideTask::default()
        });
        let guide = Arc::new(QuestGuide {
            objectives: vec![parent, sub],
            ..(*guide()).clone()
        });
        let mut quester = Quester::new(guide, vec![QUEST.to_owned()], 3);
        let world = active(TaskWireState::Active);
        assert_eq!(quester.step(&world, FAR, 0), QuestNext::Stand);
        assert_eq!(
            quester.step(&world, FAR, 1),
            QuestNext::Walk {
                to: GIVER_PLACE.into(),
                arrive_m: TALK_REACH_M
            }
        );
        assert!(quester.in_hand().is_some_and(|line| line.starts_with(SUB)));
    }

    /// `darkness_azothstaff_t1` comes at the end of `99A_MSQ_11_ForgeStaff`, after its cut scene.
    #[test]
    fn an_item_that_the_end_of_another_objective_gives_is_got_by_playing_it_first() {
        const STAFF: &str = "darkness_azothstaff_t1";
        const STAFF_INDEX: u32 = 136;
        let mut parent = objective(QUEST, None, None);
        parent.tasks[0].kind = TaskKind::Equip {
            item: STAFF.to_owned(),
        };
        let staff = |objective: &str| GuideItem {
            id: STAFF.to_owned(),
            index: Some(STAFF_INDEX),
            sources: vec![GuideSource::Quest {
                objective: objective.to_owned(),
            }],
        };
        let guide = |item| {
            Arc::new(QuestGuide {
                objectives: vec![parent.clone(), objective(SUB, None, None)],
                items: vec![item],
                ..(*guide()).clone()
            })
        };
        let world = active(TaskWireState::Active);
        let mut quester = Quester::new(guide(staff(SUB)), vec![QUEST.to_owned()], 3);
        assert_eq!(quester.step(&world, FAR, 0), QuestNext::Stand);
        assert_eq!(
            quester.step(&world, FAR, 1),
            QuestNext::Walk {
                to: GIVER_PLACE.into(),
                arrive_m: TALK_REACH_M
            }
        );
        assert!(quester.in_hand().is_some_and(|line| line.starts_with(SUB)));
        let elsewhere = guide(staff("99A_MSQ_11_ForgeStaff"));
        let mut quester = Quester::new(elsewhere, vec![QUEST.to_owned()], 3);
        quester.step(&world, FAR, 0);
        assert!(
            quester
                .lines()
                .iter()
                .any(|line| line.contains("plays in another level")),
            "{:?}",
            quester.lines()
        );
    }

    /// `99G_MSQ_SM_AttackMentally_CompletePuzzle` (`TaskSlayerScript`): the server's script
    /// counts one gather of each altar, and ends the task itself.
    #[test]
    fn a_puzzle_task_uses_each_of_its_objects_once_and_then_waits() {
        const FIRST: &str = "Altar_A";
        const SECOND: &str = "Altar_B";
        const FIRST_PLACE: [f32; 3] = [KILL_PLACE[0], KILL_PLACE[1], 0.0];
        const SECOND_PLACE: [f32; 3] = [0.0, 220.0, 0.0];
        let altar = |id: &str, place, object| GuideGatherable {
            id: id.to_owned(),
            objects: vec![GuideObject {
                place,
                id: Some(object),
                tags: Vec::new(),
            }],
            ..GuideGatherable::default()
        };
        let mut puzzle = objective(QUEST, None, None);
        puzzle.tasks[0].kind = TaskKind::Script {
            script: "PuzzleMSQAttackMentally".to_owned(),
        };
        puzzle.tasks[0].places = Vec::new();
        puzzle.tasks[0].sources = [FIRST, SECOND]
            .map(|gatherable| GuideSource::Gather {
                gatherable: gatherable.to_owned(),
                tag: None,
            })
            .to_vec();
        let guide = Arc::new(QuestGuide {
            objectives: vec![puzzle],
            gatherables: vec![altar(FIRST, FIRST_PLACE, 1), altar(SECOND, SECOND_PLACE, 2)],
            ..(*guide()).clone()
        });
        let mut quester = Quester::new(guide, vec![QUEST.to_owned()], 3);
        let world = active(TaskWireState::Active);
        let used = |next: QuestNext| matches!(next, QuestNext::Play { .. });
        assert!(used(quester.step(&world, KILL_PLACE, 0)));
        assert_eq!(
            quester.step(&world, KILL_PLACE, 1),
            QuestNext::Walk {
                to: SECOND_PLACE.into(),
                arrive_m: USE_REACH_M
            },
            "the first altar counted already"
        );
        let there = flat(SECOND_PLACE);
        assert!(used(quester.step(&world, there, 2)));
        assert_eq!(
            quester.step(&world, there, 3),
            QuestNext::Stand,
            "the script ends the task"
        );
    }

    #[test]
    fn a_task_the_bot_cannot_play_does_not_hold_the_wait_beside_it_open() {
        const WAIT: &str = "01_Intro_Wait";
        /// A faction rank, which a character of no faction cannot raise.
        const RANK: &str = "Covenant";
        let mut both = objective(QUEST, None, None);
        both.tasks[0].kind = TaskKind::Level {
            progression: Some(RANK.to_owned()),
            target: 2,
        };
        both.tasks.push(GuideTask {
            id: WAIT.to_owned(),
            kind: TaskKind::Server {
                name: "TaskTimer".to_owned(),
            },
            count: 1,
            ..GuideTask::default()
        });
        let guide = Arc::new(QuestGuide {
            objectives: vec![both],
            ..(*guide()).clone()
        });
        let world = World::with_objectives(
            vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)],
            vec![running(INSTANCE, KILL), running(INSTANCE, WAIT)],
        );
        let mut quester = Quester::new(guide, vec![QUEST.to_owned()], 3);
        assert_eq!(quester.step(&world, KILL_PLACE, 0), QuestNext::Stand);
        assert_eq!(
            quester.step(&world, KILL_PLACE, TASK_STALL_MS),
            QuestNext::Done
        );
        assert_eq!(quester.lines().len(), 1, "{:?}", quester.lines());
    }

    /// The faction reputation of the rank tests, and the points its rank task needs.
    const REPUTATION: &str = "Covenant";
    const RANK_POINTS: u32 = 3_000;
    /// The reputation one mission pays (`FactionReputation` of `Faction++V2_25`).
    const MISSION_PAY: u64 = 1_085;
    /// The instance of the taken mission of the rank tests.
    const MISSION_INSTANCE: u64 = 79;
    /// How far apart the steps of the rank tests are, ms.
    const RANK_STEP_MS: u64 = 3_000;

    /// A guide whose quest needs [`RANK_POINTS`] of [`REPUTATION`], with the board of
    /// [`FACTION`] and the mission [`MISSION`], whose one task is `task`.
    fn rank_guide(task: GuideTask) -> Arc<QuestGuide> {
        let mut rank = objective(QUEST, None, None);
        rank.tasks[0].kind = TaskKind::Level {
            progression: Some(REPUTATION.to_owned()),
            target: RANK_POINTS,
        };
        Arc::new(QuestGuide {
            objectives: vec![rank],
            services: vec![faction_board()],
            missions: vec![mission(MISSION, None, task)],
            ..(*guide()).clone()
        })
    }

    /// A world of [`FACTION`] at its board that offers `offers`, with the quest of
    /// [`rank_guide`], `points` of [`REPUTATION`] and, when `taken_mission`, [`MISSION`] taken.
    fn rank_world(offers: Vec<MissionParams>, taken_mission: bool, points: u64) -> World {
        let mut objectives = vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)];
        let mut tasks = vec![running(INSTANCE, KILL)];
        if taken_mission {
            objectives.push(taken(MISSION, MISSION_INSTANCE));
            tasks.push(running(MISSION_INSTANCE, RETURN));
        }
        World::at_board(FACTION, offers, objectives)
            .with_tasks(tasks)
            .with_points(REPUTATION, points)
    }

    /// The recipes `quester` plays in `world` at the board in the steps `steps`.
    fn recipes_at_board(
        quester: &mut Quester,
        world: &World,
        steps: std::ops::Range<u64>,
    ) -> Vec<&'static str> {
        steps
            .filter_map(
                |step| match quester.step(world, flat(GIVER_PLACE), step * RANK_STEP_MS) {
                    QuestNext::Play { recipe, .. } => Some(recipe),
                    _ => None,
                },
            )
            .collect()
    }

    #[test]
    fn a_faction_rank_is_raised_with_the_missions_of_the_faction_board() {
        let mut quester = Quester::new(rank_guide(return_task()), vec![QUEST.to_owned()], 3);
        let offered = rank_world(vec![offer(MISSION)], false, 0);
        assert_eq!(
            recipes_at_board(&mut quester, &offered, 0..8),
            [
                TALK_RECIPE,
                FACTION_BOARD_RECIPE,
                MISSION_TAKE_RECIPE,
                BOARD_CLOSE_RECIPE
            ],
            "a list's quest takes the missions too"
        );
        let with_mission = rank_world(Vec::new(), true, 0);
        let handed_in = (8..16_u64).find_map(|step| {
            match quester.step(&with_mission, flat(GIVER_PLACE), step * RANK_STEP_MS) {
                QuestNext::Play {
                    recipe: MISSION_HAND_IN_RECIPE,
                    choices,
                    ..
                } => choices.fill(HAND_IN_MISSION_TYPE_INDEX).cloned(),
                _ => None,
            }
        });
        assert_eq!(handed_in, Some(Fill::MissionInstance(MISSION_INSTANCE)));
        let paid = rank_world(vec![offer(MISSION)], false, MISSION_PAY);
        let offers_end = BOARD_OFFERS_MS / RANK_STEP_MS;
        assert!(
            !recipes_at_board(&mut quester, &paid, 16..offers_end).contains(&MISSION_TAKE_RECIPE),
            "the board offers new missions only once its offers expired"
        );
        assert!(
            recipes_at_board(&mut quester, &paid, offers_end + 16..offers_end + 24)
                .contains(&MISSION_TAKE_RECIPE)
        );
        assert!(
            quester.lines().contains(&format!("{MISSION}: {DONE}")),
            "{:?}",
            quester.lines()
        );
    }

    #[test]
    fn a_mission_that_did_not_raise_the_faction_rank_ends_the_rank_task() {
        // The mission's one task needs a character level for which the guide has no enemies.
        let unplayable = GuideTask {
            kind: TaskKind::Level {
                progression: None,
                target: RANK_POINTS,
            },
            ..return_task()
        };
        let mut quester = Quester::new(rank_guide(unplayable), vec![QUEST.to_owned()], 3);
        let world = rank_world(Vec::new(), true, 0);
        assert_eq!(quester.step(&world, flat(GIVER_PLACE), 0), QuestNext::Stand);
        assert_eq!(
            quester.step(&world, flat(GIVER_PLACE), RANK_STEP_MS),
            QuestNext::Done
        );
        assert_eq!(
            quester.lines().last(),
            Some(&format!(
                "{QUEST}: it needs {RANK_POINTS} points of {REPUTATION}, and the mission it \
                 played last did not raise them"
            ))
        );
    }

    /// `9401_Goto_Cave` (live 2026-12-31): its volume `TV_Befriend_Cave` is a cave at 143.8 m,
    /// and the bot stood at 158 m on the rock over it, within a metre of its centre.
    #[test]
    fn a_go_to_place_with_a_height_is_reached_only_on_its_floor() {
        const CAVE: [f32; 3] = [9101.822, 5147.275, 143.8];
        const ROCK_M: f32 = 158.0;
        let cave = [CAVE[0], CAVE[1]];
        let mut go = objective(QUEST, None, None);
        go.tasks[0] = GuideTask {
            id: KILL.to_owned(),
            kind: TaskKind::Go,
            count: 1,
            places: vec![cave],
            floors: vec![CAVE],
            ..GuideTask::default()
        };
        let guide = Arc::new(QuestGuide {
            level: OPEN_WORLD_LEVEL.folder.to_owned(),
            objectives: vec![go],
            ..(*guide()).clone()
        });
        let at = |height_m| {
            World::with_objectives(
                vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)],
                vec![running(INSTANCE, KILL)],
            )
            .in_instance(OPEN_WORLD_LEVEL.folder, 0, [cave[0], cave[1], height_m])
        };
        let mut quester = Quester::new(guide, vec![QUEST.to_owned()], 3);
        assert_eq!(
            quester.step(&at(ROCK_M), cave, 0),
            QuestNext::Walk {
                to: CAVE.into(),
                arrive_m: GO_MARK_M
            },
            "over the cave the bot is not there yet"
        );
        assert_eq!(quester.step(&at(CAVE[2]), cave, 1), QuestNext::Stand);
    }

    /// `06A_MSQ_12_DefeatPirateCaptain_kill_pirateCaptain` (live 2026-12-31): the captain spawns
    /// on a deck at 93.6 m, and the bot fought the mobs of the shore under it at 85 m.
    #[test]
    fn a_kill_place_with_a_height_is_fought_at_once_the_bot_stood_on_its_mark() {
        const DECK: [f32; 3] = [8845.31, 2221.04, 93.61];
        const SHORE: [f32; 3] = [8829.4, 2229.7, 85.4];
        const CAPTAIN: &str = "Undead_Officer_Named_00";
        let deck = flat(DECK);
        let mut fight = objective(QUEST, None, None);
        fight.tasks[0] = GuideTask {
            id: KILL.to_owned(),
            kind: TaskKind::Kill {
                enemy: CAPTAIN.to_owned(),
                bound: true,
            },
            count: 1,
            // the data gives the deck twice, a few mm apart
            places: vec![deck, [8845.316, 2221.0427]],
            floors: vec![DECK],
            ..GuideTask::default()
        };
        let guide = Arc::new(QuestGuide {
            level: OPEN_WORLD_LEVEL.folder.to_owned(),
            objectives: vec![fight],
            ..(*guide()).clone()
        });
        let at = |feet: [f32; 3]| {
            World::with_objectives(
                vec![ObjectiveRecord::available(lowercase_crc32(QUEST), INSTANCE)],
                vec![running(INSTANCE, KILL)],
            )
            .in_instance(OPEN_WORLD_LEVEL.folder, 0, feet)
        };
        let mut quester = Quester::new(guide, vec![QUEST.to_owned()], 3);
        let to_deck = QuestNext::Walk {
            to: DECK.into(),
            arrive_m: KILL_MARK_M,
        };
        assert_eq!(quester.step(&at(SHORE), flat(SHORE), 0), to_deck);
        let under_deck = [DECK[0], DECK[1], SHORE[2]];
        assert_eq!(
            quester.step(&at(under_deck), deck, 1),
            to_deck,
            "under the deck the bot is not on its mark"
        );
        assert_eq!(
            quester.step(&at(DECK), deck, 2),
            QuestNext::Fight { at: deck }
        );
        assert_eq!(
            quester.step(&at(SHORE), flat(SHORE), 3),
            QuestNext::Fight { at: deck },
            "a chase off the mark does not call the bot back"
        );
    }
}
