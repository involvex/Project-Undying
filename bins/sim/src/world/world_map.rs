// SPDX-License-Identifier: AGPL-3.0-or-later
//! The world map points of the whole server: the corrupted breaches and the other open world
//! encounters whose slice names a map type, in the global map data of the slot-2 world entity
//! ([`super::land_claims`]).
//!
//! Each sim runs the encounters of its own cells, so each sim stores its own points in the world
//! database and reads every sim's every [`MAP_SYNC_MS`] ([`nw_db::world_map_points`]). Until the
//! first successful read, the sim keeps the local breach list ([`super::breach_map`]). A point
//! its sim did not store again in [`MAP_FRESH_MS`] is gone.

use nw_db::{DbError, PgPool, WorldMapPoint, store_world_map_points, world_map_points};
use nw_messages::global_map_data::MapPoint;

use super::SimWorld;

/// How often a sim stores its points and reads every sim's.
pub(super) const MAP_SYNC_MS: u64 = 5_000;
/// How long a stored point stays on the list without being stored again: three syncs.
pub(super) const MAP_FRESH_MS: u64 = 3 * MAP_SYNC_MS;

/// The world map as last read, and the sync job state.
#[derive(Debug, Default)]
pub(super) struct WorldMap {
    /// Every sim's points, by key.
    points: Vec<WorldMapPoint>,
    /// Whether a read succeeded at least once.
    synced: bool,
    /// Whether a sync job runs.
    running: bool,
    /// When the next sync is due, sim ms.
    next_sync_ms: u64,
}

/// A sync job: store this sim's points, then read every sim's.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MapJob {
    own: Vec<WorldMapPoint>,
}

/// The result of a [`MapJob`].
#[derive(Debug)]
pub(crate) struct MapDone {
    stored: Result<(), DbError>,
    read: Result<Vec<WorldMapPoint>, DbError>,
}

impl MapJob {
    /// Runs the job against the world database for sim `sim`.
    pub(crate) async fn run(self, world: &PgPool, sim: &str) -> MapDone {
        MapDone {
            stored: store_world_map_points(world, sim, &self.own).await,
            read: world_map_points(world, MAP_FRESH_MS).await,
        }
    }
}

/// A stored point as the client's map point.
const fn map_point(point: &WorldMapPoint) -> MapPoint {
    MapPoint {
        key: point.key,
        x: point.x,
        y: point.y,
        kind: point.kind,
        number: point.number,
        flag: if point.engaged { 1 } else { 0 },
    }
}

impl WorldMap {
    /// Whether a server-wide list was read.
    pub(super) const fn synced(&self) -> bool {
        self.synced
    }

    /// Takes a job's read list (a failed read keeps the last one).
    fn done(&mut self, done: MapDone) -> Option<Vec<MapPoint>> {
        self.running = false;
        if let Err(error) = done.stored {
            tracing::warn!(%error, "world map points not stored");
        }
        match done.read {
            Ok(points) => {
                let changed = !self.synced || points != self.points;
                self.points = points;
                self.synced = true;
                changed.then(|| self.points.iter().map(map_point).collect())
            }
            Err(error) => {
                tracing::warn!(%error, "world map points not read");
                None
            }
        }
    }
}

impl SimWorld {
    /// Whether the clients already get the server-wide map list.
    pub(super) const fn world_map_synced(&self) -> bool {
        self.world_map.synced()
    }

    /// The map points of the open world encounters this sim runs: each shown encounter whose
    /// slice names a map type, at its place, with its difficulty (0 without one).
    fn own_map_points(&self) -> Vec<WorldMapPoint> {
        let Some(run) = &self.world_events else {
            return Vec::new();
        };
        let owned = self.runs_here(run, self.unix_now_ms());
        run.script()
            .encounters
            .iter()
            .enumerate()
            .filter_map(|(index, encounter)| {
                let kind = encounter.map_type?;
                if !owned.get(index).copied().unwrap_or(false) {
                    return None;
                }
                let engaged = run.map_point(index)?;
                Some(WorldMapPoint {
                    key: u64::try_from(index).ok()?,
                    x: encounter.position[0],
                    y: encounter.position[1],
                    kind,
                    number: encounter.difficulty.unwrap_or_default(),
                    engaged,
                })
            })
            .collect()
    }

    /// The world map sync job due at sim ms `now_ms`: one each [`MAP_SYNC_MS`], never two at
    /// once.
    pub(crate) fn take_map_job(&mut self, now_ms: u64) -> Option<MapJob> {
        if self.world_map.running || now_ms < self.world_map.next_sync_ms {
            return None;
        }
        self.world_map.running = true;
        self.world_map.next_sync_ms = now_ms.saturating_add(MAP_SYNC_MS);
        Some(MapJob {
            own: self.own_map_points(),
        })
    }

    /// Takes the result of a world map sync job: the clients get a changed list at their next
    /// tick. The land-claims member keeps the handoff version floor.
    pub(crate) fn map_done(&mut self, done: MapDone) {
        if let Some(points) = self.world_map.done(done) {
            self.territories.set_map_points(points);
        }
    }

    /// A world map sync job whose task failed: the next one comes at its time.
    pub(crate) fn map_job_lost(&mut self) {
        self.world_map.running = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW_MS: u64 = 1_000;
    const BREACH: WorldMapPoint = WorldMapPoint {
        key: 0x566e_9728_a86a_026c,
        x: 10_836.2,
        y: 5_982.0,
        kind: 8001,
        number: 2,
        engaged: false,
    };

    fn read(points: Vec<WorldMapPoint>) -> MapDone {
        MapDone {
            stored: Ok(()),
            read: Ok(points),
        }
    }

    #[test]
    fn a_failed_read_keeps_the_list() {
        let mut map = WorldMap::default();
        assert!(map.done(read(vec![BREACH])).is_some());
        assert!(
            map.done(MapDone {
                stored: Ok(()),
                read: Err(DbError::OutOfRange { field: "test" }),
            })
            .is_none()
        );
        assert_eq!(map.points, vec![BREACH]);
        assert!(map.synced());
    }

    #[test]
    fn syncs_are_due_every_interval_and_never_two_at_once() {
        let mut world = crate::world::tests::world();
        assert!(world.take_map_job(NOW_MS).is_some());
        assert!(
            world.take_map_job(NOW_MS + MAP_SYNC_MS).is_none(),
            "one runs"
        );
        world.map_done(read(Vec::new()));
        assert!(
            world.take_map_job(NOW_MS + MAP_SYNC_MS - 1).is_none(),
            "not yet"
        );
        assert!(world.take_map_job(NOW_MS + MAP_SYNC_MS).is_some());
        world.map_job_lost();
        assert!(world.take_map_job(NOW_MS + 2 * MAP_SYNC_MS).is_some());
    }
}
