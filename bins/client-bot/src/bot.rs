// SPDX-License-Identifier: AGPL-3.0-or-later
//! One light bot of a fleet: its [`Body`] reads the server and sends the client's messages, its
//! [`Brain`] picks the next recipe or the keys toward a place, and its partner's character id
//! comes from the fleet's [`Pairs`]. A bot with a build plays its [`Setup`] first. A bot of a
//! dungeon fleet plays its [`Run`] after its course.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use nw_formats::hit_volumes::HitVolumes;
use nw_formats::player_builds::PlayerBuilds;
use nw_formats::territory_plots::TerritoryPlots;
use nw_messages::level_info::OPEN_WORLD_LEVEL;
use nw_messages::war_signup::{SIDE_ATTACKER, SIDE_DEFENDER};
use nw_messages::{InputDevice, InputHead};
use nw_rep_client::rep::RepClient;
use nw_rep_client::udp::RepOutcome;
use serde::de::DeserializeOwned;

use crate::areas::Areas;
use crate::body::{Body, BodyError, report};
use crate::brain::{
    BLOCK, Brain, DODGE, DUNGEON_ACTIVATE, DUNGEON_ASK, DUNGEON_LEAVE, DUNGEON_TELEPORT,
    EQUIP_ITEM, Game, GoalSource, HEAVY_ATTACK, LIGHT_ATTACK, RESPAWN, SPEND_ATTRIBUTES,
    SPEND_WEAPON_POINTS, Then, USE_CONSUMABLE, Visit, WEAPON_SWAP, built_recipe,
};
use crate::build::{Build, gear_up_line, give_line, level_line};
use crate::chests::ChestRun;
use crate::config::{BuildSource, QuestPick, WarConfig, WarSide};
use crate::dress::Dress;
use crate::duet::Duet;
use crate::dungeon::{Route, Run};
use crate::events::Events;
use crate::fight::ABILITY_RECIPES;
use crate::fleet::FleetBot;
use crate::hang::Hang;
use crate::matches::{Match, MatchKind};
use crate::pairs::{ALONE, Meetings, PAIR_SIZE, Pairs};
use crate::quest::{LevelGuides, Quester, TALK_RECIPE, TOPIC_RECIPE};
use crate::recipe::{Recipe, read_recipes, retail_head};
use crate::sends::PreparedSends;
use crate::setup::{Setup, quest_line, teleport_line, unlock_line};
use crate::sight::{Posts, Sight};
use crate::store::Catalog;
use crate::territories::Territories;
use crate::verdict::{Judge, Played};
use crate::war::War;
use crate::wardrobe::Wardrobe;
use crate::ways::WayFinder;

/// Registration status of an accepted client.
const REGISTERED: u32 = 0;

/// The content table of the file `path`.
pub(crate) fn read_table<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let told = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let bytes = std::fs::read(path).map_err(|error| told(&error))?;
    serde_json::from_slice(&bytes).map_err(|error| told(&error))
}

/// How many of each thing a bot goes out for in the open world.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Outings {
    /// Events of the world map.
    pub world_events: u32,
    /// Large chests of elite areas.
    pub elite_chests: u32,
}

/// What every bot of a fleet shares: the recipes, their retail messages and the input head.
#[derive(Debug)]
pub struct Kit {
    /// Every recipe.
    pub recipes: Vec<Recipe>,
    /// The retail messages of the built recipes.
    pub sends: PreparedSends,
    /// The recipes each bot plays in order.
    pub course: Vec<String>,
    /// The recipes the members of each group play in order, in place of `course`; empty:
    /// `course`.
    pub partner_course: Vec<String>,
    /// The character ids of the fleet's bots and the size of its groups.
    pub pairs: Pairs,
    /// The board on which the fleet's bots find each other for the quest steps that need other
    /// players.
    pub meetings: Arc<Meetings>,
    /// What each bot of the fleet says of itself.
    pub posts: Posts,
    /// Whether each bot leaves the tutorial at once.
    pub skip_tutorial: bool,
    /// Whether each bot does the tour ([`crate::tour`]).
    pub tour: bool,
    /// Whether the bots of each pair play with each other ([`crate::duet`]).
    pub together: bool,
    /// The expeditions and trials of each bot.
    pub visits: Vec<String>,
    /// The matches of each bot.
    pub matches: Vec<MatchKind>,
    /// What each bot goes out for in the open world.
    pub outings: Outings,
    /// The war of each bot.
    pub war: Option<WarConfig>,
    /// The game mode id and the route of each bot's dungeon run, when the fleet runs one.
    pub dungeon: Option<(String, Route)>,
    /// How many dungeon runs each bot plays; 0: again and again.
    pub dungeon_runs: u32,
    /// The mutation difficulty of each bot's dungeon runs; 0: normal runs.
    pub dungeon_difficulty: u8,
    /// Whether each group leaves its dungeon runs by a vote.
    pub dungeon_vote: bool,
    /// The quest guide of each level and the objective ids each bot plays, when the fleet plays quests; no ids:
    /// each bot picks its quests itself.
    pub quests: Option<(Arc<LevelGuides>, Vec<String>)>,
    /// Whether those ids are the story of a quest kind, played in story order
    /// ([`Quester::in_story_order`]); else a list, played in its order.
    pub story_order: bool,
    /// The way finder of the fleet, when it plays quests.
    pub ways: Option<WayFinder>,
    /// The device of the course's recipes.
    pub device: InputDevice,
    /// The head of the inputs: the head of the first retail input of the course's first recipe.
    pub head: InputHead,
    /// What each bot does after its course.
    pub then: Option<Then>,
    /// Where each bot is set before its course ([`crate::setup::teleport_line`]).
    pub start_at: Option<[f32; 3]>,
    /// The character level each bot gets before its course ([`crate::build::level_line`]).
    pub start_level: Option<u32>,
    /// The quests whose requirement each bot gets met before its course
    /// ([`crate::setup::unlock_line`]).
    pub unlock_quests: Vec<String>,
    /// The objectives each bot gets open before its course ([`crate::setup::quest_line`]).
    pub open_quests: Vec<String>,
    /// Whether each bot with a build gets the top gear once it wears its build
    /// ([`crate::build::gear_up_line`]).
    pub top_gear: bool,
    /// The items each bot gets before its course ([`crate::build::give_line`]).
    pub give_items: Vec<String>,
    /// Each seat's build, when the fleet has a build table.
    pub builds: Vec<Build>,
    /// The table the bots know their items by ([`Wardrobe`]).
    pub items: Option<Arc<PlayerBuilds>>,
    /// What their blunderbusses hit.
    pub hit_volumes: Option<Arc<HitVolumes>>,
    /// The territories they report as they go into and out of them.
    pub territory_plots: Option<Arc<TerritoryPlots>>,
    /// The seed of the bots' builds and fights: seat `n` uses `seed + n`.
    pub seed: u64,
}

impl Kit {
    /// Reads the recipes of `recipes_dir` and their retail messages and head from `captures`.
    ///
    /// # Errors
    ///
    /// Returns the reason when a recipe does not read, a course recipe is missing, not built
    /// or of another device than the first one, a hunt has no built recipe of its goals' action
    /// for that device, no respawn recipe is built for that device, or a retail message does not
    /// read.
    pub fn load(
        recipes_dir: &Path,
        captures: &Path,
        course: Vec<String>,
        partner_course: Vec<String>,
        then: Option<Then>,
    ) -> Result<Self, String> {
        let recipes = read_recipes(recipes_dir).map_err(|error| error.to_string())?;
        let mut device = None;
        for name in course.iter().chain(&partner_course) {
            let recipe = recipes
                .iter()
                .find(|recipe| &recipe.name == name)
                .ok_or_else(|| format!("course recipe {name}: no recipe has this name"))?;
            if !recipe.status.plays() {
                return Err(format!("course recipe {name}: not built"));
            }
            if *device.get_or_insert(recipe.device()) != recipe.device() {
                return Err(format!("course recipe {name}: of another device"));
            }
        }
        let (Some(device), Some(first)) = (
            device,
            course
                .first()
                .and_then(|name| recipes.iter().find(|recipe| &recipe.name == name)),
        ) else {
            return Err("the course is empty".to_owned());
        };
        if let Some(Then::Hunt(hunt)) = then
            && built_recipe(&recipes, hunt.goals.action(), device).is_none()
        {
            return Err(format!(
                "hunt: no built recipe of action {} for the course's device",
                hunt.goals.action()
            ));
        }
        if let Some(Then::Hunt(hunt)) = then
            && hunt.goals.action() == LIGHT_ATTACK
        {
            for name in ABILITY_RECIPES {
                let built = recipes.iter().any(|recipe| {
                    recipe.name == name && recipe.status.plays() && recipe.device() == device
                });
                if !built {
                    return Err(format!(
                        "fight: no built recipe {name} for the course's device"
                    ));
                }
            }
            for action in [HEAVY_ATTACK, BLOCK, DODGE, WEAPON_SWAP] {
                if built_recipe(&recipes, action, device).is_none() {
                    return Err(format!(
                        "fight: no built recipe of action {action} for the course's device"
                    ));
                }
            }
        }
        if built_recipe(&recipes, RESPAWN, device).is_none() {
            return Err(format!(
                "no built recipe of action {RESPAWN} for the course's device"
            ));
        }
        let head = retail_head(first, captures)?;
        let sends = PreparedSends::prepare(&recipes, captures)?;
        Ok(Self {
            recipes,
            sends,
            course,
            partner_course,
            pairs: Pairs::default(),
            meetings: Arc::default(),
            posts: Posts::default(),
            device,
            head,
            then,
            start_at: None,
            start_level: None,
            unlock_quests: Vec::new(),
            open_quests: Vec::new(),
            top_gear: false,
            give_items: Vec::new(),
            builds: Vec::new(),
            items: None,
            hit_volumes: None,
            territory_plots: None,
            seed: 0,
            skip_tutorial: false,
            tour: false,
            visits: Vec::new(),
            matches: Vec::new(),
            together: false,
            outings: Outings::default(),
            war: None,
            dungeon: None,
            dungeon_runs: 1,
            dungeon_difficulty: 0,
            dungeon_vote: false,
            quests: None,
            story_order: false,
            ways: None,
        })
    }

    /// This kit with groups of `size` bots: the first bot of each group plays `course`, the
    /// others `partner_course`.
    #[must_use]
    pub fn with_group_size(mut self, size: usize) -> Self {
        self.pairs = Pairs::new(size);
        self
    }

    /// This kit of a fleet of `bots` bots, which find each other on one board.
    #[must_use]
    pub fn with_fleet(mut self, bots: usize) -> Self {
        self.meetings = Arc::new(Meetings::new(bots));
        self
    }

    /// This kit with groups that leave their dungeon runs by a vote, or that play them.
    #[must_use]
    pub const fn with_dungeon_vote(mut self, votes: bool) -> Self {
        self.dungeon_vote = votes;
        self
    }

    /// This kit with `runs` dungeon runs (0: again and again) of the game mode `game_mode_id`
    /// for each bot, along its route from the dungeon script file `scripts` and the retail walk
    /// of the capture ledger `walk_ledger` ([`Route::read`]).
    ///
    /// # Errors
    ///
    /// Returns the reason when the bots hunt no dungeon goals after their course, a recipe of
    /// the way in or out is not built for the course's device, or the route does not read.
    pub fn with_dungeon(
        mut self,
        game_mode_id: &str,
        scripts: &Path,
        walk_ledger: &Path,
        runs: u32,
        difficulty: u8,
    ) -> Result<Self, String> {
        if !matches!(self.then, Some(Then::Hunt(hunt)) if hunt.goals == GoalSource::Dungeon) {
            return Err("a dungeon run needs goals = \"dungeon\"".to_owned());
        }
        for action in [
            DUNGEON_ASK,
            DUNGEON_ACTIVATE,
            DUNGEON_TELEPORT,
            DUNGEON_LEAVE,
        ] {
            if built_recipe(&self.recipes, action, self.device).is_none() {
                return Err(format!(
                    "a dungeon run needs a built {action} recipe for the course's device"
                ));
            }
        }
        let route = Route::read(scripts, game_mode_id, walk_ledger)?;
        self.dungeon = Some((game_mode_id.to_owned(), route));
        self.dungeon_runs = runs;
        self.dungeon_difficulty = difficulty;
        Ok(self)
    }

    /// This kit with quests for each bot: those `pick` takes from the quest guides
    /// ([`nw_formats::quest_guide::QuestGuide`]) of the content's levels folder `path`.
    ///
    /// # Errors
    ///
    /// Returns the reason when the bots hunt no enemies after their course (a quest's fight is
    /// that hunt; a dungeon run opens its gates with the guide), a talk recipe is not built for the course's device, the guide does not read,
    /// or the pick names no objective.
    pub fn with_quests(mut self, path: &Path, pick: &QuestPick) -> Result<Self, String> {
        let fights = matches!(
            self.then,
            Some(Then::Hunt(hunt)) if [GoalSource::Enemies, GoalSource::Dungeon].contains(&hunt.goals)
        );
        if !fights {
            return Err("quests need goals = \"enemies\" or \"dungeon\"".to_owned());
        }
        for name in [TALK_RECIPE, TOPIC_RECIPE] {
            let built = self.recipes.iter().any(|recipe| {
                recipe.name == name && recipe.status.plays() && recipe.device() == self.device
            });
            if !built {
                return Err(format!(
                    "quests need the built recipe {name} for the course's device"
                ));
            }
        }
        let guides = LevelGuides::of_folder(path)?;
        let list = match pick {
            QuestPick::List(ids) => ids.clone(),
            QuestPick::Kind(kind) => guides
                .get(OPEN_WORLD_LEVEL.folder)
                .map(|guide| Quester::list_of_kind(&guide, kind))
                .unwrap_or_default(),
            QuestPick::Own => Vec::new(),
        };
        if list.is_empty() && *pick != QuestPick::Own {
            return Err(format!(
                "{}: the quest pick names no objective",
                path.display()
            ));
        }
        self.ways = Some(WayFinder::of_levels(path.to_path_buf())?);
        self.quests = Some((Arc::new(guides), list));
        self.story_order = matches!(pick, QuestPick::Kind(_));
        Ok(self)
    }

    /// This kit with each bot set at `at` before its course.
    #[must_use]
    pub const fn with_start(mut self, at: Option<[f32; 3]>) -> Self {
        self.start_at = at;
        self
    }

    /// This kit with each bot set at character level `level` before its course.
    #[must_use]
    pub const fn with_start_level(mut self, level: Option<u32>) -> Self {
        self.start_level = level;
        self
    }

    /// This kit with the requirement of each quest of `unlock_quests` met on each bot before its
    /// course.
    #[must_use]
    pub fn with_unlocked_quests(mut self, unlock_quests: Vec<String>) -> Self {
        self.unlock_quests = unlock_quests;
        self
    }

    /// This kit with the top gear on each bot with a build once it wears it (`top_gear`).
    #[must_use]
    pub const fn with_top_gear(mut self, top_gear: bool) -> Self {
        self.top_gear = top_gear;
        self
    }

    /// This kit with the objectives `open_quests` open on each bot before its course.
    #[must_use]
    pub fn with_open_quests(mut self, open_quests: Vec<String>) -> Self {
        self.open_quests = open_quests;
        self
    }

    /// This kit with one of each item `give_items` given to each bot before its course.
    #[must_use]
    pub fn with_given_items(mut self, give_items: Vec<String>) -> Self {
        self.give_items = give_items;
        self
    }

    /// The setup of a bot with `build`: the start teleport, then the start level, the build's
    /// lines, the given items, the unlocked quests and the open quests; `None` with none of
    /// them.
    fn setup(&self, build: Option<&Build>) -> Option<Setup> {
        let lines: Vec<_> = self
            .start_at
            .map(teleport_line)
            .into_iter()
            .chain(self.start_level.map(level_line))
            .chain(build.map(Build::setup_lines).into_iter().flatten())
            .chain(self.give_items.iter().map(|item| {
                let index = self
                    .items
                    .as_ref()
                    .and_then(|table| table.item_indexes.get(item));
                give_line(item, index.copied())
            }))
            .chain(self.unlock_quests.iter().map(|quest| {
                let guide = self
                    .quests
                    .as_ref()
                    .and_then(|(guides, _)| guides.get(OPEN_WORLD_LEVEL.folder));
                unlock_line(quest, guide.as_deref())
            }))
            .chain(
                self.open_quests
                    .iter()
                    .map(|objective| quest_line(objective)),
            )
            .collect();
        (!lines.is_empty()).then(|| Setup::new(lines))
    }

    /// The top gear step of a bot with `build`, after it wears the build: `!gearup` puts on
    /// the best item of each worn kind, so the build's items must be on first; `None` without
    /// a build or without [`Self::top_gear`].
    fn top_gear(&self, build: Option<&Build>) -> Option<Setup> {
        (self.top_gear && build.is_some()).then(|| Setup::new(vec![gear_up_line()]))
    }

    /// This kit with the player build table of the file `path`: each bot wears what is better
    /// and spends its points by it ([`Wardrobe`]). With [`BuildSource::Given`] each of `bots`
    /// seats also gets a build picked from it; seat `n` picks with the seed `seed + n`.
    ///
    /// # Errors
    ///
    /// Returns the reason when the file does not read as a build table or a seat's build cannot
    /// be picked from it.
    pub fn with_builds(
        mut self,
        path: &Path,
        how: BuildSource,
        seed: u64,
        bots: usize,
    ) -> Result<Self, String> {
        for action in [
            EQUIP_ITEM,
            SPEND_WEAPON_POINTS,
            SPEND_ATTRIBUTES,
            USE_CONSUMABLE,
        ] {
            if built_recipe(&self.recipes, action, self.device).is_none() {
                return Err(format!("a bot with a build needs a built {action} recipe"));
            }
        }
        let table: PlayerBuilds = read_table(path)?;
        self.seed = seed;
        self.builds = match how {
            BuildSource::Grown => Vec::new(),
            BuildSource::Given => (0..bots)
                .map(|seat| {
                    let seat = u64::try_from(seat).unwrap_or(u64::MAX);
                    Build::pick(&table, seed.wrapping_add(seat))
                        .map_err(|error| format!("{}: {error}", path.display()))
                })
                .collect::<Result<_, _>>()?,
        };
        self.items = Some(Arc::new(table));
        Ok(self)
    }

    /// This kit with the hit volumes of the file `path`.
    ///
    /// # Errors
    ///
    /// Returns the reason when the file does not read.
    pub fn with_hit_volumes(mut self, path: &Path) -> Result<Self, String> {
        self.hit_volumes = Some(Arc::new(read_table(path)?));
        Ok(self)
    }

    /// This kit with the territories of the file `path`.
    ///
    /// # Errors
    ///
    /// Returns the reason when the file does not read.
    pub fn with_territory_plots(mut self, path: &Path) -> Result<Self, String> {
        self.territory_plots = Some(Arc::new(read_table(path)?));
        Ok(self)
    }

    /// This kit whose bots leave the tutorial at once when `skips` says so.
    #[must_use]
    pub const fn with_tutorial_skip(mut self, skips: bool) -> Self {
        self.skip_tutorial = skips;
        self
    }

    /// This kit whose bots do the tour when `tour` says so.
    #[must_use]
    pub const fn with_tour(mut self, tour: bool) -> Self {
        self.tour = tour;
        self
    }

    /// This kit whose bots play with their partner when `together` says so, after
    /// [`Kit::with_group_size`].
    ///
    /// # Errors
    ///
    /// Returns the reason when the groups are no pairs.
    pub fn with_duet(mut self, together: bool) -> Result<Self, String> {
        if together && self.pairs.size() != PAIR_SIZE {
            return Err(format!(
                "a bot that plays with its partner needs a group_size of {PAIR_SIZE}"
            ));
        }
        self.together = together;
        Ok(self)
    }

    /// This kit with the matches `matches`, the expeditions and trials `visits`, the
    /// `outings` and the war `war` for each bot.
    #[must_use]
    pub fn with_games(
        mut self,
        matches: Vec<MatchKind>,
        visits: Vec<String>,
        outings: Outings,
        war: Option<WarConfig>,
    ) -> Self {
        self.matches = matches;
        self.visits = visits;
        self.outings = outings;
        self.war = war;
        self
    }

    /// The games of bot `seat`, in order.
    fn games(&self, seat: usize) -> Vec<Game> {
        let group_size = if self.partner_course.is_empty() {
            ALONE
        } else {
            self.pairs.size()
        };
        let leads = self.pairs.leads(seat);
        let matches = self
            .matches
            .iter()
            .map(|kind| Game::Match(Match::new(*kind, group_size)));
        let war = self.war.map(|war| {
            let attacks = (war.side == WarSide::Attacker) == (leads || war.one_side);
            let side = if attacks {
                SIDE_ATTACKER
            } else {
                SIDE_DEFENDER
            };
            Game::War(War::new(war.territory, side))
        });
        let visits = self
            .visits
            .iter()
            .map(|mode| Game::Visit(Visit::new(mode, group_size)));
        let Outings {
            world_events,
            elite_chests,
        } = self.outings;
        let events = (world_events > 0).then(|| Game::Events(Events::new(world_events)));
        let chests = (elite_chests > 0).then(|| Game::Chests(ChestRun::new(elite_chests)));
        let duet = self
            .together
            .then(|| Game::Duet(Box::new(Duet::new(leads))));
        duet.into_iter()
            .chain(matches)
            .chain(visits)
            .chain(events)
            .chain(chests)
            .chain(war)
            .collect()
    }

    /// Bot `seat` of this kit: a group member plays the partner course, when one is given.
    pub fn bot(self: &Arc<Self>, seat: usize) -> LightBot {
        let course = if self.pairs.leads(seat) || self.partner_course.is_empty() {
            &self.course
        } else {
            &self.partner_course
        };
        let mut brain = Brain::with_course(course.iter().cloned());
        if let Some(then) = self.then {
            brain.then(then);
        }
        let seat_seed = self
            .seed
            .wrapping_add(u64::try_from(seat).unwrap_or(u64::MAX));
        brain.fight_with(seat_seed);
        if let Some(volumes) = &self.hit_volumes {
            brain.shoot_at(Arc::clone(volumes));
        }
        if let Some(table) = &self.items {
            brain.keep(Wardrobe::new(Arc::clone(table), seat_seed));
        }
        if let Some((guides, list)) = &self.quests
            && let Some(guide) = guides.first()
        {
            let quester = Quester::new(guide, list.clone(), seat_seed)
                .in_levels(Arc::clone(guides))
                .in_fleet(
                    Arc::clone(&self.meetings),
                    seat,
                    self.territory_plots.as_ref().map(Arc::clone),
                );
            let quester = if self.skip_tutorial {
                quester.out_of_the_tutorial()
            } else {
                quester
            };
            let quester = if self.story_order {
                quester.in_story_order()
            } else {
                quester
            };
            let quester = if self.tour {
                quester.on_tour(self.items.clone())
            } else {
                quester
            };
            brain.quest(if list.is_empty() {
                quester.on_its_own()
            } else {
                quester
            });
        }
        if let Some(finder) = &self.ways {
            brain.find_ways(finder.clone(), seat_seed);
        }
        if let Some((game_mode, route)) = &self.dungeon {
            let run = Run::new(game_mode, self.pairs.size(), route.clone())
                .times(self.dungeon_runs)
                .mutated(self.dungeon_difficulty);
            brain.run(if self.dungeon_vote {
                run.left_by_vote(self.pairs.leads(seat))
            } else {
                run
            });
        }
        brain.play_games(self.games(seat));
        let build = self.builds.get(seat).cloned();
        LightBot {
            kit: Arc::clone(self),
            setup: self.setup(build.as_ref()),
            dress: build.as_ref().map(Dress::new),
            top_gear: self.top_gear(build.as_ref()),
            build,
            seat,
            body: Body::new(self.device, self.head.clone()),
            brain,
            judge: Judge::default(),
            sight: Sight::default(),
            hang: Hang::default(),
            areas: self
                .quests
                .as_ref()
                .map(|(guides, _)| Areas::new(Arc::clone(guides), seat_seed))
                .unwrap_or_default(),
            territories: self
                .territory_plots
                .as_ref()
                .map(|table| Territories::new(Arc::clone(table)))
                .unwrap_or_default(),
            connected_ms: 0,
            now_ms: 0,
            kept: None,
        }
    }
}

/// One light bot.
#[derive(Debug)]
pub struct LightBot {
    kit: Arc<Kit>,
    build: Option<Build>,
    setup: Option<Setup>,
    dress: Option<Dress>,
    /// The top gear line, once the bot wears its build ([`Kit::top_gear`]).
    top_gear: Option<Setup>,
    seat: usize,
    body: Body,
    brain: Brain,
    judge: Judge,
    sight: Sight,
    hang: Hang,
    /// The trigger areas it walks into and reports.
    areas: Areas,
    /// The territories it goes into and out of and reports.
    territories: Territories,
    /// The bot's time at the start of this connection and at its last tick, ms: the clock goes
    /// on over a new login, for the waits of the bot do.
    connected_ms: u64,
    now_ms: u64,
    /// What the character had when the last connection ended, until it is back in the game.
    kept: Option<Played>,
}

/// What one bot did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BotReport {
    /// Why the bot stopped early.
    pub error: Option<String>,
    /// Whether the server accepted the registration.
    pub registered: bool,
    /// Whether the server closed the connection.
    pub closed_by_server: bool,
    /// Whether the bot entered the game.
    pub in_game: bool,
    /// Inputs sent.
    pub frames_sent: u64,
    /// Recipes played, in order.
    pub played: Vec<String>,
    /// Whether the course was played and the walk arrived.
    pub done: bool,
    /// Whether the bot was dead at the end.
    pub dead: bool,
    /// How many times the bot asked to respawn and lived again.
    pub respawns: u32,
    /// The bot's build, as one line ([`Build::summary`]).
    pub build: Option<String>,
    /// The setup line the sim did not carry out, with its answer.
    pub setup_refused: Option<String>,
    /// The level the setup waited in before the open world ([`Setup::wait_line`]).
    pub setup_waited: Option<String>,
    /// The build step task the bot could not carry out, and why.
    pub dress_refused: Option<String>,
    /// How far it is with each stop of its tour.
    pub tour: Vec<String>,
    /// How each of its matches and wars went.
    pub games: Vec<String>,
    /// Where each of its dungeon runs stands ([`Run::lines`]).
    pub dungeon: Vec<String>,
    /// Why each of its connections ended before it logged in again, in order.
    pub reconnects: Vec<String>,
    /// How each of its quests ended ([`Quester::lines`]).
    pub quests: Vec<String>,
    /// What it decided and when ([`crate::diary`]).
    pub diary: Vec<String>,
    /// The results of its actions ([`Judge::lines`]).
    pub verdicts: Vec<String>,
    /// What the bot saw of the other bots ([`crate::sight`]).
    pub sight: Vec<String>,
    /// The trigger areas and the territories it reported ([`Areas::lines`],
    /// [`Territories::lines`]).
    pub areas: Vec<String>,
    /// Where its walks and the way map did not agree ([`crate::ways::Way::leads`]).
    pub ways: Vec<String>,
    /// Each try to get a body that hung free ([`Hang::tries`]).
    pub hang_tries: Vec<String>,
    /// What play brought the character ([`crate::growth`]).
    pub growth: Vec<String>,
}

impl LightBot {
    /// Holds what the bot played, and what it had before a new login once it is in the game,
    /// against its states at `now_ms`.
    fn judge_played(&mut self, now_ms: u64) {
        let back = self.kept.take_if(|_| self.body.world().in_game());
        self.judge.look(
            back.into_iter().chain(self.body.take_played()),
            self.body.world(),
            now_ms,
        );
    }
}

impl FleetBot for LightBot {
    type Report = BotReport;
    type Error = BodyError;

    fn admitted(&mut self, character: Option<&str>) {
        if let Some(character) = character {
            self.kit.pairs.admit(self.seat, character.to_owned());
            self.body.world_mut().play_as(character.to_owned());
        }
    }

    fn wants_store(&self) -> bool {
        self.kit.tour
    }

    fn read_store(&mut self, store: Result<Catalog, String>) {
        self.body.world_mut().read_store(store);
    }

    fn tick(
        &mut self,
        client: &mut RepClient,
        outcome: &mut RepOutcome,
        since: Duration,
    ) -> Result<(), BodyError> {
        for received in outcome.messages.drain(..) {
            self.body.receive(client, &received)?;
        }
        let since_ms = u64::try_from(since.as_millis()).unwrap_or(u64::MAX);
        let now_ms = self.connected_ms.saturating_add(since_ms);
        self.now_ms = now_ms;
        let world = self.body.world();
        if let Some(why) = self.hang.look(world.own_state(), world.messages(), now_ms) {
            return Err(BodyError::Hangs(why.to_owned()));
        }
        if let Some(recovery) = self.hang.take_due()
            && let Some(place) = self.body.world().own_place()
        {
            self.brain
                .recover(recovery, [place.x, place.y, place.z()], now_ms);
        }
        if self.body.world().in_game() {
            for area in self.areas.look(self.body.world(), now_ms) {
                self.body.report_area(client, &area)?;
            }
            for call in self.territories.look(self.body.world(), now_ms) {
                report(client, &call)?;
            }
        }
        // The course starts once the setup is done: no game master line in a measured part. While
        // the setup waits for the open world, the bot plays on to it (the tutorial skip).
        let setup_waits = match self.setup.as_mut().filter(|setup| !setup.done()) {
            Some(setup) => {
                setup.step(&mut self.body, client, now_ms)?;
                if !setup.waits_for_the_level() {
                    return self.body.tick(client, now_ms);
                }
                true
            }
            None => false,
        };
        // Then the bot wears its gear and spends its points, as a player does on its screens.
        // each equip is judged at once: the top gear after it takes it off again (live
        // 2026-12-31 19:59:39 to 41: 8 equips done, judged after the `!gearup` of 19:59:43)
        if !setup_waits && let Some(dress) = self.dress.as_mut().filter(|dress| !dress.done()) {
            dress.step(&mut self.body, &self.kit.recipes, &self.kit.sends, now_ms)?;
            self.judge_played(now_ms);
            return self.body.tick(client, now_ms);
        }
        // the top gear only once the build is worn: the line upgrades what is on
        if !setup_waits && let Some(top_gear) = self.top_gear.as_mut().filter(|top| !top.done()) {
            top_gear.step(&mut self.body, client, now_ms)?;
            self.judge_played(now_ms);
            return self.body.tick(client, now_ms);
        }
        self.brain.think(
            &mut self.body,
            &self.kit.recipes,
            &self.kit.sends,
            self.kit
                .pairs
                .partner(self.seat, self.brain.partner_calls()),
            now_ms,
        )?;
        if let Some(post) = self.brain.post(self.body.world()) {
            self.kit.pairs.post(self.seat, post);
        }
        self.sight.look(&self.kit.posts, self.body.world(), now_ms);
        self.judge_played(now_ms);
        self.body.tick(client, now_ms)
    }

    fn reconnecting(&mut self, why: &str) {
        self.connected_ms = self.now_ms;
        self.sight.leave(&self.kit.posts, self.body.world());
        if self.body.world().in_game() {
            self.kept = Some(Played::login_again(self.body.world()));
        }
        self.body = Body::new(self.kit.device, self.kit.head.clone());
        self.judge.cut();
        self.areas.leave();
        self.territories.leave();
        self.brain.reconnecting(why);
    }

    fn stopped(&self) -> bool {
        self.hang.why().is_some()
    }

    fn report(mut self, outcome: &RepOutcome) -> BotReport {
        self.sight.leave(&self.kit.posts, self.body.world());
        BotReport {
            error: self.hang.why().map(str::to_owned),
            registered: outcome.status == Some(REGISTERED),
            closed_by_server: outcome.closed_by_server,
            in_game: self.body.world().in_game(),
            frames_sent: self.body.frames_sent(),
            played: self.brain.played().to_vec(),
            done: self.brain.done(),
            dead: self.body.world().own_dead() == Some(true),
            respawns: self.brain.respawns(),
            build: self.build.as_ref().map(Build::summary),
            setup_waited: self.setup.as_ref().and_then(Setup::wait_line),
            setup_refused: self
                .setup
                .iter()
                .chain(&self.top_gear)
                .find_map(Setup::refusal)
                .map(|refusal| format!("{}: {}", refusal.line, refusal.answer)),
            dress_refused: self
                .dress
                .as_ref()
                .and_then(Dress::refusal)
                .map(|refusal| format!("{}: {}", refusal.line, refusal.answer)),
            tour: self
                .brain
                .quests()
                .map(Quester::tour_lines)
                .unwrap_or_default(),
            games: self.brain.games().iter().map(Game::line).collect(),
            dungeon: {
                let mut lines = self.brain.dungeon().map(Run::lines).unwrap_or_default();
                lines.extend(self.brain.chest_lines());
                lines
            },
            reconnects: self.brain.reconnects().to_vec(),
            quests: self
                .brain
                .quests()
                .map(|quester| {
                    let mut lines = quester.lines().to_vec();
                    lines.extend(quester.gates().leads().map(str::to_owned));
                    lines.extend(quester.errand_lines());
                    lines.extend(quester.in_hand());
                    lines
                })
                .unwrap_or_default(),
            diary: self
                .brain
                .quests()
                .map(|quester| quester.diary().lines().map(str::to_owned).collect())
                .unwrap_or_default(),
            verdicts: self.judge.lines(),
            sight: self.sight.lines(),
            areas: {
                let lines = self.areas.lines().chain(self.territories.lines());
                lines.map(str::to_owned).collect()
            },
            ways: self.brain.way_leads(),
            hang_tries: self.hang.tries().to_vec(),
            growth: {
                let masteries: Vec<&str> = self
                    .kit
                    .items
                    .iter()
                    .flat_map(|table| &table.weapons)
                    .map(|mastery| mastery.pool.as_str())
                    .collect();
                self.body.world().growth().lines(&masteries)
            },
        }
    }

    fn failed(error: String) -> BotReport {
        BotReport {
            error: Some(error),
            ..BotReport::default()
        }
    }
}
