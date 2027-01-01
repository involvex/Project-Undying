// SPDX-License-Identifier: AGPL-3.0-or-later
//! The groups of a fleet: bots `k * size` to `k * size + size - 1` are one group, and its first
//! bot leads it. A duel pair is a group of two. A duel challenge and a group invite name the
//! partner's character id; each bot gives its own id from its login answer (the game service's
//! token) once it is admitted, and reads its partner's id here. The leader's partner is the
//! member its next call names; a member's partner is its leader.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The group size of a bot that plays alone.
pub const ALONE: usize = 1;
/// Bots in a duel pair, the default group.
pub const PAIR_SIZE: usize = 2;

/// Where a bot stands in its play with its partner ([`crate::duet`]), told to the partner: the
/// part that two players say to each other.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Post {
    /// The stop it plays or waits to begin; each one before it is over.
    pub stop: usize,
    /// The recipes it played in that stop, in order.
    pub played: Vec<&'static str>,
    /// The stops it did not play to their end.
    pub gave_up: BTreeSet<usize>,
    /// Its place, east and north, m.
    pub place: [f32; 2],
    /// Its level.
    pub level: Option<&'static str>,
    /// Its faction.
    pub faction: u8,
}

/// What a bot knows of its partner.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Partner {
    /// Its character id (UUID text), once it was admitted.
    pub character: Option<String>,
    /// Where it stands in the play of the two, once it plays.
    pub post: Option<Post>,
}

/// The character ids of a fleet's bots, by bot number, and the size of its groups.
#[derive(Debug)]
pub struct Pairs {
    size: usize,
    partners: Mutex<BTreeMap<usize, Partner>>,
}

impl Default for Pairs {
    fn default() -> Self {
        Self::new(PAIR_SIZE)
    }
}

impl Pairs {
    /// Groups of `size` bots (at least one).
    pub fn new(size: usize) -> Self {
        Self {
            size: size.max(1),
            partners: Mutex::default(),
        }
    }

    /// Bots in each group.
    pub const fn size(&self) -> usize {
        self.size
    }

    /// The leader of bot `seat`'s group.
    pub const fn leader_of(&self, seat: usize) -> usize {
        seat - seat % self.size
    }

    /// Whether bot `seat` leads its group: it invites, its members answer.
    pub const fn leads(&self, seat: usize) -> bool {
        seat.is_multiple_of(self.size)
    }

    /// The partner of bot `seat` for its call number `call` (0 first): a member's leader, or
    /// the leader's member `call + 1` (its last member once every member was named). `None`
    /// for a group of one.
    pub const fn partner_of(&self, seat: usize, call: usize) -> Option<usize> {
        if self.size == 1 {
            return None;
        }
        if !self.leads(seat) {
            return Some(self.leader_of(seat));
        }
        let member = if call + 2 < self.size {
            call + 1
        } else {
            self.size - 1
        };
        Some(seat + member)
    }

    /// Bot `seat` has the character id `character` (UUID text).
    pub fn admit(&self, seat: usize, character: String) {
        self.with(|partners| partners.entry(seat).or_default().character = Some(character));
    }

    /// Bot `seat` stands at `post` in the play with its partner.
    pub fn post(&self, seat: usize, post: Post) {
        self.with(|partners| partners.entry(seat).or_default().post = Some(post));
    }

    /// What is known of the partner of bot `seat` for its call number `call`: nothing before
    /// the partner was admitted.
    pub fn partner(&self, seat: usize, call: usize) -> Partner {
        self.partner_of(seat, call)
            .and_then(|partner| self.with(|partners| partners.get(&partner).cloned()))
            .unwrap_or_default()
    }

    fn with<T>(&self, read: impl FnOnce(&mut BTreeMap<usize, Partner>) -> T) -> T {
        // A bot that panicked while it held the lock left the map whole: each write is one step.
        let mut partners = self
            .partners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        read(&mut partners)
    }
}

/// How long an ask of [`Meetings`] holds without being asked again: a bot asks at each step of
/// its task, and one that went on to other work stops (our choice: far over a step, far under
/// a walk to a meeting place).
pub const ASK_HOLDS: Duration = Duration::from_secs(30);

/// What a bot looks for in the other bots of its fleet for a quest step that needs other players.
#[derive(Debug, Clone, PartialEq)]
pub enum Need {
    /// A foe to trade kills with, as two players do for a task that counts kills of players.
    Foe {
        /// The place of the task, where the game makes the two foes (a free-for-all area); `None`:
        /// anywhere, as two flagged players of two factions.
        at: Option<[f32; 2]>,
    },
    /// The members of a group into the game mode `mode` (`GameModeID`), of `capacity` players at
    /// most.
    Group {
        /// The `GameModeID`.
        mode: String,
        /// `TeamCapacity`.
        capacity: usize,
    },
}

/// One bot's ask on the board.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    /// What it looks for.
    pub need: Need,
    /// Its character id (UUID text).
    pub character: String,
    /// Its faction; 0: none.
    pub faction: u8,
    /// Its place, east and north, m.
    pub place: [f32; 2],
    /// How many deaths of its character the server told ([`crate::world::World::own_deaths`]).
    pub deaths: u32,
    /// Whether it is in the place its need names; a need with no place is always there.
    pub arrived: bool,
}

impl Ask {
    /// Whether this ask and `other` make two foes: the same place of the game, or two
    /// factions anywhere.
    fn foes(&self, other: &Self) -> bool {
        match (&self.need, &other.need) {
            (Need::Foe { at: Some(at) }, Need::Foe { at: Some(other_at) }) => at == other_at,
            (Need::Foe { at: None }, Need::Foe { at: None }) => {
                self.faction != NO_FACTION
                    && other.faction != NO_FACTION
                    && self.faction != other.faction
            }
            _ => false,
        }
    }
}

/// The faction of a bot with none.
const NO_FACTION: u8 = 0;

/// The board of a fleet on which its bots find each other for the quest steps that need other
/// players ([`crate::fellows`]): each bot asks at each step, and each reads the same pairs and
/// groups from it.
#[derive(Debug)]
pub struct Meetings {
    bots: usize,
    holds: Duration,
    asks: Mutex<BTreeMap<usize, (Ask, Instant)>>,
}

impl Default for Meetings {
    fn default() -> Self {
        Self::new(ALONE)
    }
}

impl Meetings {
    /// The board of a fleet of `bots` bots.
    pub fn new(bots: usize) -> Self {
        Self::holding(bots, ASK_HOLDS)
    }

    /// The board of a fleet of `bots` bots whose asks hold for `holds`.
    pub fn holding(bots: usize, holds: Duration) -> Self {
        Self {
            bots,
            holds,
            asks: Mutex::default(),
        }
    }

    /// Whether the fleet has another bot than one.
    pub const fn has_others(&self) -> bool {
        self.bots > ALONE
    }

    /// Bot `seat` asks `ask`, now.
    pub fn ask(&self, seat: usize, ask: Ask) {
        self.with(|asks| asks.insert(seat, (ask, Instant::now())));
    }

    /// Bot `seat` asks for nothing more.
    pub fn withdraw(&self, seat: usize) {
        self.with(|asks| asks.remove(&seat));
    }

    /// The asks that hold, by seat.
    fn holding_asks(&self) -> BTreeMap<usize, Ask> {
        let holds = self.holds;
        self.with(|asks| {
            asks.retain(|_, (_, asked)| asked.elapsed() < holds);
            asks.iter()
                .map(|(seat, (ask, _))| (*seat, ask.clone()))
                .collect()
        })
    }

    /// The foe of bot `seat` and its ask: the seats pair up in seat order, each with the first
    /// later seat that is its foe ([`Need::Foe`]) and has no foe yet, so every bot reads the same
    /// pairs.
    pub fn foe_of(&self, seat: usize) -> Option<(usize, Ask)> {
        let asks = self.holding_asks();
        let mut paired: BTreeMap<usize, usize> = BTreeMap::new();
        for (first, ask) in &asks {
            if paired.contains_key(first) {
                continue;
            }
            let foe = asks
                .iter()
                .find(|(second, other)| {
                    *second > first && !paired.contains_key(*second) && ask.foes(other)
                })
                .map(|(second, _)| *second);
            if let Some(second) = foe {
                paired.insert(*first, second);
                paired.insert(second, *first);
            }
        }
        let foe = *paired.get(&seat)?;
        asks.get(&foe).map(|ask| (foe, ask.clone()))
    }

    /// The group of bot `seat`, its leader first: the seats that ask for a group into the same game
    /// mode, in seat order, cut into groups of its capacity; empty when the bot asks for none.
    pub fn group_of(&self, seat: usize) -> Vec<(usize, Ask)> {
        let asks = self.holding_asks();
        let Some(Need::Group { mode, capacity }) = asks.get(&seat).map(|ask| &ask.need) else {
            return Vec::new();
        };
        let same: Vec<(usize, Ask)> = asks
            .iter()
            .filter(
                |(_, ask)| matches!(&ask.need, Need::Group { mode: other, .. } if other == mode),
            )
            .map(|(seat, ask)| (*seat, ask.clone()))
            .collect();
        same.chunks((*capacity).max(ALONE))
            .find(|group| group.iter().any(|(member, _)| *member == seat))
            .map(<[(usize, Ask)]>::to_vec)
            .unwrap_or_default()
    }

    fn with<T>(&self, read: impl FnOnce(&mut BTreeMap<usize, (Ask, Instant)>) -> T) -> T {
        // A bot that panicked while it held the lock left the map whole: each write is one step.
        let mut asks = self
            .asks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        read(&mut asks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: u8 = 1;
    const BLUE: u8 = 2;

    fn ask(need: Need, faction: u8) -> Ask {
        Ask {
            need,
            character: format!("c{faction}"),
            faction,
            place: [0.0, 0.0],
            deaths: 0,
            arrived: true,
        }
    }

    fn foe_anywhere(faction: u8) -> Ask {
        ask(Need::Foe { at: None }, faction)
    }

    #[test]
    fn foes_pair_up_by_faction_and_every_bot_reads_the_same_pairs() {
        let board = Meetings::new(5);
        for (seat, faction) in [(0, RED), (1, RED), (2, BLUE), (3, BLUE), (4, RED)] {
            board.ask(seat, foe_anywhere(faction));
        }
        let foes: Vec<Option<usize>> = (0..5)
            .map(|seat| board.foe_of(seat).map(|(foe, _)| foe))
            .collect();
        assert_eq!(foes, [Some(2), Some(3), Some(0), Some(1), None]);
        board.withdraw(2);
        assert_eq!(board.foe_of(0).map(|(foe, _)| foe), Some(3));
        assert_eq!(board.foe_of(1), None, "one foe is left for two bots");
    }

    #[test]
    fn foes_at_a_place_of_the_game_pair_up_whatever_their_factions() {
        const CITADEL: [f32; 2] = [5401.976, 739.7903];
        let board = Meetings::new(3);
        board.ask(0, ask(Need::Foe { at: Some(CITADEL) }, RED));
        board.ask(1, foe_anywhere(BLUE));
        board.ask(2, ask(Need::Foe { at: Some(CITADEL) }, RED));
        assert_eq!(board.foe_of(0).map(|(foe, _)| foe), Some(2));
        assert_eq!(board.foe_of(1), None);
    }

    #[test]
    fn groups_take_the_bots_of_one_game_mode_up_to_its_capacity() {
        const CAPACITY: usize = 2;
        let group = |mode: &str| Need::Group {
            mode: mode.to_owned(),
            capacity: CAPACITY,
        };
        let board = Meetings::new(4);
        board.ask(0, ask(group("DungeonAmrine"), RED));
        board.ask(1, ask(group("DungeonReekwater00"), RED));
        board.ask(2, ask(group("DungeonAmrine"), BLUE));
        board.ask(3, ask(group("DungeonAmrine"), RED));
        let seats = |seat| -> Vec<usize> {
            board
                .group_of(seat)
                .into_iter()
                .map(|(seat, _)| seat)
                .collect()
        };
        assert_eq!(seats(2), [0, 2]);
        assert_eq!(seats(3), [3]);
        assert_eq!(seats(1), [1]);
        board.withdraw(3);
        assert!(board.group_of(3).is_empty());
    }

    #[test]
    fn an_ask_that_is_not_asked_again_stops_holding() {
        let board = Meetings::holding(2, Duration::ZERO);
        board.ask(0, foe_anywhere(RED));
        board.ask(1, foe_anywhere(BLUE));
        assert_eq!(board.foe_of(0), None);
        assert!(!Meetings::default().has_others(), "a fleet of one");
    }

    #[test]
    fn each_bot_reads_its_partner_once_the_partner_is_admitted() {
        let pairs = Pairs::default();
        assert_eq!(pairs.partner(0, 0), Partner::default());
        pairs.admit(1, "b".to_owned());
        pairs.admit(2, "c".to_owned());
        assert_eq!(pairs.partner(0, 0).character.as_deref(), Some("b"));
        assert_eq!(
            pairs.partner(0, 9).character.as_deref(),
            Some("b"),
            "a pair keeps its partner"
        );
        assert_eq!(pairs.partner(1, 0).character, None);
        assert_eq!(pairs.partner(3, 0).character.as_deref(), Some("c"));
        assert!(pairs.leads(2) && !pairs.leads(3));
    }

    #[test]
    fn a_post_keeps_the_character_and_the_character_keeps_the_post() {
        let pairs = Pairs::default();
        let post = Post {
            stop: 2,
            ..Post::default()
        };
        pairs.post(1, post.clone());
        pairs.admit(1, "b".to_owned());
        let partner = pairs.partner(0, 0);
        assert_eq!(partner.character.as_deref(), Some("b"));
        assert_eq!(partner.post, Some(post));
    }

    #[test]
    fn a_leader_names_each_member_in_turn_and_each_member_names_its_leader() {
        const GROUP: usize = 5;
        let groups = Pairs::new(GROUP);
        let calls: Vec<Option<usize>> = (0..6).map(|call| groups.partner_of(5, call)).collect();
        assert_eq!(
            calls,
            [Some(6), Some(7), Some(8), Some(9), Some(9), Some(9)],
            "the leader of seats 5 to 9"
        );
        assert_eq!(groups.partner_of(8, 0), Some(5));
        assert_eq!(groups.leader_of(9), 5);
        assert!(groups.leads(10));
        assert_eq!(Pairs::new(1).partner_of(3, 0), None, "a group of one");
    }
}
