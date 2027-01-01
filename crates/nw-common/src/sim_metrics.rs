// SPDX-License-Identifier: AGPL-3.0-or-later
//! The names of the sim's metrics that a client reads from its metrics page (the load bots check
//! the ticks, the handoffs, the refused moves and the deaths), with their labels and values.

/// One tick at 30 Hz, rounded down to whole milliseconds: the M5 limit of a handoff and a tick.
pub const ONE_TICK_SECONDS: f64 = 0.033;
/// Metric: time of one world tick.
pub const METRIC_TICK_SECONDS: &str = "sim_tick_seconds";
/// Metric: handoffs by `result`.
pub const METRIC_HANDOFFS: &str = "sim_handoffs_total";
/// Metric: time from the freeze to the answer of a handoff.
pub const METRIC_HANDOFF_SECONDS: &str = "sim_handoff_seconds";
/// Metric: refused moves by `reason`.
pub const METRIC_REFUSED_MOVES: &str = "sim_moves_refused_total";
/// Metric: deaths by `kind`.
pub const METRIC_DEATHS: &str = "sim_deaths_total";
/// Label of a death's kind.
pub const KIND_LABEL: &str = "kind";
/// A mob's death.
pub const MOB_KIND: &str = "mob";
/// Reason of a move of a dead player.
pub const DEAD_REASON: &str = "dead";
/// Label of a refused move's reason.
pub const REASON_LABEL: &str = "reason";
/// Label of the handoff result.
pub const RESULT_LABEL: &str = "result";
/// Handoff result: the other sim took the player.
pub const HANDOFF_MOVED: &str = "moved";
/// Handoff result: the other sim refused the player.
pub const HANDOFF_REFUSED: &str = "refused";
/// Handoff result: the other sim did not answer in time.
pub const HANDOFF_TIMEOUT: &str = "timeout";
