// SPDX-License-Identifier: AGPL-3.0-or-later
//! The hit boxes of the damageable structures (`open-world/structure-boxes.json`, written by
//! `content-tool structure-boxes`, read by the open world sims): the structures that the open
//! world's spawn groups spawn as vitals spawns, each with the box its rigid body of filter
//! `DamageableStructure` takes hits on, placed in the world, and its spawner's respawn time.
//!
//! Observed (build 25810808): the Demon Storm veil of Monarch's Bluffs is the vitals spawn of
//! `Darkness_Hive_Membrane_5` at 7347.94, 2887.39, 63.37 that
//! `CoatGen\efc337e6\WorldEvent_SpawnGroup_Single_Master_1411967112` (turned 60 degrees) spawns
//! from `worldevent_destr_starterbeach_cave_veil_00.dynamicslice`; its `Collision` entity holds a
//! `DamageableStructure` box of half size 1.6 x 2.5 x 4 m around -1.6, 0.5, 4 in the slice's
//! frame. The spawn group's area spawner respawns it after 10 to 10 s.

use std::path::{Path, PathBuf};

use nw_content::layout::{ContentLayout, STRUCTURE_BOXES, write_atomic};
use serde::{Deserialize, Serialize};

/// The hit box of one damageable structure spawn.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StructureBox {
    /// The vitals row of the structure (`Darkness_Hive_Membrane_5`).
    pub vitals_id: String,
    /// The pak path of the structure's slice.
    pub slice: String,
    /// Where the structure's slice stands (its spawn's place), world metres.
    pub spawn: [f32; 3],
    /// The turn of the structure's slice about the vertical, degrees counter-clockwise from the
    /// x axis (retail sends it in the structure's position state).
    pub spawn_yaw_deg: f32,
    /// The middle of its hit box, world metres.
    pub centre: [f32; 3],
    /// The half size of its hit box along the box's own x, y and z, metres (with the placement's
    /// scale).
    pub half_extents: [f32; 3],
    /// The turn of the box about the vertical, degrees counter-clockwise from the x axis.
    pub yaw_deg: f32,
    /// The respawn time range of its spawner, seconds; `None` when the spawner holds no rules.
    pub respawn_s: Option<[f32; 2]>,
}

/// The hit boxes of the damageable structures of the open world.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StructureBoxes {
    /// The boxes, in capital order.
    pub boxes: Vec<StructureBox>,
}

/// Why the file cannot be read or written.
#[derive(Debug, thiserror::Error)]
pub enum StructureBoxesError {
    /// The file cannot be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// Why.
        source: std::io::Error,
    },
    /// The file is not structure hit boxes.
    #[error("{path}: {source}")]
    Json {
        /// The file.
        path: PathBuf,
        /// Why.
        source: serde_json::Error,
    },
}

impl StructureBoxes {
    /// The table of `boxes`.
    pub fn of(boxes: impl IntoIterator<Item = StructureBox>) -> Self {
        Self {
            boxes: boxes.into_iter().collect(),
        }
    }

    /// Reads the file of `layout`.
    ///
    /// # Errors
    ///
    /// Returns [`StructureBoxesError`] when the file is missing, cannot be read or is not
    /// structure hit boxes.
    pub fn load(layout: &ContentLayout) -> Result<Self, StructureBoxesError> {
        let path = layout.file(STRUCTURE_BOXES);
        let bytes = std::fs::read(&path).map_err(|source| StructureBoxesError::Io {
            path: path.clone(),
            source,
        })?;
        serde_json::from_slice(&bytes).map_err(|source| StructureBoxesError::Json { path, source })
    }

    /// Writes the file to `path`.
    ///
    /// # Errors
    ///
    /// Returns [`StructureBoxesError`] when a value cannot be written or the file cannot be.
    pub fn write(&self, path: &Path) -> Result<(), StructureBoxesError> {
        let text =
            serde_json::to_string_pretty(self).map_err(|source| StructureBoxesError::Json {
                path: path.to_path_buf(),
                source,
            })?;
        write_atomic(path, text.as_bytes()).map_err(|source| StructureBoxesError::Io {
            path: path.to_path_buf(),
            source,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Demon Storm veil of Monarch's Bluffs.
    fn veil() -> StructureBox {
        StructureBox {
            vitals_id: "Darkness_Hive_Membrane_5".to_owned(),
            slice: "slices/worldevents/starterbeach/cave/worldevent_destr_starterbeach_cave_veil_00.dynamicslice"
                .to_owned(),
            spawn: [7347.94, 2887.39, 63.37],
            spawn_yaw_deg: 60.0,
            centre: [7346.71, 2886.25, 67.37],
            half_extents: [1.6, 2.5, 4.0],
            yaw_deg: 60.0,
            respawn_s: Some([10.0, 10.0]),
        }
    }

    #[test]
    fn the_file_round_trips_and_a_missing_file_is_an_error() {
        let table = StructureBoxes::of([veil()]);
        let dir = tempfile::tempdir().expect("dir");
        let layout = ContentLayout::new(dir.path(), "1");
        table.write(&layout.file(STRUCTURE_BOXES)).expect("write");
        assert_eq!(StructureBoxes::load(&layout).expect("load"), table);
        assert!(matches!(
            StructureBoxes::load(&ContentLayout::new(dir.path(), "none")),
            Err(StructureBoxesError::Io { .. })
        ));
    }
}
