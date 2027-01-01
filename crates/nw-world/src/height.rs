// SPDX-License-Identifier: AGPL-3.0-or-later
//! Ground height from region heightmaps (M1b spec section 5).

mod noise;

use std::cmp::Ordering;

use noise::{NoiseGrid, truncate};

use crate::records::{HeightGrid, Position, WorldFile};

/// Raw heightmap units per metre where `mountainHeight` is [`TERRAIN_MOUNTAIN_HEIGHT`].
pub const HEIGHT_UNITS_PER_METRE: f64 = 32.0;
/// `terrain.json` `mountainHeight` of the open world, whose height scale is verified.
pub const TERRAIN_MOUNTAIN_HEIGHT: f32 = 2048.0;
/// `mountainHeight` of the FTUE levels. Observed: their raw samples / 64 put the retail tutorial
/// creatures' spawn heights 0.5 to 1.1 m above the ground (risen, swarmers, legionnaire 2), so a
/// full raw range spans 1024 m.
pub const FTUE_MOUNTAIN_HEIGHT: f32 = 1024.0;
/// The `mountainHeight` values whose height scale is verified.
pub const VERIFIED_MOUNTAIN_HEIGHTS: [f32; 2] = [FTUE_MOUNTAIN_HEIGHT, TERRAIN_MOUNTAIN_HEIGHT];

/// A raw sample of a level with `mountainHeight` `mountain_height` (one of
/// [`VERIFIED_MOUNTAIN_HEIGHTS`]) at [`HEIGHT_UNITS_PER_METRE`]: raw samples span
/// `mountain_height` metres.
pub fn rescaled_sample(raw: u16, mountain_height: f32) -> u16 {
    (f32::from(raw) * mountain_height / TERRAIN_MOUNTAIN_HEIGHT).round() as u16
}

/// Edge noise of a cookie without `edgeNoise` (`FUN_1469b55c0`).
pub const CLIENT_DEFAULT_EDGE_NOISE: f32 = 0.5;
/// Edge noise feature size of a cookie without `edgeNoiseFeatureSize` (`FUN_1469b55c0`).
pub const CLIENT_DEFAULT_EDGE_NOISE_FEATURE_SIZE: f32 = 8.0;
/// Ground noise scale of a cookie without `groundNoiseScale` (`FUN_1469b55c0`).
pub const CLIENT_DEFAULT_GROUND_NOISE_SCALE: f32 = 0.5;

/// A half, as the client's cookie code uses it.
const HALF: f32 = 0.5;
/// Weight factor from one ground noise octave to the next.
const GROUND_NOISE_JAGGEDNESS: f32 = 0.5;
/// Place scale and seed of the coarse ground noise (`DAT_147f9fa4c`, `DAT_148080084`,
/// `DAT_148080440`).
const COARSE_GROUND_SCALE: f32 = 0.015_625;
const COARSE_GROUND_SEED: [f32; 2] = [f32::from_bits(0x40e3_3333), f32::from_bits(0x419d_999a)];
/// Its exponent (`DAT_1485738f8`).
const COARSE_GROUND_EXPONENT: f64 = 0.45;
/// Place scale of the fine ground noise and its seed step from the coarse seed
/// (`DAT_147f9fa68`, `DAT_14808009c`, `DAT_148080b20`).
const FINE_GROUND_SCALE: f32 = 0.125;
const FINE_GROUND_SEED: [f32; 2] = [
    COARSE_GROUND_SEED[0] + f32::from_bits(0x40e9_999a),
    COARSE_GROUND_SEED[1] + f32::from_bits(0x4293_cccd),
];
/// Its exponent (`DAT_147f41100`).
const FINE_GROUND_EXPONENT: f64 = 0.1;
/// Seeds of the edge offset's x and y reads (`DAT_14857397c`, `DAT_148573978`, `DAT_148573980`,
/// `DAT_14857398c`).
const EDGE_SEED_X: [f32; 2] = [f32::from_bits(0x42c9_9999), f32::from_bits(0x42bb_3334)];
const EDGE_SEED_Y: [f32; 2] = [f32::from_bits(0x42d8_3333), f32::from_bits(0x4327_8000)];
/// The smallest blend width the client divides by (`DAT_147f4107c`).
const SMALLEST_BLEND_WIDTH: f32 = 1.0e-4;
/// `3` of the smoothstep `(3 - 2 f) f f`.
const SMOOTHSTEP_THREE: f32 = 3.0;
/// A region's cookie list leaves out a cookie whose centre is this many times its larger
/// radius farther out than half the region (`FUN_146a27a30`: `DAT_147efb370`).
const CULL_RADIUS_FACTOR: f32 = 1.5;
/// Raw sample units over the level's height range (`DAT_147f50b1c`).
const RAW_UNITS: f32 = 65_535.0;
/// The lowest height of the level's range (`FUN_1469e8650`: 0).
const LOWEST_HEIGHT: f32 = 0.0;

/// A capital's terrain `cookie`: the client raises or lowers the terrain around the capital to its
/// height (`coat_terrainDebugCookies` shows it). The region heightmaps do not hold it (Observed:
/// retail player feet inside the cookies of `monarchsbluffs_starterbeach`,
/// `brghtwd_a01_brackwater_props` and others stand at the cookie's height, not on the
/// heightmap). The client reads it in `FUN_1469b55c0` and stamps it into the heights in
/// `FUN_146a24db0` ([`HeightGrid::stamp_cookies`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainCookie {
    /// The capital's position; its z is the height the cookie blends to.
    pub center: Position,
    /// Distance in metres of full blend, before the edge noise grows it.
    pub inner_radius: f32,
    /// Distance in metres where the blend ends.
    pub outer_radius: f32,
    /// The blend at full weight, 0 to 1.
    pub max_height_blend: f32,
    /// Share of half the blend width that the edge noise moves the edge (`edgeNoise`).
    pub edge_noise: f32,
    /// Metres of one edge noise feature (`edgeNoiseFeatureSize`).
    pub edge_noise_feature_size: f32,
    /// Scale of the ground noise added to the cookie's height (`groundNoiseScale`).
    pub ground_noise_scale: f32,
}

impl TerrainCookie {
    /// The larger radius (`fmaxf(inner, outer)`).
    fn larger_radius(&self) -> f32 {
        self.inner_radius.max(self.outer_radius)
    }

    /// The height this cookie gives at world place `place` and its blend weight there
    /// (`FUN_146a1aae0`, the client's CPU copy of the shader `Coatlicue_TerrainCookiesPS`), with
    /// `blend` the cookie's `max_height_blend` clamped to 0..1.
    fn height_and_weight(&self, grid: &NoiseGrid, place: [f32; 2], blend: f32) -> (f32, f32) {
        let (inner, outer) = (self.inner_radius, self.outer_radius);
        let width = outer - inner;
        let strength = width * self.edge_noise * HALF;
        let ground = |scale: f32, seed: [f32; 2], exponent: f64| {
            let noise = grid.fbm(
                place[0] * scale + seed[0],
                place[1] * scale + seed[1],
                GROUND_NOISE_JAGGEDNESS,
            );
            f64::from(noise.abs()).powf(exponent) as f32
        };
        let coarse = ground(
            COARSE_GROUND_SCALE,
            COARSE_GROUND_SEED,
            COARSE_GROUND_EXPONENT,
        );
        let fine = ground(FINE_GROUND_SCALE, FINE_GROUND_SEED, FINE_GROUND_EXPONENT);
        let height = ((fine + (coarse - HALF)) - HALF) * self.ground_noise_scale + self.center[2];
        let offset = self.edge_offset(grid, place, strength);
        let reach = strength + inner;
        let width = max_ss(width, SMALLEST_BLEND_WIDTH);
        let east = (place[0] + offset[0]) - self.center[0];
        let north = (place[1] + offset[1]) - self.center[1];
        let distance = (north * north + east * east).sqrt();
        let past = max_ss(distance - reach, 0.0) / width;
        let full = if past >= 0.0 {
            let rest = 1.0 - min_ss(past, 1.0);
            if rest >= 0.0 { min_ss(rest, 1.0) } else { 0.0 }
        } else {
            1.0
        };
        let weight = ((SMOOTHSTEP_THREE - (full + full)) * (full * full)) * blend;
        (height, weight)
    }

    /// The edge noise's move of `place` (`FUN_1469f85d0`): one grid read for x and one for y at
    /// the place over the feature size plus a seed, times `strength`. A feature size of 0 reads
    /// NaN, so the distance is NaN and the weight is full (Observed in the client's code).
    fn edge_offset(&self, grid: &NoiseGrid, place: [f32; 2], strength: f32) -> [f32; 2] {
        let frequency = 1.0 / self.edge_noise_feature_size;
        let read = |seed: [f32; 2]| {
            grid.sample_place(
                frequency * place[0] + seed[0],
                place[1] * frequency + seed[1],
            )
        };
        [read(EDGE_SEED_X) * strength, read(EDGE_SEED_Y) * strength]
    }
}

/// `maxss`: `a` when it is greater, else `b` (so `b` when either is NaN).
fn max_ss(a: f32, b: f32) -> f32 {
    if a > b { a } else { b }
}

/// `minss`: `a` when it is less, else `b` (so `b` when either is NaN).
fn min_ss(a: f32, b: f32) -> f32 {
    if a < b { a } else { b }
}

/// One region's square as the client's cookie stamp sees it (`FUN_146a27d60`, `FUN_146a2bcc0`,
/// `FUN_146a27a30`): the region box moved by half a sample to the north-east, so sample `i`
/// is evaluated `i + 1` samples from the region's corner.
struct StampSquare {
    /// Samples a side.
    edge: i32,
    /// The square's centre and its half width, for the cookie list.
    center: [f32; 2],
    half_width: f32,
    /// The square's south-west corner and metres per sample, for the sample span.
    corner: [f32; 2],
    samples_per_metre: f32,
    /// South-west corner and width of the place of a sample's texture position.
    place_corner: [f32; 2],
    place_width: f32,
}

impl StampSquare {
    fn new(region: [u32; 2], region_size: f32, edge: usize) -> Self {
        let edge_f64 = edge as f64;
        let metres_per_sample = f64::from(region_size) / edge_f64;
        let width = f64::from((edge_f64 * metres_per_sample) as f32);
        let center = region.map(|index| {
            let origin = f64::from(index) * f64::from(region_size);
            let far = edge_f64 * metres_per_sample + origin;
            (far - origin) * f64::from(HALF) + origin + metres_per_sample * f64::from(HALF)
        });
        let half_width = width * f64::from(HALF);
        let width_f32 = width as f32;
        let center_f32 = center.map(|value| value as f32);
        Self {
            edge: edge as i32,
            center: center_f32,
            half_width: half_width as f32,
            corner: center_f32.map(|value| value - width_f32 * HALF),
            samples_per_metre: 1.0 / (width / edge_f64) as f32,
            place_corner: center.map(|value| (value - half_width) as f32),
            place_width: width_f32,
        }
    }

    /// True when `cookie` is on the region's list (`FUN_146a27a30`): it is left out only when it
    /// is at least half the region away on an axis, so a NaN distance keeps it.
    fn lists(&self, cookie: &TerrainCookie) -> bool {
        let margin = cookie.larger_radius() * CULL_RADIUS_FACTOR;
        let near = |axis: usize| {
            let away = (cookie.center[axis] - self.center[axis]).abs() - margin;
            !matches!(
                away.partial_cmp(&self.half_width),
                Some(Ordering::Greater | Ordering::Equal)
            )
        };
        near(0) && near(1)
    }

    /// The first sample index and the sample count along `axis` that `cookie` covers: its
    /// centre plus and minus `(larger - inner) / 2 + larger` (`FUN_146a24db0`).
    fn span(&self, cookie: &TerrainCookie, axis: usize) -> (i32, i32) {
        let larger = cookie.larger_radius();
        let reach = (larger - cookie.inner_radius) * HALF + larger;
        let first =
            truncate(((cookie.center[axis] - reach) - self.corner[axis]) * self.samples_per_metre);
        let last =
            truncate(((cookie.center[axis] + reach) - self.corner[axis]) * self.samples_per_metre);
        (first, last.wrapping_sub(first).wrapping_abs())
    }
}

impl HeightGrid {
    /// Rows and columns of the square grid; `None` when the sample count is not a square.
    pub fn edge(&self) -> Option<usize> {
        let edge = self.samples.len().isqrt();
        (edge > 0 && edge * edge == self.samples.len()).then_some(edge)
    }

    /// Stamps the terrain cookies of the capitals of region `region` (its x and y index) into its
    /// raw samples, as the client's region heightmap loader does (`FUN_146a27d60`): the cookies
    /// with a `max_height_blend` over 0, from the lowest centre height to the highest, each
    /// blended into the samples the one before left (`FUN_146a24db0`): the cookie's height,
    /// clamped to 0..`mountain_height` and scaled to 0..65535, mixed by its weight, truncated.
    /// `mountain_height` is the level's `mountainHeight`, the top of its raw range. Rows run
    /// north to south as in [`HeightGrid::samples`].
    pub fn stamp_cookies(
        &mut self,
        region: [u32; 2],
        region_size: f32,
        cookies: &[TerrainCookie],
        mountain_height: f32,
    ) {
        let Some(edge) = self.edge() else {
            return;
        };
        let square = StampSquare::new(region, region_size, edge);
        let grid = NoiseGrid::client();
        let mut ordered: Vec<&TerrainCookie> = cookies
            .iter()
            .filter(|cookie| cookie.max_height_blend > 0.0)
            .collect();
        ordered.sort_by(|a, b| a.center[2].total_cmp(&b.center[2]));
        for cookie in ordered.into_iter().filter(|cookie| square.lists(cookie)) {
            self.stamp_cookie(&square, grid, cookie, mountain_height);
        }
    }

    fn stamp_cookie(
        &mut self,
        square: &StampSquare,
        grid: &NoiseGrid,
        cookie: &TerrainCookie,
        mountain_height: f32,
    ) {
        let ((first_column, columns), (first_row, rows)) =
            (square.span(cookie, 0), square.span(cookie, 1));
        let per_sample = 1.0 / square.edge as f32;
        let blend = if cookie.max_height_blend >= 0.0 {
            min_ss(cookie.max_height_blend, 1.0)
        } else {
            0.0
        };
        let inside = |index: i32| (0..square.edge).contains(&index);
        for row in (0..rows)
            .map(|step| first_row.wrapping_add(step))
            .filter(|&row| inside(row))
        {
            let north =
                (row as f32 + HALF) * per_sample * square.place_width + square.place_corner[1];
            let stored_row = (square.edge - 1 - row) as usize;
            for column in (0..columns)
                .map(|step| first_column.wrapping_add(step))
                .filter(|&column| inside(column))
            {
                let east = (column as f32 + HALF) * per_sample * square.place_width
                    + square.place_corner[0];
                let (height, weight) = cookie.height_and_weight(grid, [east, north], blend);
                let clamped = if height >= LOWEST_HEIGHT {
                    min_ss(mountain_height, height)
                } else {
                    LOWEST_HEIGHT
                };
                let target = truncate(clamped * RAW_UNITS / mountain_height + HALF) as u16;
                let sample = &mut self.samples[stored_row * square.edge as usize + column as usize];
                let change = (i32::from(target) - i32::from(*sample)) as f32;
                *sample = truncate(change * weight + f32::from(*sample)) as u16;
            }
        }
    }
}

impl WorldFile {
    /// Ground height in metres at world position (`x`, `y`). With `n` samples a side over the
    /// region's metres, column = local x x n / size, row = n - 1 - local y x n / size; bilinear
    /// blend of the 4 samples around the point, clamped inside the region. `None` when the level
    /// has no terrain, when `x` or `y` is not finite, or when the point is outside every region
    /// with a square height grid.
    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        if !self.level.has_terrain || !x.is_finite() || !y.is_finite() {
            return None;
        }
        let size = f64::from(self.level.region_size);
        let (x, y) = (f64::from(x), f64::from(y));
        let (region_x, region_y) = ((x / size).floor(), (y / size).floor());
        if region_x < 0.0 || region_y < 0.0 {
            return None;
        }
        let (index_x, index_y) = (region_x as u32, region_y as u32);
        let grid = self
            .regions
            .iter()
            .find(|region| region.x == index_x && region.y == index_y)?
            .heights
            .as_ref()?;
        let edge = grid.edge()?;
        let last_sample = (edge - 1) as f64;
        let samples_per_metre = edge as f64 / size;
        let column = ((x - region_x * size) * samples_per_metre).clamp(0.0, last_sample);
        let row = (last_sample - (y - region_y * size) * samples_per_metre).clamp(0.0, last_sample);
        let column0 = column.floor().min(last_sample - 1.0);
        let row0 = row.floor().min(last_sample - 1.0);
        let (column_weight, row_weight) = (column - column0, row - row0);
        let sample = |column: f64, row: f64| {
            grid.samples
                .get(row as usize * edge + column as usize)
                .map(|&raw| f64::from(raw))
        };
        let blended = sample(column0, row0)? * (1.0 - column_weight) * (1.0 - row_weight)
            + sample(column0 + 1.0, row0)? * column_weight * (1.0 - row_weight)
            + sample(column0, row0 + 1.0)? * (1.0 - column_weight) * row_weight
            + sample(column0 + 1.0, row0 + 1.0)? * column_weight * row_weight;
        Some((blended / HEIGHT_UNITS_PER_METRE) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::{LevelInfo, Region};
    use nw_formats::heightmap::{HEIGHTMAP_SIZE, SMALL_HEIGHTMAP_SIZE};

    /// Index of the last sample in a row or column of the open-world grid.
    const LAST_SAMPLE: f64 = (HEIGHTMAP_SIZE - 1) as f64;

    const REGION_SIZE: f32 = HEIGHTMAP_SIZE as f32;
    /// The test grid is region (1, 0): x from 2048 to 4096, y from 0 to 2048.
    const REGION_X: u32 = 1;
    const ORIGIN_X: f32 = REGION_SIZE;
    const PEAK: u16 = 320;

    /// raw = column + row, so height = (local x + 2047 - local y) / 32 everywhere inside.
    fn linear_grid() -> HeightGrid {
        HeightGrid {
            samples: (0..HEIGHTMAP_SIZE * HEIGHTMAP_SIZE)
                .map(|index| (index / HEIGHTMAP_SIZE + index % HEIGHTMAP_SIZE) as u16)
                .collect(),
        }
    }

    fn world(heights: Option<HeightGrid>, has_terrain: bool) -> WorldFile {
        WorldFile {
            level: LevelInfo {
                region_size: HEIGHTMAP_SIZE as u32,
                grid_width: REGION_X + 1,
                grid_height: 1,
                has_terrain,
                ..LevelInfo::default()
            },
            regions: vec![Region {
                x: REGION_X,
                y: 0,
                heights,
            }],
            ..WorldFile::default()
        }
    }

    fn metres(raw: f64) -> f32 {
        (raw / HEIGHT_UNITS_PER_METRE) as f32
    }

    #[test]
    fn corners_follow_the_row_flip() {
        let world = world(Some(linear_grid()), true);
        // South-west corner: column 0, row 2047.
        assert_eq!(world.height_at(ORIGIN_X, 0.0), Some(metres(LAST_SAMPLE)));
        // North-west sample: column 0, row 0.
        assert_eq!(world.height_at(ORIGIN_X, LAST_SAMPLE as f32), Some(0.0));
    }

    #[test]
    fn inside_points_blend_linearly() {
        let world = world(Some(linear_grid()), true);
        let height = world.height_at(ORIGIN_X + 10.5, 100.25).unwrap();
        assert_eq!(height, metres(10.5 + LAST_SAMPLE - 100.25));
    }

    #[test]
    fn edges_clamp_inside_the_region() {
        let world = world(Some(linear_grid()), true);
        let east_north = world.height_at(ORIGIN_X + REGION_SIZE - 0.1, REGION_SIZE - 0.1);
        assert_eq!(east_north, Some(metres(LAST_SAMPLE)));
    }

    #[test]
    fn bilinear_weights_mix_four_samples() {
        let mut grid = HeightGrid {
            samples: vec![0; HEIGHTMAP_SIZE * HEIGHTMAP_SIZE],
        };
        grid.samples[0] = PEAK;
        let world = world(Some(grid), true);
        // Column 0.5, row 0.5: a quarter of the peak sample.
        let height = world.height_at(ORIGIN_X + 0.5, LAST_SAMPLE as f32 - 0.5);
        assert_eq!(height, Some(metres(f64::from(PEAK) / 4.0)));
    }

    #[test]
    fn no_height_outside_the_grid_or_without_terrain() {
        let world_with_grid = world(Some(linear_grid()), true);
        assert_eq!(world_with_grid.height_at(-1.0, 10.0), None);
        assert_eq!(world_with_grid.height_at(10.0, 10.0), None);
        assert_eq!(world_with_grid.height_at(ORIGIN_X, REGION_SIZE + 1.0), None);
        assert_eq!(world(None, true).height_at(ORIGIN_X, 0.0), None);
        assert_eq!(
            world(Some(linear_grid()), false).height_at(ORIGIN_X, 0.0),
            None
        );
    }

    #[test]
    fn short_grid_gives_no_height() {
        let grid = HeightGrid {
            samples: vec![0; 2],
        };
        assert_eq!(world(Some(grid), true).height_at(ORIGIN_X, 0.0), None);
    }

    /// A cookie at local (100, 100) of the test region, 10 m high, full to 5 m, none from 25 m.
    const COOKIE_LOCAL: f32 = 100.0;
    const COOKIE_HEIGHT: f32 = 10.0;
    const INNER_RADIUS: f32 = 5.0;
    const OUTER_RADIUS: f32 = 25.0;
    /// A feature size that reads finite noise (a feature size of 0 reads NaN).
    const FEATURE_SIZE: f32 = 8.0;
    const REGION: [u32; 2] = [REGION_X, 0];

    fn flat_grid() -> HeightGrid {
        HeightGrid {
            samples: vec![0; HEIGHTMAP_SIZE * HEIGHTMAP_SIZE],
        }
    }

    /// A cookie with no edge noise and no ground noise.
    fn plain_cookie(east: f32, height: f32, inner: f32, outer: f32, blend: f32) -> TerrainCookie {
        TerrainCookie {
            center: [ORIGIN_X + COOKIE_LOCAL + east, COOKIE_LOCAL, height],
            inner_radius: inner,
            outer_radius: outer,
            max_height_blend: blend,
            edge_noise: 0.0,
            edge_noise_feature_size: FEATURE_SIZE,
            ground_noise_scale: 0.0,
        }
    }

    fn stamped(cookies: &[TerrainCookie]) -> WorldFile {
        let mut grid = flat_grid();
        grid.stamp_cookies(REGION, REGION_SIZE, cookies, TERRAIN_MOUNTAIN_HEIGHT);
        world(Some(grid), true)
    }

    /// The height at the sample whose cookie place is `east` metres east of the cookie: the stamp
    /// evaluates a sample one metre east and one metre north of where it stands.
    fn height_where_the_stamp_is_east(world: &WorldFile, east: f32) -> f32 {
        world
            .height_at(ORIGIN_X + COOKIE_LOCAL + east - 1.0, COOKIE_LOCAL - 1.0)
            .unwrap()
    }

    /// The client's raw sample after blending `from` to `height` metres with weight `weight`.
    fn blended(from: u16, height: f32, weight: f32) -> f32 {
        let target = (height * RAW_UNITS / TERRAIN_MOUNTAIN_HEIGHT + HALF) as i32;
        let raw = ((target - i32::from(from)) as f32 * weight + f32::from(from)) as i32;
        metres(f64::from(raw))
    }

    #[test]
    fn a_cookie_sets_its_height_inside_its_inner_radius() {
        let world = stamped(&[plain_cookie(
            0.0,
            COOKIE_HEIGHT,
            INNER_RADIUS,
            OUTER_RADIUS,
            1.0,
        )]);
        assert_eq!(
            height_where_the_stamp_is_east(&world, 0.0),
            blended(0, COOKIE_HEIGHT, 1.0)
        );
        assert_eq!(
            height_where_the_stamp_is_east(&world, INNER_RADIUS),
            blended(0, COOKIE_HEIGHT, 1.0)
        );
        assert_eq!(height_where_the_stamp_is_east(&world, OUTER_RADIUS), 0.0);
        assert_eq!(world.height_at(ORIGIN_X, 0.0), Some(0.0));
    }

    #[test]
    fn between_the_radii_the_weight_is_a_smoothstep() {
        /// 9 m past the inner radius of a 20 m blend: t = 0.45, f = 0.55.
        const PAST_INNER: f32 = 9.0;
        const FULL: f32 = 0.55;
        let world = stamped(&[plain_cookie(
            0.0,
            COOKIE_HEIGHT,
            INNER_RADIUS,
            OUTER_RADIUS,
            1.0,
        )]);
        let weight = (3.0 - (FULL + FULL)) * (FULL * FULL);
        assert_eq!(
            height_where_the_stamp_is_east(&world, INNER_RADIUS + PAST_INNER),
            blended(0, COOKIE_HEIGHT, weight)
        );
    }

    #[test]
    fn the_max_height_blend_scales_the_cookie() {
        const HALF_BLEND: f32 = 0.5;
        let world = stamped(&[plain_cookie(
            0.0,
            COOKIE_HEIGHT,
            INNER_RADIUS,
            OUTER_RADIUS,
            HALF_BLEND,
        )]);
        assert_eq!(
            height_where_the_stamp_is_east(&world, 0.0),
            blended(0, COOKIE_HEIGHT, HALF_BLEND)
        );
    }

    #[test]
    fn overlapping_cookies_blend_in_order_of_height() {
        const SMALL_EAST: f32 = 12.0;
        const SMALL_HEIGHT: f32 = 20.0;
        const SMALL_BLEND: f32 = 0.5;
        // The small, higher cookie comes first; the low wide one is stamped first all the same.
        let world = stamped(&[
            plain_cookie(
                SMALL_EAST,
                SMALL_HEIGHT,
                INNER_RADIUS,
                OUTER_RADIUS,
                SMALL_BLEND,
            ),
            plain_cookie(
                0.0,
                COOKIE_HEIGHT,
                OUTER_RADIUS,
                OUTER_RADIUS + INNER_RADIUS,
                1.0,
            ),
        ]);
        let wide = (COOKIE_HEIGHT * RAW_UNITS / TERRAIN_MOUNTAIN_HEIGHT + HALF) as u16;
        assert_eq!(
            height_where_the_stamp_is_east(&world, SMALL_EAST),
            blended(wide, SMALL_HEIGHT, SMALL_BLEND)
        );
    }

    #[test]
    fn a_cookie_with_no_blend_is_left_out() {
        let world = stamped(&[plain_cookie(
            0.0,
            COOKIE_HEIGHT,
            INNER_RADIUS,
            OUTER_RADIUS,
            0.0,
        )]);
        assert_eq!(world.regions[0].heights, Some(flat_grid()));
    }

    #[test]
    fn a_feature_size_of_zero_blends_the_whole_square_in_full() {
        // The stamp square reaches (outer - inner) / 2 + outer = 35 m; at 30 m east the weight is
        // full, not none.
        const PAST_OUTER: f32 = 30.0;
        let mut cookie = plain_cookie(0.0, COOKIE_HEIGHT, INNER_RADIUS, OUTER_RADIUS, 1.0);
        assert_eq!(
            height_where_the_stamp_is_east(&stamped(&[cookie]), PAST_OUTER),
            0.0
        );
        cookie.edge_noise_feature_size = 0.0;
        assert_eq!(
            height_where_the_stamp_is_east(&stamped(&[cookie]), PAST_OUTER),
            blended(0, COOKIE_HEIGHT, 1.0)
        );
    }

    #[test]
    fn the_ground_noise_moves_the_cookie_height_by_at_most_its_scale() {
        // Self-computed by this port at the cookie's centre (not a retail value).
        const NOISE_HEIGHT: f32 = 10.1875;
        let mut cookie = plain_cookie(0.0, COOKIE_HEIGHT, INNER_RADIUS, OUTER_RADIUS, 1.0);
        cookie.ground_noise_scale = CLIENT_DEFAULT_GROUND_NOISE_SCALE;
        let height = height_where_the_stamp_is_east(&stamped(&[cookie]), 0.0);
        assert!((height - COOKIE_HEIGHT).abs() <= CLIENT_DEFAULT_GROUND_NOISE_SCALE);
        assert_eq!(height, NOISE_HEIGHT);
    }

    #[test]
    fn samples_rescale_to_the_open_world_scale() {
        const RAW: u16 = 1274;
        assert_eq!(rescaled_sample(RAW, TERRAIN_MOUNTAIN_HEIGHT), RAW);
        // FTUE raw 1274 / 64 = 19.9 m, stored as 637 at 32 units per metre.
        assert_eq!(rescaled_sample(RAW, FTUE_MOUNTAIN_HEIGHT), RAW / 2);
    }

    #[test]
    fn a_small_grid_covers_its_own_region_size() {
        let edge = SMALL_HEIGHTMAP_SIZE;
        let grid = HeightGrid {
            samples: (0..edge * edge)
                .map(|index| (index / edge + index % edge) as u16)
                .collect(),
        };
        let world = WorldFile {
            level: LevelInfo {
                region_size: edge as u32,
                grid_width: 1,
                grid_height: 1,
                has_terrain: true,
                ..LevelInfo::default()
            },
            regions: vec![Region {
                x: 0,
                y: 0,
                heights: Some(grid),
            }],
            ..WorldFile::default()
        };
        let last = (edge - 1) as f64;
        // Column 10.5, row last - 100.25.
        assert_eq!(
            world.height_at(10.5, 100.25),
            Some(metres(10.5 + last - 100.25))
        );
        assert_eq!(world.height_at(edge as f32 + 1.0, 0.0), None);
    }

    #[test]
    fn positions_that_are_not_finite_give_no_height() {
        let world = world(Some(linear_grid()), true);
        assert_eq!(world.height_at(f32::NAN, 10.0), None);
        assert_eq!(world.height_at(ORIGIN_X, f32::NAN), None);
        assert_eq!(world.height_at(f32::INFINITY, 10.0), None);
        assert_eq!(world.height_at(ORIGIN_X, f32::NEG_INFINITY), None);
    }
}
