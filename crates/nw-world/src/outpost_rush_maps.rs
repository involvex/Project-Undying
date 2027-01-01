// SPDX-License-Identifier: AGPL-3.0-or-later
//! The outposts of the Outpost Rush maps: each map's level folder, and the status key, the place
//! and the capture area height of its outposts A, B and C.

/// The status value key of outpost A, `CapturePointA_Status` (CRC-32 of the lowercase name).
pub const OUTPOST_A_STATUS: u32 = 0x448d_d922;
/// The status value key of outpost B, `CapturePointB_Status` (CRC-32 of the lowercase name).
pub const OUTPOST_B_STATUS: u32 = 0xca02_dec1;
/// The status value key of outpost C, `CapturePointC_Status` (CRC-32 of the lowercase name).
pub const OUTPOST_C_STATUS: u32 = 0x06a8_de5f;
/// The island's level folder: the open world's (its matches run on a frame of it).
pub const ISLAND_FOLDER: &str = nw_messages::level_info::OPEN_WORLD_LEVEL.folder;

/// One outpost of a map: its status key, its place and the `height` of its capture area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Outpost {
    /// The value key of its status.
    pub key: u32,
    /// Its place, metres.
    pub position: [f32; 3],
    /// The height of its capture area above and below its place, metres.
    pub height_m: f32,
}

/// The outposts of one map (Observed: the entities `OR_Outpost_A_LUNA`, `OR_Outpost_B_SOL` and
/// `OR_Outpost_C_STAR` of the client slices `GameMode_OutpostRush_005_Vertical` and
/// `OutpostRush_Layout_004_Trench`, their slice places plus the map's middle 1024, 1024; the
/// retail capture point of B stood at that place in both maps).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutpostMap {
    /// The map's level folder.
    pub folder: &'static str,
    /// Its outposts A, B and C.
    pub outposts: [Outpost; 3],
}

/// The folder of the Trench map (`NW_OPR_004_Trench`).
pub const TRENCH_FOLDER: &str = "nw_opr_004_trench";
/// The folder of the Vertical map (`NW_OPR_005_Vertical`).
pub const VERTICAL_FOLDER: &str = "nw_opr_005_vertical";

/// The outposts of each Outpost Rush map.
pub const OUTPOST_MAPS: [OutpostMap; 3] = [
    OutpostMap {
        folder: TRENCH_FOLDER,
        outposts: [
            Outpost {
                key: OUTPOST_A_STATUS,
                position: [981.46, 887.39, 13.5],
                height_m: 18.0,
            },
            Outpost {
                key: OUTPOST_B_STATUS,
                position: [1042.11, 1026.18, 16.0],
                height_m: 16.5,
            },
            Outpost {
                key: OUTPOST_C_STATUS,
                position: [1101.98, 887.4, 13.61],
                height_m: 16.0,
            },
        ],
    },
    OutpostMap {
        folder: VERTICAL_FOLDER,
        outposts: [
            Outpost {
                key: OUTPOST_A_STATUS,
                position: [962.38, 1077.42, 107.0],
                height_m: 18.0,
            },
            Outpost {
                key: OUTPOST_B_STATUS,
                position: [1023.75, 1024.1, 119.6],
                height_m: 16.5,
            },
            Outpost {
                key: OUTPOST_C_STATUS,
                position: [1086.71, 971.59, 107.0],
                height_m: 16.0,
            },
        ],
    },
    OutpostMap {
        folder: ISLAND_FOLDER,
        outposts: [
            Outpost {
                key: OUTPOST_A_STATUS,
                position: [1368.2405, 10875.8, 80.562_61],
                height_m: 18.0,
            },
            Outpost {
                key: OUTPOST_B_STATUS,
                position: [1272.0815, 11016.969, 65.561_61],
                height_m: 16.5,
            },
            Outpost {
                key: OUTPOST_C_STATUS,
                position: [1173.2115, 11155.818, 55.968_61],
                height_m: 16.0,
            },
        ],
    },
];

/// The places of the outposts A, B and C of each Outpost Rush map, in [`OUTPOST_MAPS`] order:
/// a bot that plays a match walks onto them.
pub fn outpost_places() -> impl Iterator<Item = [[f32; 3]; 3]> {
    OUTPOST_MAPS
        .iter()
        .map(|map| map.outposts.map(|outpost| outpost.position))
}
