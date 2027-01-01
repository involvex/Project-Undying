// SPDX-License-Identifier: AGPL-3.0-or-later
//! The capture the flag maps: the slices of the flags a player takes, and the flag bases of each
//! map.

use nw_messages::gde::asset_guid;
use nw_messages::position::WorldPosition;
use nw_messages::wire::RAW_ID_LEN;

/// The teams of a match.
pub const TEAMS: usize = 2;
/// The slice of team 0's red flag that a player takes (Observed, the client's asset catalog).
pub const RED_PICKUP: [u8; RAW_ID_LEN] = asset_guid("224cb695559250a0b2d6cf05065a841b");
/// The slice of team 1's blue flag that a player takes (Observed, the client's asset catalog).
pub const BLUE_PICKUP: [u8; RAW_ID_LEN] = asset_guid("67019cab42325497856db759e7ab1da1");
/// The slice assets of the flags that a player takes: team 0's red flag, team 1's blue flag.
pub const FLAG_PICKUP_ASSETS: [[u8; RAW_ID_LEN]; TEAMS] = [RED_PICKUP, BLUE_PICKUP];

/// The bases of the red (team 0) and the blue (team 1) flag of the Long map
/// (`nw_ctf_003_long`); each is its team's dropzone (Observed: the first spawn group of each
/// entity in the ledgers `CTF_QJ` and `CTF04`; the celebration of each capture stood there).
pub const LONG_FLAG_BASES: [WorldPosition; TEAMS] = [
    WorldPosition {
        x: 1079.281,
        y: 1_082.619_8,
        z_raw: 9010,
    },
    WorldPosition {
        x: 1_014.424_3,
        y: 970.193_36,
        z_raw: 9010,
    },
];
/// The bases of the red (team 0) and the blue (team 1) flag of the Wide map
/// (`nw_ctf_002_wide`); each is its team's dropzone (Observed: the first spawn group of each
/// entity in the ledgers `CTF01` and `CTF02`; the celebration of each capture stood there).
pub const WIDE_FLAG_BASES: [WorldPosition; TEAMS] = [
    WorldPosition {
        x: 854.254,
        y: 1_248.616_7,
        z_raw: 5588,
    },
    WorldPosition {
        x: 854.129_46,
        y: 1_127.817_9,
        z_raw: 5588,
    },
];
/// The flag bases of each capture the flag map, in the sim's map order (Long, then Wide).
const FLAG_BASES: [[WorldPosition; TEAMS]; 2] = [LONG_FLAG_BASES, WIDE_FLAG_BASES];

/// The flag bases of each capture the flag map, team 0's then team 1's, in [`FLAG_BASES`] order:
/// each base is its team's dropzone, where a bot that plays a match takes and brings flags.
pub fn flag_bases() -> impl Iterator<Item = [[f32; 3]; TEAMS]> {
    FLAG_BASES
        .iter()
        .map(|bases| bases.map(|base| [base.x, base.y, base.z()]))
}
