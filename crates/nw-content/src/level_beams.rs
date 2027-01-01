// SPDX-License-Identifier: AGPL-3.0-or-later
//! The beam objects of a level's capitals: every capital whose slice has a replicated
//! `BeamAttackComponent` and names a behavior tree (the world lasers, such as the
//! `SM_Laser_*` flat copies of the open world), with the states that retail sends when a player
//! comes near.
//!
//! Observed (capture `99a_msq_09_gethaft`, the Canis shaft, 159.096 to 231.676 s): five
//! `SM_Laser_NoMove` capitals and the `SM_Laser_TurnON_OFF_Canis` capital `ecf16132dc15ea33` each
//! came as a card of the level form (no asset, no place; its `GdeRef` is the capital's id and
//! the phase id of its sector's phasing entry), with the states of the slice's vitals,
//! ownership, delayed event and beam attack components and of no other component; then the
//! changes of its beam lists as its tree switched them. The client has the slice in its level
//! data and draws a beam from the state of its component.
//!
//! The file ([`LevelBeams`], `content-tool level-beams`, from the game paks, the level's world
//! file and the data tables) holds one row per such capital: its id, its place and turn, its
//! slice and slice asset (the AI data finds its tree by that asset) and its members, each as the
//! hex of one bundle member.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::layout::{ContentLayout, LEVEL_BEAMS, write_atomic};

/// A bad level beams file.
#[derive(Debug, thiserror::Error)]
pub enum LevelBeamsError {
    /// The file cannot be read or written.
    #[error("level beams file {path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// Why.
        source: std::io::Error,
    },
    /// The file is not the table.
    #[error("level beams file: {0}")]
    Json(#[from] serde_json::Error),
}

/// One capital of the level whose slice is a beam object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LevelBeam {
    /// The capital's entity id (`capital_id` of its GUID): the first 8 bytes of its `GdeRef`.
    pub capital: u64,
    /// Where it stands (`worldPosition`).
    pub position: [f32; 3],
    /// Its turn, a quaternion x, y, z, w.
    pub rotation: [f32; 4],
    /// The capital's slice pak path, lower case with `/`.
    pub slice: String,
    /// The slice asset's GUID, as hex (the asset catalog's key).
    pub asset: String,
    /// Its states, each as the hex of one bundle member, in component order.
    pub members: Vec<String>,
}

impl LevelBeam {
    /// The slice asset's GUID; `None` when the hex is not 16 bytes.
    pub fn asset_id(&self) -> Option<[u8; 16]> {
        hex::decode(&self.asset).ok()?.try_into().ok()
    }

    /// The bytes of each member; `None` when one is not hex.
    pub fn member_bytes(&self) -> Option<Vec<Vec<u8>>> {
        self.members
            .iter()
            .map(|member| hex::decode(member).ok())
            .collect()
    }
}

/// The beam object capitals of one level.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LevelBeams {
    /// What made the file.
    pub source: String,
    /// The level folder.
    pub level: String,
    /// The beam object capitals, in the capitals' file order.
    pub beams: Vec<LevelBeam>,
}

impl LevelBeams {
    /// The file of level `level` of `layout`.
    ///
    /// # Errors
    ///
    /// Returns [`LevelBeamsError`] when the file cannot be read or is not the table.
    pub fn load(layout: &ContentLayout, level: &str) -> Result<Self, LevelBeamsError> {
        let path = layout.level_file(LEVEL_BEAMS, level);
        let text = std::fs::read_to_string(&path)
            .map_err(|source| LevelBeamsError::Io { path, source })?;
        Self::parse(&text)
    }

    /// The file in `text`.
    ///
    /// # Errors
    ///
    /// Returns [`LevelBeamsError`] when the text is not the table.
    pub fn parse(text: &str) -> Result<Self, LevelBeamsError> {
        Ok(serde_json::from_str(text)?)
    }

    /// Writes it to `path`.
    ///
    /// # Errors
    ///
    /// Returns [`LevelBeamsError`] when the file cannot be written.
    pub fn write(&self, path: &Path) -> Result<(), LevelBeamsError> {
        write_atomic(path, serde_json::to_string_pretty(self)?.as_bytes()).map_err(|source| {
            LevelBeamsError::Io {
                path: path.to_owned(),
                source,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up level with one beam capital at the place of the retail `SM_Laser_NoMove`
    /// capital `abd4162806e8afa3` (capture `99a_msq_09_gethaft`, 159.096 s), with its card's
    /// ownership member (component 2).
    const BEAMS: &str = r#"{
        "source": "test",
        "level": "newworld_vitaeeterna",
        "beams": [
            {
                "capital": 12381545636718751651,
                "position": [9790.323, 4228.969, 100.134224],
                "rotation": [0.0, 0.0, 0.0, 1.0],
                "slice": "coatgen/ca8a9c5e/sm_laser_nomove_1089143681.dynamicslice",
                "asset": "00112233445566778899aabbccddeeff",
                "members": ["02913201ff000000000000000000000000000000000000003f8000003f8000003f8000003f80000000003f8000003f8000003f8000003f800000000002010000000000000000000f00000000"]
            }
        ]
    }"#;

    #[test]
    fn the_file_reads_its_beam_capitals_their_assets_and_members() {
        let file = LevelBeams::parse(BEAMS).expect("parse");
        let [beam] = file.beams.as_slice() else {
            panic!("one beam capital: {:?}", file.beams);
        };
        assert_eq!(beam.capital, 0xabd4_1628_06e8_afa3);
        assert_eq!(
            beam.asset_id(),
            Some([
                0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
                0xee, 0xff
            ])
        );
        let members = beam.member_bytes().expect("hex");
        assert_eq!(members.len(), 1);
        assert_eq!(members[0][0], 2, "the ownership member's component");
    }

    #[test]
    fn a_bad_asset_or_member_reads_as_none() {
        let mut beam = LevelBeams::parse(BEAMS).expect("parse").beams.remove(0);
        beam.asset = "00".to_owned();
        assert_eq!(beam.asset_id(), None);
        beam.members.push("zz".to_owned());
        assert_eq!(beam.member_bytes(), None);
    }
}
