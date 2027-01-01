// SPDX-License-Identifier: AGPL-3.0-or-later
//! The sign boards of a level's towns: the spawned slices of its war boards and town project
//! boards.

use crate::position::Position;
use crate::records::WorldFile;

/// The spawned slice of a town's war board (39 in the open world of build 25810808; retail's
/// boards of `sign_up_for_invasion`, `everfall_war` and `aasdf` are of it).
pub const WAR_BOARD_SLICE: &str = "slices/pois/signage/war_board";
/// The spawned slice of a town's project board (13 in the open world of build 25810808; retail's
/// boards of `Hivetownboardmissions` and `SQ-Monarchs-Bluffs` are of it).
pub const TOWN_BOARD_SLICE: &str = "slices/pois/signage/town_project_board";

/// A sign board of a town (a war board, a town project board): a level entity whose card and
/// territory interface state a player near it gets (town board and war board note, 2026-11-14;
/// the sim's level boards).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SignBoard {
    /// Its entity id (the `GdeRef` of its card and the facet entity of its use).
    pub id: u64,
    /// Where it stands.
    pub position: Position,
}

/// The boards of spawned slice `slice` among the spawned slices of `level`.
pub fn sign_boards(level: &WorldFile, slice: &str) -> Vec<SignBoard> {
    level
        .spawned
        .iter()
        .filter(|spawned| spawned.slice == slice)
        .map(|spawned| SignBoard {
            id: spawned.id,
            position: Position::of_point(spawned.position),
        })
        .collect()
}
