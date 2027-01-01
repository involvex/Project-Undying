// SPDX-License-Identifier: AGPL-3.0-or-later
//! `config/client-bot.toml` with `NW_BOT_` overrides: where the bots log in, where the recipes
//! and the retail captures of their messages lie, and `[fleet]`, the bots of one process.

use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nw_common::config::{ConfigError, load_config_apart};
use serde::Deserialize;

use crate::brain::{GoalSource, Hunt, Target, Then};
use crate::matches::MatchKind;
use crate::pairs::ALONE;

/// Environment prefix of overrides.
pub const BOT_ENV_PREFIX: &str = "NW_BOT_";
/// The bad connection switch of the link ([`nw_rep_client::udp::LINK_FAULTS_ENV`]), which starts
/// with [`BOT_ENV_PREFIX`] too but is no config key.
const BOT_FOREIGN_ENV: &[&str] = &[nw_rep_client::udp::LINK_FAULTS_ENV];
/// Environment variable with the password of every bot account (the old bot's swarm used the
/// same one).
pub const PASSWORD_ENV: &str = "NW_SECRET_BOT_SWARM_PASSWORD";
/// The committed example configuration.
pub const DEFAULT_CONFIG: &str = "config/client-bot.toml";

/// The whole configuration.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BotConfig {
    /// `https://login.<domain>`.
    pub login_url: String,
    /// `https://game.<domain>`.
    pub game_url: String,
    /// The address the hosts of `login_url` and `game_url` are sent to instead of their DNS
    /// address (a local stack under its public names). Left out: the DNS address.
    #[serde(default)]
    pub connect_address: Option<IpAddr>,
    /// The gateway's certificate; the bot trusts only this file.
    pub certificate_file: PathBuf,
    /// DTLS MTU.
    pub mtu: u32,
    /// Seconds to wait for the registration response.
    pub registration_timeout_seconds: u64,
    /// The recipes folder.
    pub recipes_dir: PathBuf,
    /// The retail captures folder the recipes' proofs name.
    pub captures_dir: PathBuf,
    /// `[fleet]`: the bots of one process.
    pub fleet: FleetConfig,
}

/// `[fleet]`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetConfig {
    /// Bots to run.
    pub bots: usize,
    /// Account names are this and a number.
    pub account_prefix: String,
    /// Character names are this and three letters.
    pub character_prefix: String,
    /// New bots per second.
    pub bots_per_second: u32,
    /// The archetype pick of a new bot character (a backstory id of the client's data).
    pub backstory: String,
    /// Seconds each bot stays in the world; 0: until the standard input closes.
    pub duration_seconds: u64,
    /// Whether a bot that the server closed, or whose connection failed after its first login,
    /// logs in again while its time lasts, as the game client's retry loop does through a
    /// restart or a maintenance ([`crate::fleet::reconnect_pause`]). Left out: true.
    #[serde(default = "reconnects")]
    pub reconnect: bool,
    /// How long each bot stays in the game before it logs out and in again and checks that it
    /// has what it had, minutes (with a run of a set length). Left out: it stays.
    #[serde(default)]
    pub relog_minutes: Option<u64>,
    /// Receive and send buffer of each bot socket, bytes.
    pub udp_buffer_bytes: usize,
    /// The sims' metrics pages, read before and after the run (their tick times).
    /// Empty: none is read and the run has no check of them.
    pub metrics_urls: Vec<String>,
    /// The leaderboards read after the run as the client's screen reads one
    /// ([`crate::boards`]), by board id. Left out: none.
    #[serde(default)]
    pub leaderboards: Vec<String>,
    /// The recipes each bot plays in order once in the game (recipe names).
    pub course: Vec<String>,
    /// The recipes the members of each group (with groups of two: bots 1, 3, 5, ...) play in
    /// place of `course`: the answer to their leader's duel challenge or group invite. Left out:
    /// every bot plays `course`.
    #[serde(default)]
    pub partner_course: Vec<String>,
    /// Bots in each group: the first one leads and plays `course`, its `n`th group invite names
    /// its `n`th member. A duel pair is a group of two.
    #[serde(default = "pair_size")]
    pub group_size: usize,
    /// The game mode id (`GameModeId` of the client's game modes) of a dungeon run: after its
    /// course each bot waits for its group, asks for the game mode, enters, hunts the `dungeon`
    /// goals and leaves after the run's end. Left out: no run.
    #[serde(default)]
    pub dungeon: Option<String>,
    /// How many dungeon runs each bot plays; 0: again and again while it runs. Left out: one.
    #[serde(default = "one_run")]
    pub dungeon_runs: u32,
    /// The mutation difficulty of the dungeon runs, 1 to [`MAX_MUTATION_DIFFICULTY`]. Left out: a
    /// normal run.
    #[serde(default)]
    pub dungeon_difficulty: u8,
    /// Whether the group leaves each dungeon run by a vote ([`crate::leave_vote`]) in place of
    /// playing it. It needs a `group_size` above one. Left out: no.
    #[serde(default)]
    pub dungeon_vote: bool,
    /// The dungeon script file of the content folder (`instances/dungeon-scripts.json`,
    /// written by `content-tool dungeon-scripts` from the game paks): the encounter places of
    /// the run's level. Needed with `dungeon`.
    #[serde(default)]
    pub dungeon_file: Option<PathBuf>,
    /// A retail capture ledger of a run through the same dungeon, in the captures folder: the
    /// route walks the retail player's way. Needed with `dungeon`.
    #[serde(default)]
    pub dungeon_walk: Option<PathBuf>,
    /// Whether each bot leaves the tutorial at once, as a player does with the button of the menu
    /// (with `quest_guides`). Left out: it plays the tutorial.
    #[serde(default)]
    pub skip_tutorial: bool,
    /// Whether each bot also does the tour of the systems no quest needs, between its quests
    /// (with `quest_guides`).
    #[serde(default)]
    pub tour: bool,
    /// The game mode ids of the matches each bot plays after its course, in order: `Arena3v3`,
    /// `OutpostRush`, `CaptureTheFlag`, `Dungeon` (a random expedition, with `quest_guides`) or
    /// `Catacombs`. A bot of a group (`partner_course`) joins with it.
    #[serde(default)]
    pub matches: Vec<String>,
    /// The game mode ids of the expeditions and trials each bot visits after its matches, in
    /// order, with no quest for them (with `quest_guides`). A bot of a group goes with it.
    #[serde(default)]
    pub visits: Vec<String>,
    /// Whether the two bots of each pair play with each other after their course: trades, a
    /// company, a group, a raid, the Group Finder, friends, chat and a duel ([`crate::duet`]).
    /// It needs a `group_size` of two.
    #[serde(default)]
    pub together: bool,
    /// How many events of the world map (breaches, world bosses and others) each bot goes to
    /// after its visits (with `quest_guides`). Left out: none.
    #[serde(default)]
    pub world_events: u32,
    /// How many large chests of elite areas each bot opens after its map events (with
    /// `quest_guides`). Left out: none.
    #[serde(default)]
    pub elite_chests: u32,
    /// The war or the invasion each bot signs up for after its visits. Left out: none.
    #[serde(default)]
    pub war: Option<WarConfig>,
    /// The levels folder of the content folder, with the quest guide of each level
    /// (`<level>/quest-guide.json`, written by `content-tool quest-guide`): after its course each bot plays the quests of `quests`, or
    /// those of `quest_kind`, or with neither the ones it picks itself, and fights with the
    /// `enemies` goals. Left out: no quests.
    #[serde(default)]
    pub quest_guides: Option<PathBuf>,
    /// The objective ids each bot plays, in order (with `quest_guides`).
    #[serde(default)]
    pub quests: Vec<String>,
    /// Or the `Type` of the objectives each bot plays, in the order their achievements unlock
    /// them (`MainStoryQuest`: the main story; with `quest_guides`).
    #[serde(default)]
    pub quest_kind: Option<String>,
    /// Where each bot is set before its course, east, north and height, m: a game master
    /// teleport line before the measured part (the account needs the game master rank).
    #[serde(default)]
    pub start_at: Option<[f32; 3]>,
    /// The character level each bot gets before its course, for a test start: a game master
    /// line `!level <level>` after the start teleport, left out for a character at that level
    /// or over it (the account needs the game master rank). A grown bot grows on from it. Left
    /// out: none.
    #[serde(default)]
    pub start_level: Option<u32>,
    /// Whether each bot with a given build gets the top gear before its course, for a test of
    /// the content: a game master line `!gearup` after the bot wears its build, which puts on
    /// the best item of each worn kind at its highest gear score (the account needs the game
    /// master rank). Only with `build_source = "given"`: a grown bot finds its own gear.
    #[serde(default)]
    pub top_gear: bool,
    /// The quest ids whose requirement each bot gets met before its course, for a test start: a
    /// game master line `!unlock <quest id>` each, before the `open_quests` lines, which ends
    /// each quest before it and sets its achievements, with their rewards; left out for a
    /// character that meets the requirement (the account needs the game master rank). Never
    /// part of the quest path. Left out: none.
    #[serde(default)]
    pub unlock_quests: Vec<String>,
    /// The objective ids each bot gets open before its course, for a test start: a game master
    /// line `!quest <objective id>` each, after the start teleport and the build (the account
    /// needs the game master rank). Never part of the quest path. Left out: none.
    #[serde(default)]
    pub open_quests: Vec<String>,
    /// The item ids each bot gets one of before its course, for a test start: a game master
    /// line `!give <item id> 1` each, after the build; an item the bot already owns is left
    /// out. Never part of the quest path. Left out: none.
    #[serde(default)]
    pub give_items: Vec<String>,
    /// Where each bot walks after its course, east and north, m; left out: it stands.
    #[serde(default)]
    pub walk_to: Option<[f32; 2]>,
    /// The goals each bot goes after once its course is played, again and again, in place of
    /// `walk_to`: `quest_places`, `gatherables`, `opponent`, `enemies` or `dungeon`.
    #[serde(default)]
    pub goals: Option<GoalSource>,
    /// How near the place of `walk_to` or a goal counts as there, m.
    pub arrive_m: f32,
    /// The player build table (`combat/player-builds.json` of the content folder, written by
    /// `content-tool player-builds`): each bot knows its items by it, wears what is better and
    /// spends its points. Left out: the bots keep what they wear.
    #[serde(default)]
    pub builds_file: Option<PathBuf>,
    /// The hit volumes of the creatures (`combat/hit-volumes.json` of the content folder, written
    /// by `content-tool hit-volumes`): a bot names by it what its blunderbuss hits. Left out: it
    /// presses the attack key and fires no pellets.
    #[serde(default)]
    pub hit_volumes_file: Option<PathBuf>,
    /// The territories of the open world (`open-world/territory-plots.json` of the content folder,
    /// written by `content-tool territory-plots`): a bot reports with it each one it goes into and
    /// out of. Left out: it reports none.
    #[serde(default)]
    pub territory_plots_file: Option<PathBuf>,
    /// Where a bot's build comes from (with `builds_file`).
    #[serde(default)]
    pub build_source: BuildSource,
    /// The seed of the builds: bot `n` picks with this seed plus `n`, so a run with the same
    /// seed gives each seat the same build.
    #[serde(default)]
    pub build_seed: u64,
}

/// A war or an invasion the bots sign up for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WarConfig {
    /// The territory.
    pub territory: u16,
    /// The side the leaders of the groups sign up for; the others take the other one.
    pub side: WarSide,
    /// Whether every bot takes the same side, as in an invasion.
    #[serde(default)]
    pub one_side: bool,
}

/// A side of a war.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WarSide {
    /// The side that attacks the fort.
    Attacker,
    /// The side that holds the fort; the only side of an invasion.
    Defender,
}

/// Where a bot's build comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BuildSource {
    /// Game master lines give it a picked build at the highest level before its course.
    #[default]
    Given,
    /// The bot grows as a player does: it has what it finds and what its levels give.
    Grown,
}

/// What picks the quests of a bot from the quest guide.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestPick {
    /// These objective ids, in order.
    List(Vec<String>),
    /// The objectives of this `Type`, in the order their achievements unlock them.
    Kind(String),
    /// Each bot picks its quests itself, as a player does ([`crate::pick::Pick`]).
    Own,
}

/// The highest mutation difficulty the client asks for (`MAX_MUTATION_DIFFICULTY` of its
/// `dungeonenterscreen.luac`).
const MAX_MUTATION_DIFFICULTY: u8 = 10;

/// The default count of dungeon runs.
const fn one_run() -> u32 {
    1
}

/// The default reconnect: on, as the game client never ends its retry loop (live 2026-12-31:
/// a stack restart left 2 quest bots stopped by 10 s of silence).
const fn reconnects() -> bool {
    true
}

/// The default group: a duel pair.
const fn pair_size() -> usize {
    crate::pairs::PAIR_SIZE
}

impl FleetConfig {
    /// The start place of each bot ([`Self::start_at`]).
    ///
    /// # Errors
    ///
    /// Returns the config fault when `start_at` comes without `skip_tutorial`: a new character
    /// comes into the tutorial, and the setup teleport waits for the open world, which the
    /// tutorial reaches only at its end.
    pub fn start(&self) -> Result<Option<[f32; 3]>, String> {
        if self.start_at.is_some() && !self.skip_tutorial {
            return Err(
                "config fault: [fleet] start_at needs skip_tutorial = true: a new \
                        character is in the tutorial, where the start place is off the level"
                    .to_owned(),
            );
        }
        Ok(self.start_at)
    }

    /// The character level each bot gets before its course ([`Self::start_level`]).
    ///
    /// # Errors
    ///
    /// Returns the config fault when `start_level` comes with a given build (`builds_file` and
    /// `build_source = "given"`): the build sets the highest level already.
    pub fn level_boost(&self) -> Result<Option<u32>, String> {
        if self.start_level.is_some() && self.gives_builds() {
            return Err(
                "config fault: [fleet] start_level needs build_source = \"grown\": a given \
                 build sets the highest level already"
                    .to_owned(),
            );
        }
        Ok(self.start_level)
    }

    /// Whether each bot gets the top gear before its course ([`Self::top_gear`]).
    ///
    /// # Errors
    ///
    /// Returns the config fault when `top_gear` comes without a given build (`builds_file` and
    /// `build_source = "given"`): a grown bot finds its own gear.
    pub fn gear_up(&self) -> Result<bool, String> {
        if self.top_gear && !self.gives_builds() {
            return Err(
                "config fault: [fleet] top_gear needs builds_file and build_source = \"given\": \
                 a grown bot finds its own gear"
                    .to_owned(),
            );
        }
        Ok(self.top_gear)
    }

    /// Whether each bot gets a build picked from the build table.
    fn gives_builds(&self) -> bool {
        self.builds_file.is_some() && self.build_source == BuildSource::Given
    }

    /// What each bot does after its course.
    ///
    /// # Errors
    ///
    /// Returns the reason when both `walk_to` and `goals` are given.
    pub fn then(&self) -> Result<Option<Then>, String> {
        match (self.walk_to, self.goals) {
            (Some(_), Some(_)) => Err("[fleet] gives both walk_to and goals".to_owned()),
            (Some(place), None) => Ok(Some(Then::WalkTo(Target {
                place,
                arrive_m: self.arrive_m,
            }))),
            (None, Some(goals)) => Ok(Some(Then::Hunt(Hunt {
                goals,
                arrive_m: self.arrive_m,
            }))),
            (None, None) => Ok(None),
        }
    }

    /// The folder of the quest guides and what picks its quests, when the bots play quests.
    ///
    /// # Errors
    ///
    /// Returns the reason when `quests` or `quest_kind` comes without `quest_guides`, both
    /// come.
    pub fn quest_pick(&self) -> Result<Option<(&Path, QuestPick)>, String> {
        let pick = match (self.quests.is_empty(), &self.quest_kind) {
            (false, Some(_)) => {
                return Err("[fleet] gives both quests and quest_kind".to_owned());
            }
            (false, None) => Some(QuestPick::List(self.quests.clone())),
            (true, Some(kind)) => Some(QuestPick::Kind(kind.clone())),
            (true, None) => None,
        };
        match (&self.quest_guides, pick) {
            (Some(guide), pick) => Ok(Some((guide, pick.unwrap_or(QuestPick::Own)))),
            (None, None) => Ok(None),
            (None, Some(_)) => Err("[fleet] quests and quest_kind need quest_guides".to_owned()),
        }
    }

    /// The game mode id, the dungeon script file and the walk ledger of the dungeon run, when
    /// there is one.
    ///
    /// # Errors
    ///
    /// Returns the reason when only some of `dungeon`, `dungeon_file` and `dungeon_walk` are
    /// given, for a `dungeon_difficulty` above [`MAX_MUTATION_DIFFICULTY`], and for a
    /// `dungeon_vote` with no group or with more than one run: a player starts the next vote 600 s
    /// after the last one at the earliest (`CAP-0029` 1794131834443 ms).
    pub fn dungeon_run(&self) -> Result<Option<(&str, &Path, &Path)>, String> {
        if self.dungeon_difficulty > MAX_MUTATION_DIFFICULTY {
            return Err(format!(
                "[fleet] dungeon_difficulty goes up to {MAX_MUTATION_DIFFICULTY}"
            ));
        }
        if self.dungeon_vote && (self.dungeon.is_none() || self.group_size <= ALONE) {
            return Err("[fleet] dungeon_vote needs a dungeon and a group".to_owned());
        }
        if self.dungeon_vote && self.dungeon_runs != one_run() {
            return Err("[fleet] dungeon_vote goes with one dungeon run".to_owned());
        }
        match (&self.dungeon, &self.dungeon_file, &self.dungeon_walk) {
            (Some(game_mode), Some(file), Some(walk)) => Ok(Some((game_mode, file, walk))),
            (None, None, None) => Ok(None),
            _ => Err(
                "[fleet] needs all of dungeon, dungeon_file and dungeon_walk, or none".to_owned(),
            ),
        }
    }

    /// The matches of `matches`, in order.
    ///
    /// # Errors
    ///
    /// Returns the reason when a game mode id is not that of a match.
    pub fn match_kinds(&self) -> Result<Vec<MatchKind>, String> {
        self.matches
            .iter()
            .map(|mode| {
                MatchKind::of_mode(mode)
                    .ok_or_else(|| format!("[fleet] matches: {mode} is not a matched game mode"))
            })
            .collect()
    }

    /// The time each bot stays in the world; `None`: until the run is told to stop.
    pub const fn duration(&self) -> Option<Duration> {
        match self.duration_seconds {
            0 => None,
            seconds => Some(Duration::from_secs(seconds)),
        }
    }
}

/// Reads the configuration.
///
/// # Errors
///
/// Returns [`ConfigError`] when the file is missing or has a wrong key or type.
pub fn load_bot_config(path: &Path) -> Result<BotConfig, ConfigError> {
    load_config_apart(path, BOT_ENV_PREFIX, BOT_FOREIGN_ENV)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMITTED_CONFIG: &str =
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../config/client-bot.toml");

    #[test]
    fn committed_example_config_loads() {
        let config = load_bot_config(Path::new(COMMITTED_CONFIG)).expect("the example loads");
        assert!(config.fleet.bots > 0);
        assert_eq!(
            config.fleet.duration(),
            Some(Duration::from_secs(config.fleet.duration_seconds))
        );
        assert!(config.login_url.starts_with("https://"));
        assert_eq!(config.fleet.then(), Ok(None));
    }

    #[test]
    fn the_fleet_walks_to_a_place_or_hunts_goals_but_not_both() {
        let mut fleet = load_bot_config(Path::new(COMMITTED_CONFIG))
            .expect("the example loads")
            .fleet;
        fleet.goals = Some(GoalSource::Gatherables);
        assert_eq!(
            fleet.then(),
            Ok(Some(Then::Hunt(Hunt {
                goals: GoalSource::Gatherables,
                arrive_m: fleet.arrive_m,
            })))
        );
        fleet.walk_to = Some([1.0, 2.0]);
        assert!(fleet.then().is_err());
        fleet.goals = None;
        assert_eq!(
            fleet.then(),
            Ok(Some(Then::WalkTo(Target {
                place: [1.0, 2.0],
                arrive_m: fleet.arrive_m,
            })))
        );
    }

    #[test]
    fn a_start_place_needs_the_tutorial_skip() {
        let mut fleet = load_bot_config(Path::new(COMMITTED_CONFIG))
            .expect("the example loads")
            .fleet;
        let place = [9914.5, 4820.25, 123.75];
        fleet.start_at = Some(place);
        fleet.skip_tutorial = false;
        assert!(
            fleet
                .start()
                .is_err_and(|why| why.starts_with("config fault"))
        );
        fleet.skip_tutorial = true;
        assert_eq!(fleet.start(), Ok(Some(place)));
    }

    #[test]
    fn a_start_level_goes_with_a_grown_build_only() {
        const BOOST: u32 = 17;
        let mut fleet = load_bot_config(Path::new(COMMITTED_CONFIG))
            .expect("the example loads")
            .fleet;
        fleet.start_level = Some(BOOST);
        fleet.builds_file = Some(PathBuf::from("player-builds.json"));
        fleet.build_source = BuildSource::Given;
        assert!(
            fleet
                .level_boost()
                .is_err_and(|why| why.starts_with("config fault"))
        );
        fleet.build_source = BuildSource::Grown;
        assert_eq!(fleet.level_boost(), Ok(Some(BOOST)));
        fleet.builds_file = None;
        fleet.build_source = BuildSource::Given;
        assert_eq!(fleet.level_boost(), Ok(Some(BOOST)), "no build is given");
    }

    #[test]
    fn a_bot_reconnects_unless_the_config_says_no() {
        let fleet = load_bot_config(Path::new(COMMITTED_CONFIG))
            .expect("the example loads")
            .fleet;
        assert!(fleet.reconnect, "left out: the client's own retry loop");
    }

    #[test]
    fn top_gear_goes_with_a_given_build_only() {
        let mut fleet = load_bot_config(Path::new(COMMITTED_CONFIG))
            .expect("the example loads")
            .fleet;
        assert_eq!(fleet.gear_up(), Ok(false), "left out: none");
        fleet.top_gear = true;
        fleet.builds_file = Some(PathBuf::from("player-builds.json"));
        fleet.build_source = BuildSource::Grown;
        assert!(
            fleet
                .gear_up()
                .is_err_and(|why| why.starts_with("config fault"))
        );
        fleet.builds_file = None;
        fleet.build_source = BuildSource::Given;
        assert!(
            fleet
                .gear_up()
                .is_err_and(|why| why.starts_with("config fault")),
            "no build table"
        );
        fleet.builds_file = Some(PathBuf::from("player-builds.json"));
        assert_eq!(fleet.gear_up(), Ok(true));
    }

    #[test]
    fn a_dungeon_vote_needs_a_group_and_goes_with_one_run() {
        let mut fleet = load_bot_config(Path::new(COMMITTED_CONFIG))
            .expect("the example loads")
            .fleet;
        fleet.dungeon = Some("DungeonAmrine".to_owned());
        fleet.dungeon_file = Some(PathBuf::from("dungeon-scripts.json"));
        fleet.dungeon_walk = Some(PathBuf::from("walk"));
        fleet.dungeon_vote = true;
        fleet.dungeon_runs = one_run();
        fleet.group_size = ALONE;
        assert!(fleet.dungeon_run().is_err(), "a vote needs a group");
        fleet.group_size = ALONE + 1;
        assert!(fleet.dungeon_run().is_ok());
        fleet.dungeon_runs = one_run() + 1;
        assert!(fleet.dungeon_run().is_err(), "the next vote comes too soon");
        fleet.dungeon_vote = false;
        assert!(fleet.dungeon_run().is_ok(), "runs with no vote repeat");
    }

    #[test]
    fn quests_come_from_a_guide_and_a_list_or_a_kind() {
        let mut fleet = load_bot_config(Path::new(COMMITTED_CONFIG))
            .expect("the example loads")
            .fleet;
        assert_eq!(fleet.quest_pick(), Ok(None), "the example plays no quests");
        fleet.quest_kind = Some("MainStoryQuest".to_owned());
        assert!(fleet.quest_pick().is_err(), "a kind needs the guide");
        fleet.quest_guides = Some(PathBuf::from("levels"));
        assert_eq!(
            fleet.quest_pick(),
            Ok(Some((
                Path::new("levels"),
                QuestPick::Kind("MainStoryQuest".to_owned())
            )))
        );
        fleet.quests = vec!["01_Intro".to_owned()];
        assert!(fleet.quest_pick().is_err(), "a list and a kind");
        fleet.quest_kind = None;
        assert_eq!(
            fleet.quest_pick(),
            Ok(Some((
                Path::new("levels"),
                QuestPick::List(vec!["01_Intro".to_owned()])
            )))
        );
        fleet.quests.clear();
        assert_eq!(
            fleet.quest_pick(),
            Ok(Some((Path::new("levels"), QuestPick::Own))),
            "with no pick each bot picks itself"
        );
    }
}
