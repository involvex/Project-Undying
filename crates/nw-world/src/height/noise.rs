// SPDX-License-Identifier: AGPL-3.0-or-later
//! The noise of the client's terrain cookies (`NewWorld.exe`, Observed in its code): one square
//! grid of 4D OpenSimplex noise on a torus (`FUN_146a0f5d0`, filled by `FUN_146a05060`), read with
//! a wrapping bilinear filter (`FUN_146a2ae00`) and summed over octaves (`FUN_146a036a0`).
//!
//! The arithmetic follows the client's machine code step by step in `f32` (the grid fill in
//! `f64`), because the cookie stamp keeps its rounding: the heights are written as 16-bit samples.

use std::sync::OnceLock;

/// Rows and columns of the client's noise grid (`FUN_146a0f5d0`: `0x400`).
pub const NOISE_GRID_SIZE: usize = 1024;
/// Seed of the grid's noise (`FUN_146a0f5d0`: `0x12e3e`).
pub const NOISE_GRID_SEED: i64 = 77_374;
/// Base frequency of the grid's noise (`FUN_146a0f5d0`: `6.0`).
const NOISE_GRID_FREQUENCY: f32 = 6.0;
/// Weight of the grid's second octave, at twice the frequency (`DAT_1484b7860`).
const SECOND_OCTAVE_WEIGHT: f64 = 0.3;
/// Frequency factor of the grid's third octave (`DAT_147efd108`).
const THIRD_OCTAVE_FACTOR: f32 = 4.0;
/// Weight of the grid's third octave (`DAT_147f41100`).
const THIRD_OCTAVE_WEIGHT: f64 = 0.1;
/// A full turn as the client keeps it: the `f32` 2 pi widened to `f64` (`DAT_148573938`).
const CLIENT_TURN: f64 = std::f32::consts::TAU as f64;

/// The noise's place scale in the grid (`DAT_147fd78d0`).
const PLACE_SCALE: f32 = 0.15;
/// The half-texel shift of a grid read, divided by the grid size (`DAT_147f411ac`).
const HALF_TEXEL_SHIFT: f32 = -0.5;
/// Octaves after the first in [`NoiseGrid::fbm`] (`FUN_146a036a0`: 9).
const FBM_EXTRA_OCTAVES: usize = 9;
/// Place factor from one octave to the next (`DAT_14857392c`).
const FBM_LACUNARITY: f32 = 2.07;

/// 4D OpenSimplex stretch constant `(1 / sqrt(5) - 1) / 4` (`DAT_1484b7a18`).
const STRETCH_4D: f64 = -0.138_196_601_125_011;
/// 4D OpenSimplex squish constant `(sqrt(5) - 1) / 4` (`DAT_1484b7868`).
const SQUISH_4D: f64 = 0.309_016_994_374_947;
/// The client multiplies the noise sum by this (`DAT_1484b7818`, `1 / 30`).
const NORM_RECIPROCAL_4D: f64 = 1.0 / 30.0;
/// Squared radius of a lattice point's contribution.
const CONTRIBUTION_RADIUS_SQUARED: f64 = 2.0;
/// Every axis bit of a cell corner.
const ALL_AXES: u8 = 0b1111;
/// Corners summed in the region next to a corner of the cell: that corner and its 4 neighbours.
const CORNER_REGION_LOW: [u8; 5] = [0b0000, 0b0001, 0b0010, 0b0100, 0b1000];
const CORNER_REGION_HIGH: [u8; 5] = [0b1110, 0b1101, 0b1011, 0b0111, 0b1111];
/// Corners summed in the middle regions of the cell: 4 corners of one axis bit (low) or of three
/// (high), then the 6 corners of two.
const MIDDLE_REGION_LOW: [u8; 10] = [
    0b0001, 0b0010, 0b0100, 0b1000, 0b0011, 0b0101, 0b1001, 0b0110, 0b1010, 0b1100,
];
const MIDDLE_REGION_HIGH: [u8; 10] = [
    0b1110, 0b1101, 0b1011, 0b0111, 0b0011, 0b0101, 0b1001, 0b0110, 0b1010, 0b1100,
];
/// Lattice points outside the cell that every region adds.
const EXTRA_VERTICES: usize = 3;
/// Highest corner sum of the low corner region, lowest of the high one.
const LOW_CORNER_REGION_LIMIT: f64 = 1.0;
const HIGH_CORNER_REGION_LIMIT: f64 = 3.0;
/// Corner sum that splits the middle of the cell into its low and high halves.
const MIDDLE_SPLIT: f64 = 2.0;
/// Score of the cell's own corner in a corner region: this minus the corner sum.
const LOW_CORNER_SCORE_BASE: f64 = 1.0;
const HIGH_CORNER_SCORE_BASE: f64 = 4.0;
/// Score of a one-bit corner in a middle region: this minus the corner sum plus its axis.
const LOW_MIDDLE_SCORE_BASE: f64 = 2.0;
const HIGH_MIDDLE_SCORE_BASE: f64 = 3.0;
/// The lattice step of an extra vertex one cell below or two cells above the cell's origin.
const STEP_BELOW: i32 = -1;
const STEP_TWO_ABOVE: i32 = 2;
/// The pairs of axes that each middle region scores first, each against its complement.
const MIDDLE_PAIRS: [u8; 3] = [0b0011, 0b0101, 0b1001];
/// Entries of the permutation table.
const PERMUTATION_SIZE: usize = 256;
/// Mask of a permutation index.
const PERMUTATION_MASK: i32 = 0xff;
/// Mask that keeps a gradient index on a multiple of 4 (`FUN_146a03600`: `& 0xfc`).
const GRADIENT_INDEX_MASK: i32 = 0xfc;
/// Gradient components: one axis 3, the others 1, signs from the gradient row (`DAT_14856dc70`).
const GRADIENT_MAJOR: f64 = 3.0;
const GRADIENT_MINOR: f64 = 1.0;
/// Axes of the 4D noise.
const AXES: usize = 4;
/// Multiplier and increment of the seeding LCG (`FUN_146a21bb0`).
const SEED_MULTIPLIER: i64 = 6_364_136_223_846_793_005;
const SEED_INCREMENT: i64 = 1_442_695_040_888_963_407;
/// LCG steps before the shuffle.
const SEED_WARMUP_STEPS: usize = 3;
/// Added to the seed before each shuffle pick.
const SEED_PICK_OFFSET: i64 = 31;

/// `cvttss2si`: truncation toward zero, `i32::MIN` for NaN and values out of range.
pub(crate) fn truncate(value: f32) -> i32 {
    const LIMIT: f32 = 2_147_483_648.0;
    if value.is_nan() || !(-LIMIT..LIMIT).contains(&value) {
        i32::MIN
    } else {
        value as i32
    }
}

/// The client's `floor` of a grid coordinate (`FUN_146a2ae00`): truncation, minus one for a
/// negative value with a fraction, truncated again.
fn floor_coordinate(value: f32) -> i32 {
    let truncated = truncate(value);
    let floored = if truncated != i32::MIN && truncated as f32 != value {
        (truncated - i32::from(value.is_sign_negative())) as f32
    } else {
        value
    };
    truncate(floored)
}

/// The half of the 4D cell a place lies in: the half next to its origin corner, or the half next
/// to its far corner, where the legacy algorithm mirrors every choice.
#[derive(Clone, Copy)]
enum CellHalf {
    Low,
    High,
}

impl CellHalf {
    /// Whether a vertex with `score` is closer to the place than one with `other`.
    fn closer(self, score: f64, other: f64) -> bool {
        match self {
            CellHalf::Low => score > other,
            CellHalf::High => score < other,
        }
    }

    /// A lattice offset chosen in the low half's frame, placed in this half.
    fn placed(self, offset: [i32; AXES]) -> [i32; AXES] {
        match self {
            CellHalf::Low => offset,
            CellHalf::High => offset.map(|step| 1 - step),
        }
    }
}

/// One of the two vertices the legacy algorithm keeps as closest to the place: its score, its
/// corner (one bit per axis, in the low half's frame) and whether it is a corner of two axes.
#[derive(Clone, Copy)]
struct Closest {
    score: f64,
    corner: u8,
    of_two_axes: bool,
}

/// The two closest vertices after `candidate` challenged the farther of them.
fn challenged(half: CellHalf, [first, second]: [Closest; 2], candidate: Closest) -> [Closest; 2] {
    let second_is_closer = half.closer(second.score, first.score);
    if !second_is_closer && half.closer(candidate.score, second.score) {
        [first, candidate]
    } else if second_is_closer && half.closer(candidate.score, first.score) {
        [candidate, second]
    } else {
        [first, second]
    }
}

/// The lattice offset of a cell corner.
fn corner_offset(corner: u8) -> [i32; AXES] {
    std::array::from_fn(|axis| i32::from(corner >> axis & 1))
}

/// The axes that `corner` does not hold, from the first.
fn missing_axes(corner: u8) -> impl Iterator<Item = usize> {
    (0..AXES).filter(move |&axis| corner >> axis & 1 == 0)
}

/// The offset of `corner` with `axis` one step below the cell.
fn below_on(corner: u8, axis: usize) -> [i32; AXES] {
    let mut offset = corner_offset(corner);
    offset[axis] = STEP_BELOW;
    offset
}

/// The offset two steps along the first axis of `corner`.
fn two_above_on(corner: u8) -> [i32; AXES] {
    let mut offset = [0; AXES];
    offset[corner.trailing_zeros() as usize] = STEP_TWO_ABOVE;
    offset
}

/// The three lattice points outside the cell that the legacy algorithm adds, from the two
/// closest vertices, in the low half's frame.
fn extra_vertices(
    corner_region: bool,
    origin_is_closest: bool,
    half: CellHalf,
    [first, second]: [Closest; 2],
) -> [[i32; AXES]; EXTRA_VERTICES] {
    let mut extras = [[0; AXES]; EXTRA_VERTICES];
    let mut count = 0;
    let mut add = |offset| {
        extras[count] = offset;
        count += 1;
    };
    let joined = first.corner | second.corner;
    if corner_region && origin_is_closest {
        let corner = if half.closer(second.score, first.score) {
            second.corner
        } else {
            first.corner
        };
        missing_axes(corner).for_each(|axis| add(below_on(corner, axis)));
    } else if corner_region {
        add(corner_offset(joined));
        missing_axes(joined).for_each(|axis| add(below_on(joined, axis)));
    } else if first.of_two_axes && second.of_two_axes {
        add(corner_offset(joined));
        add(below_on(joined, joined.trailing_ones() as usize));
        add(two_above_on(first.corner & second.corner));
    } else if !first.of_two_axes && !second.of_two_axes {
        missing_axes(joined).for_each(|axis| add(below_on(joined, axis)));
        add([0; AXES]);
    } else {
        let (pair, single) = if first.of_two_axes {
            (first, second)
        } else {
            (second, first)
        };
        missing_axes(pair.corner).for_each(|axis| add(below_on(pair.corner, axis)));
        add(two_above_on(single.corner));
    }
    extras.map(|offset| half.placed(offset))
}

/// The lattice offsets whose contributions the legacy algorithm sums for a place at `inside` in
/// its cell: the corners of its region, then three extra vertices.
fn lattice_vertices(inside: [f64; AXES]) -> (&'static [u8], [[i32; AXES]; EXTRA_VERTICES]) {
    let corner_sum = inside[0] + inside[1] + inside[2] + inside[3];
    let single = |base: f64, axis: usize| Closest {
        score: base - corner_sum + inside[axis],
        corner: 1 << axis,
        of_two_axes: false,
    };
    if corner_sum <= LOW_CORNER_REGION_LIMIT || corner_sum >= HIGH_CORNER_REGION_LIMIT {
        let (half, corners, origin_score) = if corner_sum <= LOW_CORNER_REGION_LIMIT {
            (
                CellHalf::Low,
                &CORNER_REGION_LOW,
                LOW_CORNER_SCORE_BASE - corner_sum,
            )
        } else {
            (
                CellHalf::High,
                &CORNER_REGION_HIGH,
                HIGH_CORNER_SCORE_BASE - corner_sum,
            )
        };
        let axis_vertex = |axis: usize| Closest {
            score: inside[axis],
            corner: 1 << axis,
            of_two_axes: true,
        };
        let closest = (2..AXES).fold([axis_vertex(0), axis_vertex(1)], |closest, axis| {
            challenged(half, closest, axis_vertex(axis))
        });
        let origin_is_closest = half.closer(origin_score, closest[0].score)
            || half.closer(origin_score, closest[1].score);
        return (
            corners,
            extra_vertices(true, origin_is_closest, half, closest),
        );
    }
    let (half, corners, single_base) = if corner_sum > MIDDLE_SPLIT {
        (CellHalf::High, &MIDDLE_REGION_HIGH, HIGH_MIDDLE_SCORE_BASE)
    } else {
        (CellHalf::Low, &MIDDLE_REGION_LOW, LOW_MIDDLE_SCORE_BASE)
    };
    let axes_sum = |corner: u8| {
        (0..AXES)
            .filter(|&axis| corner >> axis & 1 == 1)
            .map(|axis| inside[axis])
            .sum::<f64>()
    };
    let pair_vertex = |corner: u8| {
        let (own, other) = (axes_sum(corner), axes_sum(ALL_AXES ^ corner));
        let (score, corner) = if half.closer(own, other) {
            (own, corner)
        } else {
            (other, ALL_AXES ^ corner)
        };
        Closest {
            score,
            corner,
            of_two_axes: true,
        }
    };
    let [first_pair, second_pair, third_pair] = MIDDLE_PAIRS.map(pair_vertex);
    let closest = (0..AXES).fold(
        challenged(half, [first_pair, second_pair], third_pair),
        |closest, axis| challenged(half, closest, single(single_base, axis)),
    );
    (corners, extra_vertices(false, false, half, closest))
}

/// Legacy 4D OpenSimplex noise with the permutation of one seed.
struct OpenSimplex4 {
    permutation: [u8; PERMUTATION_SIZE],
}

impl OpenSimplex4 {
    /// The permutation of `seed` (`FUN_146a21bb0`, the public algorithm's seeding).
    fn seeded(seed: i64) -> Self {
        let step = |state: i64| {
            state
                .wrapping_mul(SEED_MULTIPLIER)
                .wrapping_add(SEED_INCREMENT)
        };
        let mut source: [u8; PERMUTATION_SIZE] = std::array::from_fn(|index| index as u8);
        let mut permutation = [0; PERMUTATION_SIZE];
        let mut state = (0..SEED_WARMUP_STEPS).fold(seed, |state, _| step(state));
        for index in (0..PERMUTATION_SIZE).rev() {
            state = step(state);
            let span = index as i64 + 1;
            let pick = state.wrapping_add(SEED_PICK_OFFSET) % span;
            let pick = (if pick < 0 { pick + span } else { pick }) as usize;
            permutation[index] = source[pick];
            source[pick] = source[index];
        }
        Self { permutation }
    }

    /// The gradient dot product of lattice point `lattice` with displacement `delta`
    /// (`FUN_146a03600`).
    fn extrapolate(&self, lattice: [i32; AXES], delta: [f64; AXES]) -> f64 {
        let entry = |index: i32| i32::from(self.permutation[(index & PERMUTATION_MASK) as usize]);
        let hash = entry(
            entry(entry(entry(lattice[0]).wrapping_add(lattice[1])).wrapping_add(lattice[2]))
                .wrapping_add(lattice[3]),
        );
        let gradient = (hash & GRADIENT_INDEX_MASK) as usize / AXES;
        let component = |axis: usize| {
            let size = if gradient % AXES == axis {
                GRADIENT_MAJOR
            } else {
                GRADIENT_MINOR
            };
            if (gradient / AXES) >> axis & 1 == 1 {
                -size
            } else {
                size
            }
        };
        component(0) * delta[0]
            + component(1) * delta[1]
            + component(2) * delta[2]
            + component(3) * delta[3]
    }

    /// The noise at (`x`, `y`, `z`, `w`) (`FUN_146a1e240`): over the lattice points of the place's
    /// region of its cell (the legacy algorithm's choice), the sum of `attn^4 * gradient . delta`
    /// with `attn = 2 - |delta|^2 > 0`, times 1/30.
    fn eval(&self, x: f64, y: f64, z: f64, w: f64) -> f64 {
        let place = [x, y, z, w];
        let stretch = (x + y + z + w) * STRETCH_4D;
        let stretched: [f64; AXES] = std::array::from_fn(|axis| place[axis] + stretch);
        let base: [i32; AXES] = std::array::from_fn(|axis| stretched[axis].floor() as i32);
        let inside = std::array::from_fn(|axis| stretched[axis] - f64::from(base[axis]));
        let squish = f64::from(base.iter().sum::<i32>()) * SQUISH_4D;
        let origin: [f64; AXES] =
            std::array::from_fn(|axis| place[axis] - (f64::from(base[axis]) + squish));
        let (corners, extras) = lattice_vertices(inside);
        let value = corners
            .iter()
            .map(|&corner| corner_offset(corner))
            .chain(extras)
            .map(|offset| self.contribution(base, origin, offset))
            .fold(0.0, |value, contribution| value + contribution);
        value * NORM_RECIPROCAL_4D
    }

    /// The contribution of the lattice point at `offset` from the cell's origin corner `base`,
    /// for a place `origin` from that corner.
    fn contribution(&self, base: [i32; AXES], origin: [f64; AXES], offset: [i32; AXES]) -> f64 {
        let shift = f64::from(offset.iter().sum::<i32>()) * SQUISH_4D;
        let delta: [f64; AXES] =
            std::array::from_fn(|axis| origin[axis] - (f64::from(offset[axis]) + shift));
        let attn = CONTRIBUTION_RADIUS_SQUARED
            - delta[0] * delta[0]
            - delta[1] * delta[1]
            - delta[2] * delta[2]
            - delta[3] * delta[3];
        if attn > 0.0 {
            let lattice = std::array::from_fn(|axis| base[axis] + offset[axis]);
            let squared = attn * attn;
            squared * squared * self.extrapolate(lattice, delta)
        } else {
            0.0
        }
    }
}

/// The client's cookie noise grid: `size` x `size` values from -1 to 1, row `j` at the torus angle
/// `2 pi j / size` of the noise's second and fourth axes, column `i` of its first and third.
pub struct NoiseGrid {
    size: usize,
    values: Vec<f32>,
}

impl NoiseGrid {
    /// The grid every cookie of the client reads.
    pub fn client() -> &'static NoiseGrid {
        static GRID: OnceLock<NoiseGrid> = OnceLock::new();
        GRID.get_or_init(|| {
            NoiseGrid::filled(NOISE_GRID_SIZE, NOISE_GRID_SEED, NOISE_GRID_FREQUENCY)
        })
    }

    /// The grid fill of `FUN_146a05060`: `n(f) + 0.3 n(2 f) + 0.1 n(4 f)` of 4D noise on a torus
    /// of radius `f / 2 pi`, then scaled from its minimum and maximum (both starting at 0) to -1..1.
    fn filled(size: usize, seed: i64, frequency: f32) -> Self {
        let noise = OpenSimplex4::seeded(seed);
        let radius = 1.0 / CLIENT_TURN;
        let step = 1.0 / size as f64;
        let frequencies = [
            f64::from(frequency),
            f64::from(frequency + frequency),
            f64::from(frequency * THIRD_OCTAVE_FACTOR),
        ];
        let on_torus = |frequency: f64, (sin_i, cos_i): (f64, f64), (sin_j, cos_j): (f64, f64)| {
            noise.eval(
                cos_i * frequency * radius,
                cos_j * frequency * radius,
                sin_i * frequency * radius,
                sin_j * frequency * radius,
            )
        };
        let angles: Vec<(f64, f64)> = (0..size)
            .map(|index| (index as f64 * step * CLIENT_TURN).sin_cos())
            .collect();
        let mut sums = Vec::with_capacity(size * size);
        let (mut lowest, mut highest) = (0.0_f64, 0.0_f64);
        for &row in &angles {
            for &column in &angles {
                let mut sum = on_torus(frequencies[0], column, row);
                sum += on_torus(frequencies[1], column, row) * SECOND_OCTAVE_WEIGHT;
                sum += on_torus(frequencies[2], column, row) * THIRD_OCTAVE_WEIGHT;
                if sum > highest {
                    highest = sum;
                }
                if sum < lowest {
                    lowest = sum;
                }
                sums.push(sum);
            }
        }
        let scale = 1.0 / (highest - lowest);
        let values = sums
            .into_iter()
            .map(|sum| ((sum - lowest) * (scale + scale) - 1.0) as f32)
            .collect();
        Self { size, values }
    }

    /// Rows and columns of the grid.
    #[cfg(test)]
    fn size(&self) -> usize {
        self.size
    }

    /// The value at column `column`, row `row`.
    #[cfg(test)]
    fn value(&self, column: usize, row: usize) -> f32 {
        self.values[row * self.size + column]
    }

    /// The wrapping bilinear read at texture place (`u`, `v`) (`FUN_146a2ae00`): a negative cell
    /// index reads cell 0.
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        let size = self.size as i32;
        let (x, y) = (size as f32 * u, size as f32 * v);
        let (column, row) = (floor_coordinate(x), floor_coordinate(y));
        let (along_x, along_y) = (x - column as f32, y - row as f32);
        let wrap = |index: i32| if index < 0 { 0 } else { index % size };
        let at = |column: i32, row: i32| self.values[(size * wrap(row) + wrap(column)) as usize];
        let low = at(column, row);
        let high = at(column, row.wrapping_add(1));
        let near = (at(column.wrapping_add(1), row) - low) * along_x + low;
        let far = (at(column.wrapping_add(1), row.wrapping_add(1)) - high) * along_x + high;
        (far - near) * along_y + near
    }

    /// The read at world-scaled place (`x`, `y`): times 0.15, with the half-texel shift.
    pub fn sample_place(&self, x: f32, y: f32) -> f32 {
        let shift = HALF_TEXEL_SHIFT / self.size as f32;
        self.sample(x * PLACE_SCALE + shift, y * PLACE_SCALE + shift)
    }

    /// Fractal sum of 10 reads (`FUN_146a036a0`): each octave at 2.07 times the place of the one
    /// before and `jaggedness` times its weight, divided by the sum of the weights.
    pub fn fbm(&self, x: f32, y: f32, jaggedness: f32) -> f32 {
        let (mut x, mut y) = (x, y);
        let mut value = self.sample_place(x, y);
        let (mut weight, mut weights) = (1.0_f32, 1.0_f32);
        for _ in 0..FBM_EXTRA_OCTAVES {
            x *= FBM_LACUNARITY;
            y *= FBM_LACUNARITY;
            weight *= jaggedness;
            let read = self.sample_place(x, y);
            weights += weight;
            value += read * weight;
        }
        value / weights
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Half of a texel.
    const HALF: f32 = 0.5;

    /// Grid values computed by this port (self-computed, not retail data). The client's own fill
    /// function, run on the same seed, gives the same bits at these places.
    const FIXED_VALUES: [(usize, usize, u32); 5] = [
        (0, 0, 0xbf2d_6c23),
        (1, 0, 0xbf2d_47a3),
        (0, 1, 0xbf2c_f8e3),
        (512, 300, 0xbefa_0ada),
        (1023, 1023, 0xbf2d_f399),
    ];
    /// The first entries of the permutation of the client's seed (self-computed by this port).
    const FIRST_PERMUTATION_ENTRIES: [u8; 8] = [192, 4, 12, 128, 164, 10, 234, 144];
    /// The lowest and highest value of a filled grid.
    const LOWEST_VALUE: f32 = -1.0;
    const HIGHEST_VALUE: f32 = 1.0;

    #[test]
    fn the_client_grid_is_1024_values_square() {
        let grid = NoiseGrid::client();
        assert_eq!(grid.size(), NOISE_GRID_SIZE);
        assert_eq!(grid.values.len(), NOISE_GRID_SIZE * NOISE_GRID_SIZE);
    }

    #[test]
    fn the_client_seed_gives_its_permutation() {
        let noise = OpenSimplex4::seeded(NOISE_GRID_SEED);
        assert_eq!(
            noise.permutation[..FIRST_PERMUTATION_ENTRIES.len()],
            FIRST_PERMUTATION_ENTRIES
        );
    }

    #[test]
    fn the_client_grid_spans_minus_one_to_one() {
        let values = &NoiseGrid::client().values;
        let lowest = values.iter().copied().fold(f32::INFINITY, f32::min);
        let highest = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        assert_eq!((lowest, highest), (LOWEST_VALUE, HIGHEST_VALUE));
    }

    #[test]
    fn the_client_grid_keeps_its_fixed_values() {
        let grid = NoiseGrid::client();
        for (column, row, bits) in FIXED_VALUES {
            assert_eq!(
                grid.value(column, row).to_bits(),
                bits,
                "column {column} row {row}"
            );
        }
    }

    #[test]
    fn a_read_on_a_grid_point_gives_its_value_and_between_two_points_their_mean() {
        let grid = NoiseGrid::client();
        let size = NOISE_GRID_SIZE as f32;
        let (column, row) = (512, 300);
        let (u, v) = (column as f32 / size, row as f32 / size);
        assert_eq!(grid.sample(u, v), grid.value(column, row));
        let between = grid.sample(u + HALF / size, v);
        let mean = (grid.value(column, row) + grid.value(column + 1, row)) * HALF;
        assert!((between - mean).abs() <= f32::EPSILON, "{between} {mean}");
    }

    #[test]
    fn a_read_past_the_last_column_wraps_to_the_first() {
        let grid = NoiseGrid::client();
        let row = 300;
        let v = row as f32 / NOISE_GRID_SIZE as f32;
        assert_eq!(grid.sample(1.0, v), grid.value(0, row));
    }

    #[test]
    fn a_fractal_sum_without_jaggedness_is_its_first_read() {
        let grid = NoiseGrid::client();
        let (x, y) = (123.25, -45.5);
        assert_eq!(grid.fbm(x, y, 0.0), grid.sample_place(x, y));
    }

    #[test]
    fn the_seed_shuffles_every_byte_once() {
        let noise = OpenSimplex4::seeded(NOISE_GRID_SEED);
        let mut seen = noise.permutation.to_vec();
        seen.sort_unstable();
        assert!(
            seen.iter()
                .enumerate()
                .all(|(index, &value)| index == value as usize)
        );
    }
}
