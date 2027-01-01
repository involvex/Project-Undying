// SPDX-License-Identifier: AGPL-3.0-or-later
//! The settlements and outposts of a level: which capitals they are, and the wire forms of their
//! ids that the trading post and the storage name.

use nw_messages::wire::RAW_ID_LEN;
use nw_messages::{AssetId, DYNAMIC_SLICE_SUB_ID};

/// The trading post building, `craftingstation_t5_tradingpost_complete`: the second entity
/// retail spawns on a trading post's point, with a card and a place only (1,314 retail cards of
/// 13 settlements). The level places it nowhere, so the open world's collision keeps its solids
/// as a deferred slice at the origin of its own frame, and the open world's sim turns them to
/// each building's place. Observed (live 2026-12-09, patched client trace): the client stood on
/// this building's floors, turned as retail sent it, at the Monarch's Bluffs trading post
/// (112.70 m inside, where the level's `settlement_trading_post_master` slice has 112.17 m).
pub const TRADING_POST_BUILDING: AssetId = AssetId {
    id: [
        0x8e, 0xf7, 0x68, 0x55, 0x69, 0x5d, 0x54, 0x52, 0x9c, 0x2c, 0xb3, 0xe7, 0x27, 0x28, 0x0b,
        0xbf,
    ],
    sub_id: DYNAMIC_SLICE_SUB_ID,
};

/// The slice folder of the settlements' capitals.
const SETTLEMENT_FOLDER: &str = "structures/settlements/v2_settlements/";
/// The slice name end of a settlement's capital.
const SETTLEMENT_SUFFIX: &str = "_complete";
/// The slice file name start of an outpost's capital.
const OUTPOST_PREFIX: &str = "outpost_";
/// Outpost slices that hold no trading post or storage: watchtower camps and the Outpost Rush
/// layouts.
const NOT_SETTLEMENT_PREFIXES: [&str; 2] = ["outpost_watchtower", "outpostrush"];
/// The separators of a slice path.
const SLICE_PATH_SEPARATORS: [char; 2] = ['/', '\\'];

/// Whether `slice` (a capital's slice path) is a settlement's or an outpost's: the capitals whose
/// entity ids the trading post and the storage name as their settlement (retail, 22 of 22 ids of
/// the 5 trading post and storage captures: 13 `Structures/Settlements/V2_Settlements/*_Complete`,
/// 7 `POI/Outpost/Outpost_*`, 2 generated `Outpost_FirstLight_*`).
pub fn is_settlement_slice(slice: &str) -> bool {
    let path = slice.to_ascii_lowercase();
    let file = path
        .rsplit(SLICE_PATH_SEPARATORS)
        .next()
        .unwrap_or_default();
    let settlement = path.contains(SETTLEMENT_FOLDER) && path.ends_with(SETTLEMENT_SUFFIX);
    let outpost = file.starts_with(OUTPOST_PREFIX)
        && !NOT_SETTLEMENT_PREFIXES
            .iter()
            .any(|prefix| file.starts_with(prefix));
    settlement || outpost
}

/// The wire form of a settlement id: the capital's entity id
/// ([`crate::capitals::capital_id`]) as the `u64` of its little-endian bytes read big-endian.
/// Retail: contract `outpost` `b325909b3cc6434f` is the Ebonscale Reach capital
/// `0x4f43c63c9b9025b3`, whose bytes the client also sends in its storage calls (387) and in a
/// search's settlement filter (`B325909B3CC6434F0000000000000000`).
pub const fn settlement_wire_id(capital: u64) -> u64 {
    u64::from_be_bytes(capital.to_le_bytes())
}

/// The storage of the settlement of wire id `outpost`: the id's bytes and 8 zero bytes, as the
/// client names the storage it uses (retail `storage_open_deposit_withdraw_transfer` 14.641 s:
/// the storage interaction's target `6bbf90ec53d9f35f` and 8 zero bytes, the Brimstone outpost).
pub fn settlement_storage(outpost: u64) -> [u8; RAW_ID_LEN] {
    let mut storage = [0; RAW_ID_LEN];
    storage[..size_of::<u64>()].copy_from_slice(&outpost.to_be_bytes());
    storage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settlement_and_outpost_capitals_are_told_from_the_rest() {
        for slice in [
            "Structures/Settlements/V2_Settlements/Shanty_WeaversFen_Complete",
            "POI/Outpost/Outpost_T3_B_Sanctuary_VLG",
            "CoatGen\\1d6a7490\\Outpost_FirstLight_A_491652771.dynamicslice",
        ] {
            assert!(is_settlement_slice(slice), "{slice}");
        }
        for slice in [
            "Structures/Settlements/V2_Settlements/Settlement_Station_Kiln_Master",
            "CoatGen\\x\\Outpost_Watchtower_C_06_Windsward_1.dynamicslice",
            "POIs/OutpostRush/OutpostRush_Layout_00",
            "Zone_CapitalPlot_NoSettlement_Master",
        ] {
            assert!(!is_settlement_slice(slice), "{slice}");
        }
    }
}
