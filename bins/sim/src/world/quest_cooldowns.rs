// SPDX-License-Identifier: AGPL-3.0-or-later
//! The cooldowns of the finished repeatable objectives whose `ScheduleId` is a reset point
//! ([`nw_content::schedules::ResetPoint`]). Such an objective's cooldown starts at its
//! completion and ends at the next reset of its schedule: until then the player may not take it
//! again, and at the end its `AchievementId` clears.

use bevy_ecs::entity::Entity;

use super::{Player, SimWorld};
use crate::player_content::QuestDef;

/// Starts the cooldown of objective `objective` in `cooldowns`, ending at Unix ms `ends_ms`,
/// in the place of one it had.
pub(super) fn start(cooldowns: &mut Vec<(String, u64)>, objective: &str, ends_ms: u64) {
    cooldowns.retain(|(id, _)| !id.eq_ignore_ascii_case(objective));
    cooldowns.push((objective.to_owned(), ends_ms));
}

impl SimWorld {
    /// The end of the cooldown of quest `def` finished at the server time, Unix ms: the next
    /// reset of its schedule on the world's reset clock; `None` for a quest that is not
    /// repeatable or whose schedule is no reset point, or without a reset clock.
    pub(super) fn quest_cooldown_end(&self, def: &QuestDef) -> Option<u64> {
        if !def.repeatable {
            return None;
        }
        let point = self
            .content
            .schedules
            .reset_point(def.schedule.as_deref()?)?;
        let clock = self.content.loot_limits.as_ref()?.clock;
        Some(point.next_ms(clock, self.unix_now_ms()))
    }

    /// Whether the cooldown of quest `objective` of player `entity` runs at the server time.
    pub(super) fn quest_cooling(&self, entity: Entity, objective: &str) -> bool {
        let now_ms = self.unix_now_ms();
        self.world.get::<Player>(entity).is_some_and(|player| {
            player
                .quest_cooldowns
                .iter()
                .any(|(id, ends_ms)| id.eq_ignore_ascii_case(objective) && now_ms < *ends_ms)
        })
    }

    /// The cooldowns that ended at the server time leave their players, and the
    /// `AchievementId` of each one's objective clears: the client offers the quest again.
    pub(super) fn quest_cooldowns_due(&mut self) {
        let now_ms = self.unix_now_ms();
        let Self {
            world,
            content,
            achievement_rules,
            ..
        } = self;
        let mut query = world.query::<&mut Player>();
        for mut player in query.iter_mut(world) {
            if player
                .quest_cooldowns
                .iter()
                .all(|(_, ends_ms)| now_ms < *ends_ms)
            {
                continue;
            }
            let (ended, running): (Vec<_>, Vec<_>) = std::mem::take(&mut player.quest_cooldowns)
                .into_iter()
                .partition(|(_, ends_ms)| now_ms >= *ends_ms);
            player.quest_cooldowns = running;
            for (objective, _) in ended {
                if let Some(achievement) = content
                    .quests
                    .quest(&objective)
                    .and_then(|def| def.achievement.clone())
                {
                    player
                        .flow
                        .clear_achievement(achievement_rules, &achievement);
                }
            }
            player.quests_unsaved = true;
        }
    }
}
