// SPDX-License-Identifier: AGPL-3.0-or-later
//! The setup of a bot with a build, before its measured part (plan hard rule 5): it says the
//! game master lines of its build ([`crate::build::Build::setup_lines`]) in area chat, one at a
//! time, each after the sim answered the one before with [`DONE`] (or with the head of its own
//! answer, [`SetupLine::answer`]). The course starts once every line is done. A line that gets
//! no such answer in [`ANSWER_TIMEOUT_MS`] is refused, with the last
//! other system line the bot got as its answer, and the bot plays no course. A line that gives
//! an item the character already owns (in its bag or worn) is left out: a character that plays
//! again keeps its items, and a copy for each run fills its bag past the weight that roots it
//! (`IfEncumbered immobilized`: no attack starts). The bot's account
//! needs the game master rank (`mists-admin grant-rank <account> game_master`).
//!
//! Every line waits until the bot is in the open world ([`START_LEVEL`]), where the start place
//! and the quests of the setup are: a new character comes into the tutorial, where the sim
//! refuses an open-world place as off the level. While the setup waits, the bot plays on (the
//! tutorial skip or the tutorial) and the setup keeps the level it waited in for the report.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};

use nw_formats::objectstream::lowercase_crc32;
use nw_formats::quest_guide::QuestGuide;
use nw_messages::level_info::OPEN_WORLD_LEVEL;
use nw_protocol::gm_text::{DONE, unlock_head};
use nw_rep_client::rep::RepClient;

use crate::body::{Body, BodyError};
use crate::pick::requirement_met;
use crate::world::World;

/// Time from the bot's entry into the game to its first line, ms: the sim has the player by
/// then (as the chat check of the old bot waits).
pub const FIRST_LINE_DELAY_MS: u64 = 2_000;
/// Time a line waits for its answer, ms.
pub const ANSWER_TIMEOUT_MS: u64 = 10_000;
/// The answer of a refused line that got no other system line.
pub const NO_ANSWER: &str = "no answer";

/// The level whose places, quests and items the setup lines name: the open world.
pub const START_LEVEL: &str = OPEN_WORLD_LEVEL.folder;

/// The game master teleport command (`!tp <x> <y> <z>`).
const TELEPORT_COMMAND: &str = "!tp";
/// The game master command that gives a quest (`!quest <objective id>`).
const QUEST_COMMAND: &str = "!quest";
/// The game master command that meets a quest's requirement (`!unlock <quest id>`).
const UNLOCK_COMMAND: &str = "!unlock";

/// The setup line that sets the bot at `at` (east, north, height, m).
#[must_use]
pub fn teleport_line(at: [f32; 3]) -> SetupLine {
    let [x, y, z] = at;
    SetupLine::new(format!("{TELEPORT_COMMAND} {x} {y} {z}"), None)
}

/// The setup line that gives the bot the objective `objective` open, for a test start; a
/// character that has the objective already is left out (the sim refuses a quest it runs).
#[must_use]
pub fn quest_line(objective: &str) -> SetupLine {
    SetupLine::new(
        format!("{QUEST_COMMAND} {objective}"),
        Some(Held::Objective(lowercase_crc32(objective))),
    )
}

/// The setup line that meets the requirement of quest `quest` (its `RequiredAchievementId`: the
/// sim ends each quest before it and sets its achievements, with their rewards), done by the
/// answer of its own id ([`unlock_head`]); a character that meets the requirement by the
/// achievements of `guide` is left out. A quest that `guide` does not know or that has no
/// requirement: the bot cannot tell, and the line always goes out.
#[must_use]
pub fn unlock_line(quest: &str, guide: Option<&QuestGuide>) -> SetupLine {
    let held = guide.and_then(|guide| {
        let expression = guide.objective(quest)?.required_achievement.clone()?;
        Some(Held::Requirement(Requirement::new(expression, guide)))
    });
    SetupLine {
        answer: Some(unlock_head(quest)),
        ..SetupLine::new(format!("{UNLOCK_COMMAND} {quest}"), held)
    }
}

/// A game master line of a setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupLine {
    /// The line.
    pub text: String,
    /// What the character has when the line is needless; `None`: the line always goes out.
    pub held: Option<Held>,
    /// The head of the answer that the line was carried out; `None`: [`DONE`].
    pub answer: Option<String>,
}

impl SetupLine {
    /// The line `text`, needless with `held` and done by [`DONE`].
    #[must_use]
    pub const fn new(text: String, held: Option<Held>) -> Self {
        Self {
            text,
            held,
            answer: None,
        }
    }
}

/// A quest requirement (a `RequiredAchievementId` expression) with the bit of each achievement
/// it names that the quest guide knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    expression: String,
    bits: BTreeMap<String, u32>,
}

impl Requirement {
    /// `expression` with the bits of its achievements in `guide`.
    fn new(expression: String, guide: &QuestGuide) -> Self {
        let named = RefCell::new(Vec::new());
        // the reading names every id of the expression: it does not stop at a known answer
        requirement_met(&expression, &|id| {
            named.borrow_mut().push(id.to_lowercase());
            false
        });
        let bits = named
            .into_inner()
            .into_iter()
            .filter_map(|id| Some((guide.achievement(&id)?, id)))
            .map(|(bit, id)| (id, bit))
            .collect();
        Self { expression, bits }
    }

    /// Whether the achievements of `world` meet it; an achievement with no bit is not held.
    fn met(&self, world: &World) -> bool {
        requirement_met(&self.expression, &|id| {
            self.bits
                .get(&id.to_lowercase())
                .is_some_and(|bit| world.has_achievement(*bit))
        })
    }
}

/// What a character has that makes a setup line needless.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// The item of this client item index, in the bag or worn: the line gives it.
    Item(u32),
    /// The objective of this CRC-32 of the lowercase id, in the journal: the line opens it.
    Objective(u32),
    /// This character level or a higher one: the line sets it.
    Level(u32),
    /// This quest requirement met: the line meets it.
    Requirement(Requirement),
}

/// Whether the character of `world` has `held`: its line is needless.
fn holds(world: &World, held: &Held) -> bool {
    match held {
        Held::Item(item) => world.owns(*item),
        Held::Objective(objective) => world
            .own_objectives()
            .iter()
            .any(|record| record.objective == *objective),
        Held::Level(level) => world.level() >= *level,
        Held::Requirement(requirement) => requirement.met(world),
    }
}

/// A setup line the sim did not carry out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The line.
    pub line: String,
    /// The last system line that came while it waited, or [`NO_ANSWER`].
    pub answer: String,
}

/// A line that waits for its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Waiting {
    line: String,
    said_ms: u64,
    other: Option<String>,
    /// The head of the answer that it was carried out; `None`: [`DONE`].
    answer: Option<String>,
}

impl Waiting {
    /// Whether system line `line` says it was carried out.
    fn done_by(&self, line: &str) -> bool {
        self.answer
            .as_deref()
            .map_or(line == DONE, |head| line.starts_with(head))
    }
}

/// One bot's setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setup {
    lines: VecDeque<SetupLine>,
    in_game_ms: Option<u64>,
    waiting: Option<Waiting>,
    refusal: Option<Refusal>,
    /// Whether the bot is in the game in another level than [`START_LEVEL`] now.
    away: bool,
    /// The first level the setup waited in, for the report.
    waited_in: Option<String>,
}

impl Setup {
    /// A setup that says `lines` in order.
    #[must_use]
    pub fn new(lines: Vec<SetupLine>) -> Self {
        Self {
            lines: lines.into(),
            in_game_ms: None,
            waiting: None,
            refusal: None,
            away: false,
            waited_in: None,
        }
    }

    /// Whether the setup waits for the bot to come into [`START_LEVEL`]: the bot plays on.
    #[must_use]
    pub const fn waits_for_the_level(&self) -> bool {
        self.away
    }

    /// The report line of the wait for [`START_LEVEL`]; `None` when the setup did not wait.
    #[must_use]
    pub fn wait_line(&self) -> Option<String> {
        self.waited_in
            .as_ref()
            .map(|level| format!("waited in {level} until the bot came into {START_LEVEL}"))
    }

    /// Takes the bot's level `level` while it is in the game (`in_game`); returns whether the
    /// lines may go out: the bot is in the game in [`START_LEVEL`].
    fn look(&mut self, in_game: bool, level: Option<&str>) -> bool {
        let in_level = level == Some(START_LEVEL);
        self.away = in_game && !in_level;
        if self.away && self.waited_in.is_none() {
            self.waited_in = Some(level.unwrap_or("a level not known yet").to_owned());
        }
        in_game && in_level
    }

    /// Whether every line was carried out.
    #[must_use]
    pub fn done(&self) -> bool {
        self.lines.is_empty() && self.waiting.is_none() && self.refusal.is_none()
    }

    /// The line the sim did not carry out.
    #[must_use]
    pub const fn refusal(&self) -> Option<&Refusal> {
        self.refusal.as_ref()
    }

    /// Reads the system lines of `body` and says the next line when it is due at `now_ms`.
    ///
    /// # Errors
    ///
    /// Returns [`BodyError`] when the line does not go out.
    pub fn step(
        &mut self,
        body: &mut Body,
        client: &mut RepClient,
        now_ms: u64,
    ) -> Result<(), BodyError> {
        let answers = body.world_mut().take_system_lines();
        let world = body.world();
        let in_game = self.look(world.in_game(), world.level_folder());
        if let Some(line) = self.due(answers, in_game, now_ms, |held| holds(world, held))
            && body.say(client, &line)?
        {
            self.said(line, now_ms);
        }
        Ok(())
    }

    /// Takes the system lines `answers` that came; returns the next line to say when one is due
    /// at `now_ms`, with the client `in_game` or not; a line whose [`Held`] the character
    /// `owns` is left out.
    fn due(
        &mut self,
        answers: Vec<String>,
        in_game: bool,
        now_ms: u64,
        owns: impl Fn(&Held) -> bool,
    ) -> Option<String> {
        if self.refusal.is_some() {
            return None;
        }
        if let Some(waiting) = &mut self.waiting {
            if answers.iter().any(|answer| waiting.done_by(answer)) {
                self.waiting = None;
            } else {
                if let Some(answer) = answers.into_iter().last() {
                    waiting.other = Some(answer);
                }
                if now_ms.saturating_sub(waiting.said_ms) >= ANSWER_TIMEOUT_MS {
                    let waiting = self.waiting.take()?;
                    self.refusal = Some(Refusal {
                        line: waiting.line,
                        answer: waiting.other.unwrap_or_else(|| NO_ANSWER.to_owned()),
                    });
                }
                return None;
            }
        }
        if !in_game {
            return None;
        }
        let in_game_ms = *self.in_game_ms.get_or_insert(now_ms);
        if now_ms < in_game_ms.saturating_add(FIRST_LINE_DELAY_MS) {
            return None;
        }
        while self
            .lines
            .front()
            .is_some_and(|line| line.held.as_ref().is_some_and(&owns))
        {
            self.lines.pop_front();
        }
        self.lines.front().map(|line| line.text.clone())
    }

    /// The line `line` went out at `now_ms`.
    fn said(&mut self, line: String, now_ms: u64) {
        let answer = self.lines.pop_front().and_then(|said| said.answer);
        self.waiting = Some(Waiting {
            line,
            said_ms: now_ms,
            other: None,
            answer,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEVEL: &str = "!level 65";
    const GIVE: &str = "!give Shield_A 1";
    const REFUSED: &str = "No item has this id.";

    const SHIELD: u32 = 77;
    const QUEST: &str = "C10A_Q6_Citadel";

    #[test]
    fn a_start_place_is_one_teleport_line_that_gives_no_item() {
        assert_eq!(
            teleport_line([9914.5, 4820.25, 123.75]),
            SetupLine::new("!tp 9914.5 4820.25 123.75".to_owned(), None)
        );
    }

    #[test]
    fn the_lines_wait_for_the_open_world_and_the_bot_plays_on_meanwhile() {
        const TUTORIAL: &str = nw_messages::level_info::TUTORIAL_LEVEL.folder;
        let mut setup = setup();
        assert!(!setup.look(false, None), "loading");
        assert!(!setup.waits_for_the_level(), "the bot waits for the game");
        assert!(!setup.look(true, Some(TUTORIAL)));
        assert!(
            setup.waits_for_the_level(),
            "in the tutorial the bot plays on"
        );
        assert_eq!(
            setup.due(Vec::new(), false, FIRST_LINE_DELAY_MS, owns_nothing),
            None
        );
        let arrived = 50_000;
        assert!(setup.look(true, Some(START_LEVEL)));
        assert!(!setup.waits_for_the_level());
        assert_eq!(setup.due(Vec::new(), true, arrived, owns_nothing), None);
        assert_eq!(
            setup.due(
                Vec::new(),
                true,
                arrived + FIRST_LINE_DELAY_MS,
                owns_nothing
            ),
            Some(LEVEL.to_owned()),
            "the first line waits from the arrival in the open world"
        );
        assert_eq!(
            setup.wait_line(),
            Some(format!(
                "waited in {TUTORIAL} until the bot came into {START_LEVEL}"
            ))
        );
    }

    #[test]
    fn an_open_quest_is_one_quest_line_that_gives_no_item() {
        assert_eq!(
            quest_line(QUEST),
            SetupLine::new(
                format!("!quest {QUEST}"),
                Some(Held::Objective(lowercase_crc32(QUEST)))
            )
        );
    }

    #[test]
    fn a_quest_the_character_runs_already_is_left_out() {
        let mut setup = Setup::new(vec![quest_line(QUEST), teleport_line([1.0, 2.0, 3.0])]);
        let runs = |held: &Held| *held == Held::Objective(lowercase_crc32(QUEST));
        assert_eq!(setup.due(Vec::new(), true, 0, runs), None);
        assert_eq!(
            setup.due(Vec::new(), true, FIRST_LINE_DELAY_MS, runs),
            Some("!tp 1 2 3".to_owned()),
            "the sim would refuse it: the bot plays the quest from its tasks"
        );
    }

    #[test]
    fn a_level_line_is_left_out_for_a_character_at_that_level_or_over_it() {
        const BOOST: u32 = 17;
        let line = crate::build::level_line(BOOST);
        assert_eq!(line.text, format!("!level {BOOST}"));
        let held = line.held.expect("a level line names its level");
        assert!(!holds(&World::with_progress(BOOST - 1, &[]), &held));
        assert!(holds(&World::with_progress(BOOST, &[]), &held));
        assert!(holds(&World::with_progress(BOOST + 1, &[]), &held));
    }

    const STORY: &str = "99B_MSQ_01";
    const STORY_BEFORE: &str = "99A_MSQ_Done";
    const STORY_BEFORE_BIT: u32 = 12;
    const SIDE_DONE: &str = "Side_Done";
    const SIDE_DONE_BIT: u32 = 30;

    fn story_guide(requirement: Option<&str>) -> QuestGuide {
        QuestGuide {
            objectives: vec![nw_formats::quest_guide::GuideObjective {
                id: STORY.to_owned(),
                required_achievement: requirement.map(str::to_owned),
                ..nw_formats::quest_guide::GuideObjective::default()
            }],
            achievements: [
                (STORY_BEFORE.to_lowercase(), STORY_BEFORE_BIT),
                (SIDE_DONE.to_lowercase(), SIDE_DONE_BIT),
            ]
            .into(),
            ..QuestGuide::default()
        }
    }

    #[test]
    fn an_unlock_line_is_left_out_once_the_quest_s_requirement_is_met() {
        let requirement = format!("{STORY_BEFORE} && ({SIDE_DONE} || Unknown_Done)");
        let guide = story_guide(Some(&requirement));
        let line = unlock_line(STORY, Some(&guide));
        assert_eq!(line.text, format!("!unlock {STORY}"));
        assert_eq!(line.answer, Some(format!("unlock {STORY}:")));
        let held = line.held.expect("the guide knows the requirement");
        assert!(!holds(&World::with_progress(1, &[]), &held));
        assert!(
            !holds(&World::with_progress(1, &[STORY_BEFORE_BIT]), &held),
            "one way of the or is not met"
        );
        assert!(holds(
            &World::with_progress(1, &[STORY_BEFORE_BIT, SIDE_DONE_BIT]),
            &held
        ));
    }

    #[test]
    fn an_unlock_line_the_bot_cannot_tell_always_goes_out() {
        assert_eq!(unlock_line(STORY, None).held, None, "no guide");
        assert_eq!(
            unlock_line(STORY, Some(&story_guide(None))).held,
            None,
            "no requirement"
        );
        assert_eq!(
            unlock_line("Other_Quest", Some(&story_guide(Some(STORY_BEFORE)))).held,
            None,
            "a quest the guide does not know"
        );
    }

    #[test]
    fn an_unlock_line_is_done_by_the_answer_of_its_own_id_only() {
        let mut setup = Setup::new(vec![unlock_line(STORY, None), quest_line(QUEST)]);
        let at = FIRST_LINE_DELAY_MS;
        assert_eq!(setup.due(Vec::new(), true, 0, owns_nothing), None);
        let line = setup.due(Vec::new(), true, at, owns_nothing).expect("due");
        setup.said(line, at);
        let other = format!("unlock {QUEST}: nothing to give");
        assert_eq!(
            setup.due(vec![other, DONE.to_owned()], true, at + 1, owns_nothing),
            None,
            "the answer of another id and a plain done do not count"
        );
        assert_eq!(
            setup.due(
                vec![
                    format!("unlock {STORY}: 2 quests ended, 2 achievements set"),
                    format!("quests: {STORY_BEFORE}"),
                ],
                true,
                at + 2,
                owns_nothing
            ),
            Some(format!("!quest {QUEST}"))
        );
    }

    fn setup() -> Setup {
        Setup::new(vec![
            SetupLine::new(LEVEL.to_owned(), None),
            SetupLine::new(GIVE.to_owned(), Some(Held::Item(SHIELD))),
        ])
    }

    const fn owns_nothing(_: &Held) -> bool {
        false
    }

    #[test]
    fn each_line_waits_for_the_game_then_for_the_answer_of_the_one_before() {
        let mut setup = setup();
        assert_eq!(setup.due(Vec::new(), false, 0, owns_nothing), None);
        assert_eq!(
            setup.due(Vec::new(), true, 100, owns_nothing),
            None,
            "the first delay"
        );
        let at = 100 + FIRST_LINE_DELAY_MS;
        let line = setup.due(Vec::new(), true, at, owns_nothing).expect("due");
        assert_eq!(line, LEVEL);
        setup.said(line, at);
        assert_eq!(
            setup.due(Vec::new(), true, at + 1, owns_nothing),
            None,
            "waits"
        );
        let line = setup
            .due(
                vec!["a notice".to_owned(), DONE.to_owned()],
                true,
                at + 2,
                owns_nothing,
            )
            .expect("the next line");
        assert_eq!(line, GIVE);
        setup.said(line, at + 2);
        assert!(!setup.done());
        assert_eq!(
            setup.due(vec![DONE.to_owned()], true, at + 3, owns_nothing),
            None
        );
        assert!(setup.done());
    }

    #[test]
    fn a_line_with_no_done_in_time_is_refused_with_the_last_answer() {
        let mut setup = setup();
        let at = FIRST_LINE_DELAY_MS;
        assert_eq!(setup.due(Vec::new(), true, 0, owns_nothing), None);
        let line = setup.due(Vec::new(), true, at, owns_nothing).expect("due");
        setup.said(line, at);
        assert_eq!(
            setup.due(vec![REFUSED.to_owned()], true, at + 1, owns_nothing),
            None
        );
        assert_eq!(setup.refusal(), None);
        assert_eq!(
            setup.due(Vec::new(), true, at + ANSWER_TIMEOUT_MS, owns_nothing),
            None
        );
        assert_eq!(
            setup.refusal(),
            Some(&Refusal {
                line: LEVEL.to_owned(),
                answer: REFUSED.to_owned(),
            })
        );
        assert!(!setup.done());
        assert_eq!(
            setup.due(
                vec![DONE.to_owned()],
                true,
                at + ANSWER_TIMEOUT_MS + 1,
                owns_nothing
            ),
            None
        );
    }

    #[test]
    fn a_line_with_no_answer_at_all_says_so() {
        let mut setup = setup();
        setup.said(LEVEL.to_owned(), 0);
        assert_eq!(
            setup.due(Vec::new(), true, ANSWER_TIMEOUT_MS, owns_nothing),
            None
        );
        assert_eq!(
            setup.refusal().map(|refusal| refusal.answer.as_str()),
            Some(NO_ANSWER)
        );
    }

    #[test]
    fn a_line_that_gives_an_owned_item_is_left_out() {
        let mut setup = setup();
        let at = FIRST_LINE_DELAY_MS;
        assert_eq!(setup.due(Vec::new(), true, 0, owns_nothing), None);
        let line = setup.due(Vec::new(), true, at, owns_nothing).expect("due");
        assert_eq!(line, LEVEL, "a line with no item always goes out");
        setup.said(line, at);
        let owns_the_shield = |held: &Held| *held == Held::Item(SHIELD);
        assert_eq!(
            setup.due(vec![DONE.to_owned()], true, at + 1, owns_the_shield),
            None
        );
        assert!(setup.done(), "no second shield");
    }
}
