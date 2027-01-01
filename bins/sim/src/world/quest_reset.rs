// SPDX-License-Identifier: AGPL-3.0-or-later
//! The reset button of the journal (`objective.lua` `ResetObjective`, shown for a quest whose
//! `CanBeAbandoned` is off when the client's `CanBeReset` holds): the client sends
//! `ObjectivesComponentServerFacet_ResetObjective` (5600) with the quest's instance, and the
//! quest starts again from its first step ("Resetting will result in the loss of all progress",
//! `objective_resetpopup_body`).
//!
//! Observed, all 3 retail resets of the captures (`Hive_join_yellow_faction_quest`
//! `FactionIntro_Covenant_02`, `12a_side_17_marketboard` `12A_Side_17_MarketBoard`,
//! `1624_0901_secretindesert` `1624_0901_secretindesert`): the server sends no message of its
//! own. 29 to 34 ms after the 5600 the task list stops the quest's running tasks
//! ([`QuestTracker::stop_tasks`]); [`RESTART_AFTER_MS`] after it one state holds the quest again
//! as the last active record, its tasks those of a new start (the steps its player had met done
//! at once: `FactionIntro_Covenant_02` came back with 6 tasks `Complete` and 1 `Active`), at a
//! new instance ([`QuestTracker::renew`]). The GM reset's state rules apply
//! ([`SimWorld::reset_quest`]): its achievements are cleared and its lock steps' set again. The
//! items its gather-and-return steps had the player bring leave the bag
//! ([`RESET_TAKE_SYNC`]); the other items it gave stay.
//!
//! The quest is not lost when its player leaves before the restart: a leave or a server stop
//! starts it again at once, the periodic save keeps the quests saved before the reset until the
//! restart, and the player stays on this sim until it (no handoff, no instance or layer move).

use nw_messages::items::SYNC_CRAFT_USED;

use super::*;

/// How long after the 5600 the quest starts again. Observed: 2,084 ms, 2,080 ms and 2,065 ms in
/// the 3 retail resets (the median); a plain accept (3772) of the same ledger was in the active
/// list after 33 to 52 ms, so the wait is the reset's own.
pub(super) const RESTART_AFTER_MS: u64 = 2_080;

/// The sync reason of a bag slot a journal reset emptied: the quest item it took back. Observed:
/// retail `1624_0901_secretindesert` 1792082232208 ms, 33 ms after the 5600, with the stopped
/// task list: bag slot 14 emptied with sync reason 2, six times; the restarted quest's
/// `1624_0901_d_02_GatherRaimentsFromBuriedChest` (`TaskGatherAndReturnItems`,
/// `1624_0901_RoyalVestments`) had been done before the reset, and its new run gathered the item
/// into that slot again (1792082324075 ms: the task `Complete` in the same state). The other 2
/// resets held no item of their quests (`FactionIntro_Covenant_02_Task4` not reached; the
/// market board quest has no item step) and changed no bag slot.
const RESET_TAKE_SYNC: u8 = SYNC_CRAFT_USED;

/// What a quest reset does to the quest's entry in the journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ResetJournal {
    /// The entry leaves the journal (GM `!questreset`).
    Drop,
    /// Its running tasks stop, and it stays until its restart (journal reset, 5600).
    StopTasks,
}

/// A quest that a journal reset took back, waiting for its restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct QuestRestart {
    /// The player's entity number.
    number: u64,
    /// The quest's `ObjectiveID`.
    objective: String,
    /// A mission's take, kept for its new start.
    take: Option<MissionTake>,
    /// When it starts again.
    due_ms: u64,
}

impl SimWorld {
    /// The player of `connection` asks at `now_ms` for a reset of its running quest of instance
    /// `instance` (5600).
    pub fn reset_objective_call(&mut self, connection: &ConnectionRef, instance: u64, now_ms: u64) {
        let Some(number) = self
            .by_connection
            .get(connection)
            .and_then(|entity| self.world.get::<Player>(*entity))
            .map(|player| player.number)
        else {
            return;
        };
        self.reset_journal_quest(number, instance, now_ms);
    }

    /// Resets the running quest of instance `instance` of player `number` at `now_ms` from its
    /// journal: the run ends as at a GM reset with its tasks stopped in the journal, the items its
    /// gather-and-return steps had the player bring leave the bag, and it starts again
    /// [`RESTART_AFTER_MS`] later ([`Self::restart_due_reset_quests`]); the player stays on this sim
    /// until then. An instance that runs no quest of the player changes nothing.
    pub(super) fn reset_journal_quest(&mut self, number: u64, instance: u64, now_ms: u64) {
        let Some((objective, take)) = self
            .quests_of_player(number)
            .iter()
            .find(|quest| self.quest_instance(number, &quest.def.id) == instance)
            .map(|quest| (quest.def.id.clone(), quest.take))
        else {
            tracing::debug!(player = number, instance, "reset of a quest not running");
            return;
        };
        if let Err(refusal) = self.reset_quest_with(number, &objective, ResetJournal::StopTasks) {
            tracing::warn!(player = number, objective, %refusal, "journal reset not done");
            return;
        }
        let due_ms = now_ms.saturating_add(RESTART_AFTER_MS);
        let returned = self
            .content
            .quests
            .quest(&objective)
            .map(|def| def.tree.returned_items())
            .unwrap_or_default();
        if let Some(entity) = self.player_by_number(number)
            && let Some(mut player) = self.world.get_mut::<Player>(entity)
        {
            player.no_handoff_before_ms = player.no_handoff_before_ms.max(due_ms);
            if let Some(gear) = player.gear.as_mut() {
                for (item, count) in returned {
                    let held = gear.bag_count(&item).min(count);
                    if held > 0 {
                        gear.take_as(&item, (held, RESET_TAKE_SYNC), ItemReason::Quest);
                    }
                }
            }
        }
        self.quest_restarts.push(QuestRestart {
            number,
            objective,
            take,
            due_ms,
        });
    }

    /// Starts again at `now_ms` each quest whose journal reset is due.
    pub(super) fn restart_due_reset_quests(&mut self, now_ms: u64) {
        self.restart_reset_quests_where(now_ms, |restart| restart.due_ms <= now_ms);
    }

    /// Starts again at once the quests of player `number` that wait for their restart, as the
    /// player leaves: its save then holds them.
    pub(super) fn restart_reset_quests_of(&mut self, number: u64) {
        let now_ms = self.last_now_ms;
        self.restart_reset_quests_where(now_ms, |restart| restart.number == number);
    }

    /// Starts again at once every quest that waits for its restart, before the saves at a server
    /// stop.
    pub fn restart_all_reset_quests(&mut self) {
        let now_ms = self.last_now_ms;
        self.restart_reset_quests_where(now_ms, |_| true);
    }

    /// The players with a quest that waits for its restart: the periodic save leaves their
    /// quests unsaved until then, so a save holds the quest before or after its reset.
    pub(super) fn players_awaiting_quest_restart(&self) -> Vec<u64> {
        self.quest_restarts
            .iter()
            .map(|restart| restart.number)
            .collect()
    }

    /// Starts again at `now_ms` each quest of [`Self::quest_restarts`] that `picked` picks: it
    /// goes to the end of the journal at a new instance and starts from its first step. One the
    /// game started again in the meantime stays as it is; one that cannot start leaves the
    /// journal.
    fn restart_reset_quests_where(&mut self, now_ms: u64, picked: impl Fn(&QuestRestart) -> bool) {
        if self.quest_restarts.is_empty() {
            return;
        }
        let (due, waiting): (Vec<QuestRestart>, Vec<QuestRestart>) =
            std::mem::take(&mut self.quest_restarts)
                .into_iter()
                .partition(|restart| picked(restart));
        self.quest_restarts = waiting;
        for restart in due {
            let QuestRestart {
                number,
                objective,
                take,
                ..
            } = restart;
            let journal = |world: &mut Self, step: fn(&mut QuestTracker, &str)| {
                if let Some(entity) = world.player_by_number(number)
                    && let Some(mut player) = world.world.get_mut::<Player>(entity)
                    && let Some(tracker) = player.quest.as_mut()
                {
                    step(tracker, &objective);
                }
            };
            journal(self, QuestTracker::renew);
            match self.begin_quest(number, &objective, take, now_ms) {
                Ok(()) | Err(QuestRefusal::Active | QuestRefusal::NoPlayer) => {}
                Err(refusal) => {
                    journal(self, QuestTracker::abandon);
                    tracing::warn!(player = number, objective, %refusal, "reset quest not started again");
                }
            }
        }
    }
}
