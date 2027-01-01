// SPDX-License-Identifier: AGPL-3.0-or-later
//! `content-tool level-beams`: the level beams file ([`nw_content::level_beams`]) of one level,
//! from its world file, the game paks and the data tables.
//!
//! Each capital's slice is found by the capital's `sliceAssetId` in the paks' asset catalog
//! ([`capital_slices`]). A slice is a beam object when one of its replicated components is a
//! `BeamAttackComponent` and it names a behavior tree. For each capital of such a slice the
//! file keeps its id, place, turn, slice and slice asset, and the states of the replicated
//! components of the kinds retail sent (Observed: the five `SM_Laser_NoMove` capitals and the
//! `SM_Laser_TurnON_OFF_Canis` capital of capture `99a_msq_09_gethaft`, 159.096 and 167.137 s:
//! vitals, ownership, delayed events and beam attacks, no other component):
//!
//! - a vitals component: the health of its row (`m_rowReference`) at the level of the capital's
//!   vitals spawn, the spawn of that row on the capital's place (Observed: `Structure_LaserBeam`,
//!   936 health at level 20 on all six capitals; the open world lists their spawns at level 20);
//! - a delayed event that starts at the spawn: run out, no delay and completed ([`RUN_OUT`]);
//!   any other one at rest ([`rest_state`]);
//! - an ownership and a beam attack at rest: no owner, and one empty element per beam.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use nw_content::Tables;
use nw_content::layout::{ContentLayout, LEVEL_BEAMS};
use nw_content::level_beams::{LevelBeam, LevelBeams};
use nw_formats::objectstream::{Element, lowercase_crc32};
use nw_messages::{BundleMember, DelayedEventState, MemberState};
use nw_world::camps::VITALS;
use nw_world::capitals::{capital_asset, capital_id};
use nw_world::prefab_slices::DELAYED_EVENT;
use nw_world::records::{Position, WorldFile};
use nw_world::slice_components::{ReplicatedComponent, replicated_components};
use nw_world::stations::OWNERSHIP;

use crate::ai_data::names_a_tree;
use crate::collision::PakIndex;
use crate::encounter_slices::{RowVitals, object_vitals};
use crate::error::ToolError;
use crate::level_doors::{capital_slices, slice_paths};
use crate::slice_states::{BEAM_ATTACK, delay_starts_on_spawn, member, rest_state};
use crate::world::stream_of;

/// What made the file.
const SOURCE: &str = "content-tool level-beams (world file, game paks and data tables)";
/// The field of a vitals component that names its row.
const ROW_REFERENCE: &str = "m_rowReference";
/// A vitals spawn this near to a capital's place, metres, is the capital's own vitals entity
/// (Observed: the spawns of the six laser capitals of the Canis shaft stand on the capitals'
/// places to the last digit).
const SAME_PLACE_M: f32 = 0.01;
/// A delayed event of a level object that started at the spawn has run out long before a player
/// comes: no delay, completed. Observed: components 5 and 9 of the five `SM_Laser_NoMove`
/// capitals of capture `99a_msq_09_gethaft` (159.096 s), whose slice starts both on init with a
/// delay of 6 s; the same state on the level door `Gimmick_Door_Varlaam_A`.
const RUN_OUT: DelayedEventState = DelayedEventState {
    total_delay_s: Some(0.0),
    completed: Some(true),
};

/// What a build did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LevelBeamsReport {
    /// The file written.
    pub path: PathBuf,
    /// The capitals of the level.
    pub capitals: usize,
    /// The distinct capital slices read.
    pub slices: usize,
    /// The beam object slices among them.
    pub beam_slices: usize,
    /// The beam object capitals written.
    pub beams: usize,
    /// The vitals rows of a beam slice that the data tables do not hold: their member is left
    /// out.
    pub missing_rows: BTreeSet<String>,
}

/// A replicated component of a beam slice whose state the file keeps.
#[derive(Debug, Clone, PartialEq)]
enum Kept {
    /// A state that is the same on every capital of the slice.
    State(Box<BundleMember>),
    /// A vitals component and its row (lower case): its health is that of its capital's level.
    Vitals(u64, String),
}

/// What the file keeps of the slice `root`, in component order; `None` for a slice that is no
/// beam object.
fn beam_slice(root: &Element) -> Option<Vec<Kept>> {
    let components = replicated_components(root);
    let has_beams = components
        .iter()
        .any(|component| component.class == BEAM_ATTACK);
    if !has_beams || !names_a_tree(root) {
        return None;
    }
    Some(components.iter().filter_map(kept).collect())
}

/// What the file keeps of `component`; `None` for a kind retail did not send.
fn kept(component: &ReplicatedComponent) -> Option<Kept> {
    match component.class {
        VITALS => Some(Kept::Vitals(
            u64::from(component.index),
            component.text(ROW_REFERENCE)?.to_lowercase(),
        )),
        DELAYED_EVENT if delay_starts_on_spawn(component) => Some(Kept::State(Box::new(member(
            component,
            MemberState::DelayedEvent(RUN_OUT),
        )))),
        DELAYED_EVENT | OWNERSHIP | BEAM_ATTACK => Some(Kept::State(Box::new(member(
            component,
            rest_state(component)?,
        )))),
        _ => None,
    }
}

/// The level of the vitals spawn of row `row` on the place `at`; `None` when the level lists
/// none there.
fn spawn_level(world: &WorldFile, at: Position, row: &str) -> Option<u32> {
    let vitals_id = lowercase_crc32(row);
    world
        .vitals
        .iter()
        .find(|spawn| {
            let gap: f32 = (0..at.len())
                .map(|axis| (spawn.position[axis] - at[axis]).powi(2))
                .sum();
            spawn.vitals_id == vitals_id && gap.sqrt() <= SAME_PLACE_M
        })
        .map(|spawn| spawn.level)
}

/// The members of a capital at `at` of the slice that keeps `kept`, in component order: the
/// vitals of each row at the level of its spawn there (`vitals`, by level, filled from `tables`
/// as needed); a row the tables do not hold goes to `missing`.
fn capital_members(
    kept: &[Kept],
    (world, at): (&WorldFile, Position),
    (tables, vitals): (&Tables, &mut HashMap<Option<u32>, RowVitals>),
    missing: &mut BTreeSet<String>,
) -> Result<Vec<BundleMember>, ToolError> {
    let mut members = Vec::new();
    for part in kept {
        match part {
            Kept::State(state) => members.push(state.as_ref().clone()),
            Kept::Vitals(component, row) => {
                let level = spawn_level(world, at, row);
                let rows = match vitals.entry(level) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(object_vitals(tables, level)?)
                    }
                };
                match rows.get(row) {
                    Some(state) => members.push(BundleMember {
                        component: *component,
                        state: MemberState::Vitals(state.clone()),
                    }),
                    None => {
                        missing.insert(row.clone());
                    }
                }
            }
        }
    }
    members.sort_by_key(|member| member.component);
    Ok(members)
}

/// Builds the level beams file of level `level` (world file `world`) from the paks of `index`
/// and the data tables `tables` into `layout`.
///
/// # Errors
///
/// Returns [`ToolError`] when the catalog or a slice cannot be read or parsed, a state cannot be
/// written, or the file cannot be written or reads back other.
pub fn build_level_beams(
    index: &PakIndex,
    tables: &Tables,
    world: &WorldFile,
    level: &str,
    layout: &ContentLayout,
) -> Result<LevelBeamsReport, ToolError> {
    let slices = capital_slices(index, world)?;
    let paths = slice_paths(&slices);
    let mut beam_slices = HashMap::new();
    for (path, read) in index.read_each(&paths, |path, bytes| {
        stream_of(path, &bytes).map(|root| beam_slice(&root))
    }) {
        if let Some(kept) = read?? {
            beam_slices.insert(path, kept);
        }
    }
    let mut report = LevelBeamsReport {
        path: layout.level_file(LEVEL_BEAMS, level),
        capitals: world.capitals.len(),
        slices: paths.len(),
        beam_slices: beam_slices.len(),
        ..LevelBeamsReport::default()
    };
    let mut file = LevelBeams {
        source: SOURCE.to_owned(),
        level: level.to_owned(),
        beams: Vec::new(),
    };
    let mut vitals = HashMap::new();
    for capital in &world.capitals {
        let Some(key) = capital_asset(&capital.slice_asset_id) else {
            continue;
        };
        let (Some(slice), Some(id)) = (slices.get(&key), capital_id(&capital.id)) else {
            continue;
        };
        let Some(kept) = beam_slices.get(slice) else {
            continue;
        };
        let members = capital_members(
            kept,
            (world, capital.position),
            (tables, &mut vitals),
            &mut report.missing_rows,
        )?;
        let members = members
            .iter()
            .map(|member| member.encode().map(hex::encode))
            .collect::<Result<Vec<_>, _>>()?;
        file.beams.push(LevelBeam {
            capital: id,
            position: capital.position,
            rotation: capital.rotation,
            slice: slice.clone(),
            asset: hex::encode(key.0),
            members,
        });
    }
    report.beams = file.beams.len();
    file.write(&report.path)?;
    let reloaded = LevelBeams::load(layout, level)?;
    if reloaded != file {
        return Err(ToolError::CountMismatch {
            what: "level beam capitals",
            expected: file.beams.len(),
            found: reloaded.beams.len(),
        });
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use nw_messages::VitalsState;
    use nw_world::records::VitalsSpawn;

    use super::*;
    use crate::slice_states::tests::{component, element, slice};

    /// The vitals row of the world lasers.
    const LASER_ROW: &str = "structure_laserbeam";
    /// The place of the retail `SM_Laser_NoMove` capital `abd4162806e8afa3` and of its vitals
    /// spawns (capture `99a_msq_09_gethaft`, 159.096 s).
    const LASER_AT: Position = [9790.323, 4228.969, 100.134_224];
    /// Its spawns' level.
    const LASER_LEVEL: u32 = 20;

    fn text(name: &str, value: &str) -> Element {
        element(name, value.as_bytes(), Vec::new())
    }

    /// A slice of the components `components`, with a tree when `tree`.
    fn laser_slice(tree: bool, components: Vec<Element>) -> Element {
        let mut components = components;
        if tree {
            let asset = element("element", &[], Vec::new());
            components.push(element(
                "element",
                &[],
                vec![element("m_behaviorTreeAssets", &[], vec![asset])],
            ));
        }
        slice(true, components)
    }

    fn delayed_event(index: u32, on_init: bool) -> Element {
        component(
            DELAYED_EVENT,
            index,
            vec![
                element("m_startDelayOnInit", &[u8::from(on_init)], Vec::new()),
                element("m_timeDelaySeconds", &6.0_f32.to_be_bytes(), Vec::new()),
            ],
        )
    }

    /// A beam attack component on `index` with one beam in its `m_beamData` list.
    fn beam_attack(index: u32) -> Element {
        let beam = element("element", &[], Vec::new());
        component(
            BEAM_ATTACK,
            index,
            vec![element("m_beamData", &[], vec![beam])],
        )
    }

    #[test]
    fn only_a_slice_with_a_beam_attack_and_a_tree_is_a_beam_object() {
        let beam = || beam_attack(10);
        assert!(beam_slice(&laser_slice(true, vec![beam()])).is_some());
        assert!(
            beam_slice(&laser_slice(false, vec![beam()])).is_none(),
            "no tree"
        );
        assert!(
            beam_slice(&laser_slice(true, vec![delayed_event(5, true)])).is_none(),
            "no beam attack"
        );
    }

    /// The NoMove laser: vitals on 1, delayed events on 5 (on init) and 9 (not), the beams on 10.
    #[test]
    fn a_beam_slice_keeps_its_vitals_row_its_run_out_delays_and_no_other_kind() {
        let root = laser_slice(
            true,
            vec![
                component(VITALS, 1, vec![text(ROW_REFERENCE, "Structure_LaserBeam")]),
                delayed_event(5, true),
                delayed_event(9, false),
                beam_attack(10),
                component(crate::slice_states::INTERACT, 4, Vec::new()),
            ],
        );
        let kept = beam_slice(&root).expect("a beam object");
        let numbers: Vec<u64> = kept
            .iter()
            .map(|part| match part {
                Kept::State(member) => member.component,
                Kept::Vitals(component, _) => *component,
            })
            .collect();
        assert_eq!(numbers, [1, 5, 9, 10], "the interact state is left out");
        assert_eq!(kept[0], Kept::Vitals(1, LASER_ROW.to_owned()));
        let delay = |part: &Kept| match part {
            Kept::State(member) => match member.state {
                MemberState::DelayedEvent(state) => state,
                ref other => panic!("a delayed event: {other:?}"),
            },
            other @ Kept::Vitals(..) => panic!("a delayed event: {other:?}"),
        };
        assert_eq!(delay(&kept[1]), RUN_OUT);
        assert_eq!(
            delay(&kept[2]),
            DelayedEventState {
                total_delay_s: Some(0.0),
                completed: Some(false)
            }
        );
    }

    fn world_with_spawn(at: Position) -> WorldFile {
        WorldFile {
            vitals: vec![VitalsSpawn {
                vitals_id: lowercase_crc32(LASER_ROW),
                level: LASER_LEVEL,
                position: at,
                ..VitalsSpawn::default()
            }],
            ..WorldFile::default()
        }
    }

    #[test]
    fn a_vitals_member_takes_the_level_of_the_spawn_on_its_capital() {
        let world = world_with_spawn(LASER_AT);
        assert_eq!(spawn_level(&world, LASER_AT, LASER_ROW), Some(LASER_LEVEL));
        let aside = [LASER_AT[0] + 1.0, LASER_AT[1], LASER_AT[2]];
        assert_eq!(spawn_level(&world, aside, LASER_ROW), None);
        assert_eq!(spawn_level(&world, LASER_AT, "another_row"), None);
    }

    #[test]
    fn a_row_the_tables_do_not_hold_is_named_and_left_out() {
        let world = world_with_spawn(LASER_AT);
        let kept = [
            Kept::Vitals(1, LASER_ROW.to_owned()),
            Kept::State(Box::new(BundleMember {
                component: 10,
                state: MemberState::Vitals(VitalsState::default()),
            })),
        ];
        // the rows of the spawn's level, read: none holds the laser's row
        let mut vitals = HashMap::from([(Some(LASER_LEVEL), RowVitals::default())]);
        let mut missing = BTreeSet::new();
        let members = capital_members(
            &kept,
            (&world, LASER_AT),
            (&Tables::default(), &mut vitals),
            &mut missing,
        )
        .expect("members");
        assert_eq!(members.len(), 1);
        assert_eq!(missing, BTreeSet::from([LASER_ROW.to_owned()]));
    }
}
