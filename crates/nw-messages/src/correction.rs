// SPDX-License-Identifier: AGPL-3.0-or-later
//! The client's own place correction limits (build 25810808). The client pulls its own body
//! toward the server's own place past these distances (Observed, `FUN_144870090`; findings
//! `2026-12-06-client-take-over-check.md` of the research repository).

/// The client's place correction limits (`g_localPlayer_*`, defaults written at `0x140FEC21A`,
/// registered by `FUN_141031800`; `docs/client-patch.md`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CorrectionLimits {
    /// `CorrectionThreshold` (`+0x2f0`): no correction while the gap is at most this, m.
    pub threshold_m: f32,
    /// `IdleHorizontalCorrectionThreshold` (`+0x2f8`): at rest on the ground, no correction while
    /// the gap on the ground plane is at most this, m.
    pub idle_horizontal_m: f32,
    /// `IdleVerticalCorrectionThreshold` (`+0x2f4`): and the height gap at most this, m.
    pub idle_vertical_m: f32,
    /// `ErrorDistanceForFullCorrection` (`+0x304`): past this (plus the missed states' share) the
    /// whole gap is pulled in at once, m.
    pub full_m: f32,
    /// `AddedErrorDistancePerMissedServerState` (`+0x2fc`), m.
    pub per_missed_state_m: f32,
    /// `AddedErrorDistanceMaxMissedServerStates` (`+0x300`).
    pub max_missed_states: u16,
}

impl CorrectionLimits {
    /// The retail client's limits. The client patch (`scripts/patch-client.py`) leaves them as
    /// they are.
    pub const RETAIL: Self = Self {
        threshold_m: 0.01,
        idle_horizontal_m: 0.3,
        idle_vertical_m: 0.5,
        full_m: 1.0,
        per_missed_state_m: 0.4,
        max_missed_states: 5,
    };

    /// Whether the client corrects its own place toward the server's own place across a gap of
    /// `horizontal_m` on the ground plane and `height_m` in height (Observed, `FUN_144870090`):
    /// at rest on the ground (`at_rest`), not while the gap is within both idle limits; else past
    /// the correction threshold.
    pub fn corrects(&self, horizontal_m: f32, height_m: f32, at_rest: bool) -> bool {
        let within_idle =
            horizontal_m <= self.idle_horizontal_m && height_m.abs() <= self.idle_vertical_m;
        !(at_rest && within_idle) && horizontal_m.hypot(height_m) > self.threshold_m
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: CorrectionLimits = CorrectionLimits::RETAIL;

    #[test]
    fn a_moving_client_corrects_past_one_centimetre() {
        assert!(!LIMITS.corrects(0.005, 0.005, false), "0.007 m");
        assert!(LIMITS.corrects(0.02, 0.0, false), "0.02 m");
        assert!(LIMITS.corrects(0.0, -0.02, false), "0.02 m below");
    }

    #[test]
    fn a_client_at_rest_keeps_a_gap_within_its_idle_limits() {
        assert!(!LIMITS.corrects(0.25, 0.4, true), "within both idle limits");
        assert!(
            LIMITS.corrects(0.25, 0.4, false),
            "the same gap while moving"
        );
        assert!(
            LIMITS.corrects(0.35, 0.0, true),
            "past the idle horizontal limit"
        );
        assert!(
            LIMITS.corrects(0.0, -0.6, true),
            "past the idle vertical limit"
        );
    }
}
