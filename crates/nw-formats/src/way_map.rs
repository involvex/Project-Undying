// SPDX-License-Identifier: MIT OR Apache-2.0
//! The way map of a level for the light client bot: where a player can stand and step, on a grid,
//! as a player sees it from the ground, the walls, the water and the roads of the client's own
//! level data. Deep water has a floor too: where the feet of a swimmer are.
//! `content-tool way-map` writes it.
//!
//! Each cell holds its floors, lowest first, each with the directions in which a player walks
//! from it to the next cell. A step leads to the floor of the next cell that is nearest in
//! height ([`WayMap::next`]). A climb leads up an edge that a player gets over with the jump and
//! the forward key ([`WayMap::climb`]).
//!
//! A door that a player passes by its use ([`WayDoor`]) joins two places that no step joins, and
//! so does a jump pad ([`WayPad`]). A narrow opening that lies between the middles of the cells
//! joins two floors as well ([`WayGap`]). The floors that a gate of the level script gives a
//! player once it is open, as the light bridges, are held by that gate ([`HeldFloors`]).
//!
//! The file is [`WAY_MAP_MAGIC`], [`WAY_MAP_VERSION`], then a zlib stream: the number of doors,
//! and per door its id, its name ([`DoorName`]), its place and the places on its two sides; the
//! number of jump pads, and per pad its place, the number of its landings and each of them; then
//! the cell size, the number of chunks, and per chunk its column and row, the number of floors of
//! each cell, row by row from the south, and the floors (height in decimetres, step bits, climb
//! bits, [`GroundKind`]); then the number of floors with gaps, and per floor its cell, its index,
//! the number of its gaps, and per gap the cell and the index of the floor it leads to, the
//! number of its corners and each of them; then the number of gates that hold floors, and per
//! gate the length of its name, its name (UTF-8), the number of its floors and each of them (cell
//! and index). All numbers are little-endian.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use thiserror::Error;

/// The first 4 bytes of a way map file.
pub const WAY_MAP_MAGIC: [u8; 4] = *b"NWWY";
/// The version of the file format.
pub const WAY_MAP_VERSION: u16 = 8;
/// Cells on a side of a chunk.
pub const CHUNK_SIDE: usize = 32;
/// Cells of a chunk.
const CHUNK_CELLS: usize = CHUNK_SIDE * CHUNK_SIDE;
/// The most floors a cell holds.
pub const MAX_FLOORS: usize = 8;
/// The height units in one metre.
const HEIGHT_UNITS_PER_M: f32 = 10.0;
/// The eight steps to the next cells, column and row; a floor's step bit `n` is step `n`.
pub const STEPS: [[i32; 2]; 8] = [
    [1, 0],
    [1, 1],
    [0, 1],
    [-1, 1],
    [-1, 0],
    [-1, -1],
    [0, -1],
    [1, -1],
];
/// The highest edge that a player walks up with no key, m (the client's player script: the
/// condition `FUN_142407b90` starts the automatic step-up for an edge of 0.4 to 0.65 m).
pub const AUTO_STEP_UP_M: f32 = 0.65;
/// The highest edge that a player climbs, m (the client's `slices/player.dynamicslice`,
/// `m_mantlingMaxDetectionHeight`).
pub const MAX_CLIMB_M: f32 = 3.0;
/// Half a cell.
const HALF: f32 = 0.5;

/// Why a way map does not read.
#[derive(Debug, Error)]
pub enum WayMapError {
    /// The bytes end early or the compressed part is not valid.
    #[error("the way map does not read: {0}")]
    Io(#[from] io::Error),
    /// The file is no way map of this version.
    #[error("no way map of version {WAY_MAP_VERSION}")]
    NotAWayMap,
    /// No ground has the kind of this byte.
    #[error("no ground kind {0}")]
    GroundKind(u8),
    /// No door has the name of this byte.
    #[error("no door name {0}")]
    DoorName(u8),
    /// A chunk comes twice.
    #[error("the chunk {0:?} comes twice")]
    ChunkTwice([u16; 2]),
    /// The name of a gate is no UTF-8.
    #[error("the name of a gate is no UTF-8")]
    GateName,
}

/// A cell: its column (east) and row (north).
pub type Cell = [i32; 2];

/// What a floor is of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum GroundKind {
    /// Ground or a solid with no road.
    #[default]
    Land = 0,
    /// A road.
    Road = 1,
    /// Water in which a player swims.
    Water = 2,
}

impl GroundKind {
    /// Every kind.
    const ALL: [Self; 3] = [Self::Land, Self::Road, Self::Water];

    /// The kind of the byte `code` of the file.
    fn of(code: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| *kind as u8 == code)
    }
}

/// One floor of a cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Floor {
    /// The height, [`HEIGHT_UNITS_PER_M`] to a metre.
    height: i16,
    /// The steps a player can walk from here, bit `n` for [`STEPS`] `n`.
    pub steps: u8,
    /// The climbs up an edge from here, bit `n` toward [`STEPS`] `n`.
    pub climbs: u8,
    /// What it is of.
    pub kind: GroundKind,
}

impl Floor {
    /// This floor with the steps `steps`.
    #[must_use]
    pub const fn with_steps(self, steps: u8) -> Self {
        Self { steps, ..self }
    }

    /// This floor with the climbs `climbs`.
    #[must_use]
    pub const fn with_climbs(self, climbs: u8) -> Self {
        Self { climbs, ..self }
    }

    /// A floor at `height_m` with no steps yet.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a level lies within the i16 range of decimetres; the cast saturates"
    )]
    pub fn at(height_m: f32, kind: GroundKind) -> Self {
        Self {
            height: (height_m * HEIGHT_UNITS_PER_M).round() as i16,
            steps: 0,
            climbs: 0,
            kind,
        }
    }

    /// The height, m.
    pub fn height_m(self) -> f32 {
        f32::from(self.height) / HEIGHT_UNITS_PER_M
    }
}

/// A floor of the map: its cell and its place among the cell's floors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FloorRef {
    /// The cell.
    pub cell: Cell,
    /// The index among the floors of the cell.
    pub floor: u8,
}

/// The floors of [`CHUNK_SIDE`] times [`CHUNK_SIDE`] cells, and the gaps that start at them.
#[derive(Debug, Clone, PartialEq)]
struct Chunk {
    /// Where the floors of each cell start, and the end of the last.
    starts: Vec<u16>,
    floors: Vec<Floor>,
    /// By the floor they start at.
    gaps: BTreeMap<FloorRef, Vec<WayGap>>,
}

impl Chunk {
    /// A chunk with no floor.
    fn empty() -> Self {
        Self {
            starts: vec![0; CHUNK_CELLS + 1],
            floors: Vec::new(),
            gaps: BTreeMap::new(),
        }
    }

    fn range(&self, cell: usize) -> std::ops::Range<usize> {
        usize::from(self.starts[cell])..usize::from(self.starts[cell + 1])
    }

    /// The floor count of each cell.
    fn counts(&self) -> impl Iterator<Item = u8> + '_ {
        (0..CHUNK_CELLS).map(|cell| u8::try_from(self.range(cell).len()).unwrap_or(u8::MAX))
    }

    /// Writes the floors as the file holds them: the floor count of each cell, then the floors.
    fn write(&self, out: &mut impl Write) -> io::Result<()> {
        out.write_all(&self.counts().collect::<Vec<_>>())?;
        for floor in &self.floors {
            let [low, high] = floor.height.to_le_bytes();
            out.write_all(&[low, high, floor.steps, floor.climbs, floor.kind as u8])?;
        }
        Ok(())
    }

    /// Reads the floors that [`Chunk::write`] wrote.
    fn read(stream: &mut impl Read) -> Result<Self, WayMapError> {
        let starts = starts_of(&array::<CHUNK_CELLS>(stream)?);
        let count = starts.last().copied().unwrap_or_default();
        let mut floors = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let [low, high, steps, climbs, kind]: [u8; 5] = array(stream)?;
            floors.push(Floor {
                height: i16::from_le_bytes([low, high]),
                steps,
                climbs,
                kind: GroundKind::of(kind).ok_or(WayMapError::GroundKind(kind))?,
            });
        }
        Ok(Self {
            starts,
            floors,
            gaps: BTreeMap::new(),
        })
    }

    /// The floors in rows that compress well: the floor count of each cell, then each part of
    /// the floors in a row of its own, the heights as the rise from the floor before.
    fn write_rows(&self, out: &mut Vec<u8>) {
        out.extend(self.counts());
        let heights = self.floors.iter().map(|floor| floor.height);
        let rises: Vec<[u8; 2]> = std::iter::once(0)
            .chain(heights.clone())
            .zip(heights)
            .map(|(below, height)| height.wrapping_sub(below).to_le_bytes())
            .collect();
        out.extend(rises.iter().map(|rise| rise[0]));
        out.extend(rises.iter().map(|rise| rise[1]));
        out.extend(self.floors.iter().map(|floor| floor.steps));
        out.extend(self.floors.iter().map(|floor| floor.climbs));
        out.extend(self.floors.iter().map(|floor| floor.kind as u8));
    }

    /// The floors that [`Chunk::write_rows`] wrote; `None` when the rows do not fit.
    fn read_rows(rows: &[u8]) -> Option<Self> {
        let (counts, parts) = rows.split_at_checked(CHUNK_CELLS)?;
        let starts = starts_of(counts);
        let count = usize::from(starts.last().copied().unwrap_or_default());
        if parts.len() != count * PACKED_FLOOR_PARTS {
            return None;
        }
        let part = |row: usize, floor: usize| parts[row * count + floor];
        let mut height = 0_i16;
        let floors = (0..count)
            .map(|floor| {
                height = height.wrapping_add(i16::from_le_bytes([part(0, floor), part(1, floor)]));
                Floor {
                    height,
                    steps: part(2, floor),
                    climbs: part(3, floor),
                    kind: GroundKind::of(part(4, floor)).unwrap_or_default(),
                }
            })
            .collect();
        Some(Self {
            starts,
            floors,
            gaps: BTreeMap::new(),
        })
    }
}

/// Where the floors of each cell start, and the end of the last, from the floor count of each.
fn starts_of(counts: &[u8]) -> Vec<u16> {
    let mut starts = Vec::with_capacity(counts.len() + 1);
    let mut end: u16 = 0;
    starts.push(end);
    for of_cell in counts {
        end = end.saturating_add(u16::from(*of_cell));
        starts.push(end);
    }
    starts
}

/// The rows of the floors of a packed chunk: the two bytes of the rise, the steps, the climbs,
/// the kind.
const PACKED_FLOOR_PARTS: usize = 5;

/// A chunk in memory: open, or packed until a search reads it. The open world's floors and gaps
/// take about 640 MiB open and 78 MB packed (measured on the PC 2026-12-31).
#[derive(Debug, Clone)]
enum Stored {
    Open(Chunk),
    Packed(Packed),
}

impl Stored {
    /// The chunk, opened for this call alone when it is packed and closed.
    fn chunk(&self) -> Cow<'_, Chunk> {
        match self {
            Self::Open(chunk) => Cow::Borrowed(chunk),
            Self::Packed(packed) => packed
                .open
                .get()
                .map_or_else(|| Cow::Owned(packed.chunk()), Cow::Borrowed),
        }
    }
}

/// A packed chunk: its floor rows ([`Chunk::write_rows`]) and its gaps (as the file holds them),
/// each compressed, and the chunk itself once read.
#[derive(Debug, Clone)]
struct Packed {
    floors: Pack,
    gaps: Pack,
    floor_count: usize,
    open: OnceLock<Chunk>,
    /// The round of [`WayMap::close_unread`] in which it was read last.
    read_in: Counter,
}

impl Packed {
    /// The chunk; the packs that [`Packer`] made always read, so a failure gives no floors.
    fn chunk(&self) -> Chunk {
        let Some(mut chunk) = self.floors.plain().as_deref().and_then(Chunk::read_rows) else {
            return Chunk::empty();
        };
        if let Some(gaps) = self.gaps.plain() {
            let mut stream = gaps.as_slice();
            while !stream.is_empty() {
                let Ok((from, gaps)) = read_gaps(&mut stream) else {
                    return Chunk::empty();
                };
                chunk.gaps.insert(from, gaps);
            }
        }
        chunk
    }
}

/// Bytes compressed, with their length before.
#[derive(Debug, Clone, Default)]
struct Pack {
    bytes: Box<[u8]>,
    plain: usize,
}

impl Pack {
    /// The bytes before the compression; `None` when they do not read.
    fn plain(&self) -> Option<Vec<u8>> {
        let mut plain = Vec::with_capacity(self.plain);
        let read =
            Decompress::new(false).decompress_vec(&self.bytes, &mut plain, FlushDecompress::Finish);
        (matches!(read, Ok(Status::StreamEnd)) && plain.len() == self.plain).then_some(plain)
    }
}

/// The compression level of a pack: 1 packs the open world in 2.8 s to 78 MB; 3 takes 4 s for
/// 70 MB, 6 takes 6 s for 68 MB (on the PC 2026-12-31).
const PACK_LEVEL: u32 = 1;
/// A count that the readers of a shared map change: a map goes to the threads of
/// `content-tool`, so it holds no `Cell`.
#[derive(Debug, Default)]
struct Counter(AtomicUsize);

impl Counter {
    const fn new(count: usize) -> Self {
        Self(AtomicUsize::new(count))
    }

    fn get(&self) -> usize {
        self.0.load(Ordering::Relaxed)
    }

    fn set(&self, count: usize) {
        self.0.store(count, Ordering::Relaxed);
    }

    fn add_one(&self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

impl Clone for Counter {
    fn clone(&self) -> Self {
        Self::new(self.get())
    }
}

/// The most bytes that the compression adds.
const PACK_SLACK: usize = 64;

/// What packs the chunks of a map: the compressor and its scratch.
struct Packer {
    compress: Compress,
    plain: Vec<u8>,
    packed: Vec<u8>,
}

impl Packer {
    fn new() -> Self {
        Self {
            compress: Compress::new(Compression::new(PACK_LEVEL), false),
            plain: Vec::new(),
            packed: Vec::new(),
        }
    }

    /// The bytes that `write` puts in the scratch, compressed; `None` when they do not.
    fn pack(&mut self, write: impl FnOnce(&mut Vec<u8>)) -> Option<Pack> {
        self.plain.clear();
        write(&mut self.plain);
        self.packed.clear();
        self.packed.reserve(self.plain.len() + PACK_SLACK);
        self.compress.reset();
        let status =
            self.compress
                .compress_vec(&self.plain, &mut self.packed, FlushCompress::Finish);
        // an exact copy: the scratch's room stays with the packer
        matches!(status, Ok(Status::StreamEnd)).then(|| Pack {
            bytes: self.packed.as_slice().into(),
            plain: self.plain.len(),
        })
    }

    /// `chunk` packed, with no gaps yet.
    fn packed(&mut self, chunk: &Chunk) -> Option<Packed> {
        Some(Packed {
            floors: self.pack(|out| chunk.write_rows(out))?,
            gaps: Pack::default(),
            floor_count: chunk.floors.len(),
            open: OnceLock::new(),
            read_in: Counter::new(0),
        })
    }
}

/// The name that the use of a door carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DoorName {
    /// None: the swapped, the ancient tower and the quest doors.
    None = 0,
    /// The simple doors.
    Enter = 1,
    /// The door of the Siren's arena.
    Siren = 2,
}

impl DoorName {
    /// Every name.
    const ALL: [Self; 3] = [Self::None, Self::Enter, Self::Siren];

    /// The name of the byte `code` of the file.
    fn of(code: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|name| *name as u8 == code)
    }

    /// The text (Observed: 73, 14 and 1 retail uses).
    pub const fn text(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Enter => "@Door_Enter_DisplayName",
            Self::Siren => "Enter Siren's Arena",
        }
    }
}

/// A door that puts the player who uses it on its other side.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WayDoor {
    /// Its level id: the first 8 bytes of its card id, little-endian.
    pub id: u64,
    /// The name its use carries.
    pub name: DoorName,
    /// Where it stands, east, north and height, m.
    pub place: [f32; 3],
    /// Where a player stands after its use, on each side, east and north, m.
    pub sides: [[f32; 2]; 2],
}

/// A jump pad: it throws a player who runs over it with the jump key pressed.
#[derive(Debug, Clone, PartialEq)]
pub struct WayPad {
    /// Where a player leaves the ground, east, north and height, m.
    pub place: [f32; 3],
    /// Where a player lands who keeps the forward key held, one place per direction, east, north
    /// and height, m.
    pub landings: Vec<[f32; 3]>,
}

/// A narrow opening that a player walks through, though no straight step leads through it.
#[derive(Debug, Clone, PartialEq)]
pub struct WayGap {
    /// The floor it leads to.
    pub to: FloorRef,
    /// The corners of the walk to that floor, east and north, m.
    pub through: Vec<[f32; 2]>,
}

/// The floors that stand only while a gate of the level script is open: a player walks on them
/// once a player opened the gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldFloors {
    /// The level-script entity that spawns the gate.
    pub gate: String,
    /// Its floors, in order.
    pub floors: Vec<FloorRef>,
}

/// The way map of a level.
#[derive(Debug, Clone)]
pub struct WayMap {
    /// The side of a cell, m.
    cell_m: f32,
    chunks: BTreeMap<[u16; 2], Stored>,
    doors: Vec<WayDoor>,
    pads: Vec<WayPad>,
    held: Vec<HeldFloors>,
    /// The round of [`WayMap::close_unread`] now.
    round: usize,
    /// The packed chunks that are open.
    open: Counter,
}

impl PartialEq for WayMap {
    fn eq(&self, other: &Self) -> bool {
        let same_chunks = self.chunks.len() == other.chunks.len()
            && self.chunks.iter().zip(other.chunks.iter()).all(
                |((key, stored), (other_key, other_stored))| {
                    key == other_key && stored.chunk() == other_stored.chunk()
                },
            );
        self.cell_m == other.cell_m
            && same_chunks
            && self.doors == other.doors
            && self.pads == other.pads
            && self.held == other.held
    }
}

/// The chunk of `cell` and the cell's index in it; `None` for a cell outside every map.
fn chunk_of(cell: Cell) -> Option<([u16; 2], usize)> {
    let [column, row] = [
        usize::try_from(cell[0]).ok()?,
        usize::try_from(cell[1]).ok()?,
    ];
    let key = [
        u16::try_from(column / CHUNK_SIDE).ok()?,
        u16::try_from(row / CHUNK_SIDE).ok()?,
    ];
    Some((key, (row % CHUNK_SIDE) * CHUNK_SIDE + column % CHUNK_SIDE))
}

/// The cells of the chunk `key`, in the order of the file.
pub fn cells_of(key: [u16; 2]) -> impl Iterator<Item = Cell> {
    let side = CHUNK_SIDE as i32;
    let first = key.map(|part| i32::from(part) * side);
    (0..side).flat_map(move |row| (0..side).map(move |column| [first[0] + column, first[1] + row]))
}

impl WayMap {
    /// An empty map with cells of `cell_m`.
    pub const fn new(cell_m: f32) -> Self {
        Self {
            cell_m,
            chunks: BTreeMap::new(),
            doors: Vec::new(),
            pads: Vec::new(),
            held: Vec::new(),
            round: 0,
            open: Counter::new(0),
        }
    }

    /// The chunk `key`, opened when it is packed.
    fn chunk(&self, key: [u16; 2]) -> Option<&Chunk> {
        match self.chunks.get(&key)? {
            Stored::Open(chunk) => Some(chunk),
            Stored::Packed(packed) => {
                packed.read_in.set(self.round);
                Some(packed.open.get_or_init(|| {
                    self.open.add_one();
                    packed.chunk()
                }))
            }
        }
    }

    /// Closes the packed chunks not read since the last call once more than `keep` are open: a
    /// map holds at most `keep` open chunks, or the ones of the last round when it read more.
    pub fn close_unread(&mut self, keep: usize) {
        if self.open.get() > keep {
            let round = self.round;
            let mut open = 0;
            for stored in self.chunks.values_mut() {
                if let Stored::Packed(packed) = stored {
                    if packed.read_in.get() != round {
                        packed.open.take();
                    }
                    open += usize::from(packed.open.get().is_some());
                }
            }
            self.open.set(open);
        }
        self.round += 1;
    }

    /// The same map with the doors `doors`.
    #[must_use]
    pub fn with_doors(self, doors: Vec<WayDoor>) -> Self {
        Self { doors, ..self }
    }

    /// The doors.
    pub fn doors(&self) -> &[WayDoor] {
        &self.doors
    }

    /// The same map with the jump pads `pads`.
    #[must_use]
    pub fn with_pads(self, pads: Vec<WayPad>) -> Self {
        Self { pads, ..self }
    }

    /// The jump pads.
    pub fn pads(&self) -> &[WayPad] {
        &self.pads
    }

    /// The same map with the gaps `gaps`, by the floor they start at; a gap from no floor of
    /// the map is left out.
    #[must_use]
    pub fn with_gaps(mut self, gaps: BTreeMap<FloorRef, Vec<WayGap>>) -> Self {
        for (from, gaps) in gaps {
            if let Some(chunk) = chunk_of(from.cell).and_then(|(key, _)| self.open_chunk(key)) {
                chunk.gaps.insert(from, gaps);
            }
        }
        self
    }

    /// The chunk `key` open for good, to change it.
    fn open_chunk(&mut self, key: [u16; 2]) -> Option<&mut Chunk> {
        let stored = self.chunks.get_mut(&key)?;
        if let Stored::Packed(packed) = stored {
            let chunk = packed.open.take().unwrap_or_else(|| packed.chunk());
            *stored = Stored::Open(chunk);
        }
        match stored {
            Stored::Open(chunk) => Some(chunk),
            Stored::Packed(_) => None,
        }
    }

    /// The gaps that start at the floor `from`.
    pub fn gaps_from(&self, from: FloorRef) -> &[WayGap] {
        chunk_of(from.cell)
            .and_then(|(key, _)| self.chunk(key)?.gaps.get(&from))
            .map_or(&[], Vec::as_slice)
    }

    /// The number of gaps.
    pub fn gap_count(&self) -> usize {
        self.chunks
            .values()
            .map(|stored| stored.chunk().gaps.values().map(Vec::len).sum::<usize>())
            .sum()
    }

    /// The same map with the floors `held` that gates hold, each gate's floors in order.
    #[must_use]
    pub fn with_held(self, held: Vec<HeldFloors>) -> Self {
        Self { held, ..self }
    }

    /// The floors that gates hold.
    pub fn held(&self) -> &[HeldFloors] {
        &self.held
    }

    /// The name of the gate that holds the floor `at`; `None` for a floor that stands for good.
    pub fn held_by(&self, at: FloorRef) -> Option<&str> {
        self.held
            .iter()
            .find(|held| held.floors.binary_search(&at).is_ok())
            .map(|held| held.gate.as_str())
    }

    /// Sets the floors of the chunk `key`: those of each cell of [`cells_of`], lowest first, at
    /// most [`MAX_FLOORS`] each. A chunk with no floor is left out.
    pub fn put_chunk(&mut self, key: [u16; 2], cells: &[Vec<Floor>]) {
        let mut starts = Vec::with_capacity(CHUNK_CELLS + 1);
        let mut floors = Vec::new();
        starts.push(0);
        for index in 0..CHUNK_CELLS {
            let cell = cells.get(index).map_or(&[][..], Vec::as_slice);
            floors.extend(cell.iter().take(MAX_FLOORS));
            // At most CHUNK_CELLS * MAX_FLOORS floors: 8192.
            starts.push(u16::try_from(floors.len()).unwrap_or(u16::MAX));
        }
        if !floors.is_empty() {
            let chunk = Chunk {
                starts,
                floors,
                gaps: BTreeMap::new(),
            };
            self.chunks.insert(key, Stored::Open(chunk));
        }
    }

    /// The side of a cell, m.
    pub const fn cell_m(&self) -> f32 {
        self.cell_m
    }

    /// The chunks with a floor.
    pub fn chunks(&self) -> impl Iterator<Item = [u16; 2]> + '_ {
        self.chunks.keys().copied()
    }

    /// The number of floors.
    pub fn floor_count(&self) -> usize {
        self.chunks
            .values()
            .map(|stored| match stored {
                Stored::Open(chunk) => chunk.floors.len(),
                Stored::Packed(packed) => packed.floor_count,
            })
            .sum()
    }

    /// The cell of the place `at` (east and north, m).
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a cell of a level of some kilometres"
    )]
    pub fn cell_at(&self, at: [f32; 2]) -> Cell {
        at.map(|part| (part / self.cell_m).floor() as i32)
    }

    /// The middle of `cell`, east and north, m.
    #[allow(
        clippy::cast_precision_loss,
        reason = "a cell of a level of some kilometres"
    )]
    pub fn middle(&self, cell: Cell) -> [f32; 2] {
        cell.map(|part| (part as f32 + HALF) * self.cell_m)
    }

    /// The floors of `cell`, lowest first.
    pub fn floors(&self, cell: Cell) -> &[Floor] {
        chunk_of(cell)
            .and_then(|(key, index)| {
                let chunk = self.chunk(key)?;
                chunk.floors.get(chunk.range(index))
            })
            .unwrap_or_default()
    }

    /// The floor `at` names.
    pub fn floor(&self, at: FloorRef) -> Option<Floor> {
        self.floors(at.cell).get(usize::from(at.floor)).copied()
    }

    /// The floor of `cell` nearest in height to `height_m`.
    pub fn nearest_floor(&self, cell: Cell, height_m: f32) -> Option<FloorRef> {
        let (index, _) = self
            .floors(cell)
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (a.height_m() - height_m)
                    .abs()
                    .total_cmp(&(b.height_m() - height_m).abs())
            })?;
        Some(FloorRef {
            cell,
            floor: u8::try_from(index).ok()?,
        })
    }

    /// Where step `step` of [`STEPS`] from `at` leads, when a player can walk it.
    pub fn next(&self, at: FloorRef, step: usize) -> Option<FloorRef> {
        let floor = self.floor(at)?;
        let way = STEPS.get(step)?;
        (floor.steps & (1 << step) != 0)
            .then(|| [at.cell[0] + way[0], at.cell[1] + way[1]])
            .and_then(|cell| self.nearest_floor(cell, floor.height_m()))
    }

    /// The lowest floor of `cell` that a player at the height `height_m` can only climb to.
    pub fn floor_to_climb(&self, cell: Cell, height_m: f32) -> Option<FloorRef> {
        let edges = height_m + AUTO_STEP_UP_M..=height_m + MAX_CLIMB_M;
        let index = self
            .floors(cell)
            .iter()
            .position(|floor| edges.contains(&floor.height_m()))?;
        Some(FloorRef {
            cell,
            floor: u8::try_from(index).ok()?,
        })
    }

    /// Where the climb toward step `step` of [`STEPS`] from `at` leads, when a player can climb
    /// there.
    pub fn climb(&self, at: FloorRef, step: usize) -> Option<FloorRef> {
        let floor = self.floor(at)?;
        let way = STEPS.get(step)?;
        (floor.climbs & (1 << step) != 0)
            .then(|| [at.cell[0] + way[0], at.cell[1] + way[1]])
            .and_then(|cell| self.floor_to_climb(cell, floor.height_m()))
    }

    /// The bytes of the file.
    ///
    /// # Errors
    ///
    /// Returns [`WayMapError`] when the stream does not compress.
    pub fn to_bytes(&self) -> Result<Vec<u8>, WayMapError> {
        let mut bytes = WAY_MAP_MAGIC.to_vec();
        bytes.extend(WAY_MAP_VERSION.to_le_bytes());
        let mut out = ZlibEncoder::new(bytes, Compression::default());
        write_count(&mut out, self.doors.len())?;
        for door in &self.doors {
            out.write_all(&door.id.to_le_bytes())?;
            out.write_all(&[door.name as u8])?;
            for part in door.place.iter().chain(door.sides.as_flattened()) {
                out.write_all(&part.to_le_bytes())?;
            }
        }
        write_count(&mut out, self.pads.len())?;
        for pad in &self.pads {
            for part in pad.place {
                out.write_all(&part.to_le_bytes())?;
            }
            write_count(&mut out, pad.landings.len())?;
            for part in pad.landings.as_flattened() {
                out.write_all(&part.to_le_bytes())?;
            }
        }
        out.write_all(&self.cell_m.to_le_bytes())?;
        write_count(&mut out, self.chunks.len())?;
        for (key, stored) in &self.chunks {
            for part in key {
                out.write_all(&part.to_le_bytes())?;
            }
            stored.chunk().write(&mut out)?;
        }
        let floors_with_gaps = self.chunks.values().map(|stored| stored.chunk().gaps.len());
        write_count(&mut out, floors_with_gaps.sum())?;
        for stored in self.chunks.values() {
            for (from, gaps) in &stored.chunk().gaps {
                write_gaps(&mut out, *from, gaps)?;
            }
        }
        write_count(&mut out, self.held.len())?;
        for held in &self.held {
            let name = held.gate.as_bytes();
            out.write_all(&u16::try_from(name.len()).unwrap_or(u16::MAX).to_le_bytes())?;
            out.write_all(name)?;
            write_count(&mut out, held.floors.len())?;
            for floor in &held.floors {
                write_floor_ref(&mut out, *floor)?;
            }
        }
        Ok(out.finish()?)
    }

    /// Reads the bytes of a file.
    ///
    /// # Errors
    ///
    /// Returns [`WayMapError`] when the bytes are no way map of this version or end early.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, WayMapError> {
        Self::read(bytes, false)
    }

    /// Reads a file from `file` with each chunk packed until a search reads it
    /// ([`WayMap::close_unread`]).
    ///
    /// # Errors
    ///
    /// Returns [`WayMapError`] when the file is no way map of this version or ends early.
    pub fn read_packed(file: impl Read) -> Result<Self, WayMapError> {
        Self::read(file, true)
    }

    /// Reads a file from `file`, its chunks packed when `packs` says so.
    fn read(mut file: impl Read, packs: bool) -> Result<Self, WayMapError> {
        let head: [u8; WAY_MAP_MAGIC.len() + size_of::<u16>()] =
            array(&mut file).map_err(|_| WayMapError::NotAWayMap)?;
        if head[..WAY_MAP_MAGIC.len()] != WAY_MAP_MAGIC
            || head[WAY_MAP_MAGIC.len()..] != WAY_MAP_VERSION.to_le_bytes()
        {
            return Err(WayMapError::NotAWayMap);
        }
        let mut stream = ZlibDecoder::new(file);
        let mut packer = packs.then(Packer::new);
        let mut doors = Vec::new();
        for _ in 0..u32::from_le_bytes(array(&mut stream)?) {
            let id = u64::from_le_bytes(array(&mut stream)?);
            let [name] = array(&mut stream)?;
            let name = DoorName::of(name).ok_or(WayMapError::DoorName(name))?;
            let [x, y, z, east, north, other_east, other_north] = floats(&mut stream)?;
            doors.push(WayDoor {
                id,
                name,
                place: [x, y, z],
                sides: [[east, north], [other_east, other_north]],
            });
        }
        let mut pads = Vec::new();
        for _ in 0..u32::from_le_bytes(array(&mut stream)?) {
            let place = floats(&mut stream)?;
            let landings = (0..u32::from_le_bytes(array(&mut stream)?))
                .map(|_| floats(&mut stream))
                .collect::<io::Result<_>>()?;
            pads.push(WayPad { place, landings });
        }
        let mut map = Self::new(f32::from_le_bytes(array(&mut stream)?))
            .with_doors(doors)
            .with_pads(pads);
        let count = u32::from_le_bytes(array(&mut stream)?);
        for _ in 0..count {
            let key = [
                u16::from_le_bytes(array(&mut stream)?),
                u16::from_le_bytes(array(&mut stream)?),
            ];
            let chunk = Chunk::read(&mut stream)?;
            let packed = packer.as_mut().and_then(|packer| packer.packed(&chunk));
            let stored = packed.map_or(Stored::Open(chunk), Stored::Packed);
            if map.chunks.insert(key, stored).is_some() {
                return Err(WayMapError::ChunkTwice(key));
            }
        }
        // the gaps of each packed chunk, as the file holds them, until they are packed
        let mut unpacked: BTreeMap<[u16; 2], Vec<u8>> = BTreeMap::new();
        for _ in 0..u32::from_le_bytes(array(&mut stream)?) {
            let (from, gaps) = read_gaps(&mut stream)?;
            let Some((key, _)) = chunk_of(from.cell) else {
                continue;
            };
            match map.chunks.get_mut(&key) {
                Some(Stored::Open(chunk)) => {
                    chunk.gaps.insert(from, gaps);
                }
                Some(Stored::Packed(_)) => {
                    write_gaps(unpacked.entry(key).or_default(), from, &gaps)?;
                }
                None => {}
            }
        }
        if let Some(packer) = packer.as_mut() {
            for (key, gaps) in unpacked {
                let pack = packer.pack(|out| out.extend(gaps));
                if let (Some(Stored::Packed(packed)), Some(pack)) = (map.chunks.get_mut(&key), pack)
                {
                    packed.gaps = pack;
                }
            }
        }
        for _ in 0..u32::from_le_bytes(array(&mut stream)?) {
            let mut name = vec![0; usize::from(u16::from_le_bytes(array(&mut stream)?))];
            stream.read_exact(&mut name)?;
            let gate = String::from_utf8(name).map_err(|_| WayMapError::GateName)?;
            let floors = (0..u32::from_le_bytes(array(&mut stream)?))
                .map(|_| floor_ref(&mut stream))
                .collect::<io::Result<_>>()?;
            map.held.push(HeldFloors { gate, floors });
        }
        Ok(map)
    }
}

/// Writes the number of the parts that follow.
fn write_count(out: &mut impl Write, count: usize) -> io::Result<()> {
    out.write_all(&u32::try_from(count).unwrap_or(u32::MAX).to_le_bytes())
}

/// Writes the gaps `gaps` that start at the floor `from` as the file holds them.
fn write_gaps(out: &mut impl Write, from: FloorRef, gaps: &[WayGap]) -> io::Result<()> {
    write_floor_ref(out, from)?;
    write_count(out, gaps.len())?;
    for gap in gaps {
        write_floor_ref(out, gap.to)?;
        write_count(out, gap.through.len())?;
        for part in gap.through.as_flattened() {
            out.write_all(&part.to_le_bytes())?;
        }
    }
    Ok(())
}

/// Reads the gaps that [`write_gaps`] wrote, and the floor they start at.
fn read_gaps(stream: &mut impl Read) -> io::Result<(FloorRef, Vec<WayGap>)> {
    let from = floor_ref(stream)?;
    let gaps = (0..u32::from_le_bytes(array(stream)?))
        .map(|_| {
            let to = floor_ref(stream)?;
            let through = (0..u32::from_le_bytes(array(stream)?))
                .map(|_| floats(stream))
                .collect::<io::Result<_>>()?;
            Ok(WayGap { to, through })
        })
        .collect::<io::Result<_>>()?;
    Ok((from, gaps))
}

fn write_floor_ref(out: &mut impl Write, at: FloorRef) -> io::Result<()> {
    for part in at.cell {
        out.write_all(&part.to_le_bytes())?;
    }
    out.write_all(&[at.floor])
}

fn floor_ref(stream: &mut impl Read) -> io::Result<FloorRef> {
    let cell = [
        i32::from_le_bytes(array(stream)?),
        i32::from_le_bytes(array(stream)?),
    ];
    let [floor] = array(stream)?;
    Ok(FloorRef { cell, floor })
}

/// The next `N` bytes of `stream`.
fn array<const N: usize>(stream: &mut impl Read) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    stream.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// The next `N` numbers of `stream`.
fn floats<const N: usize>(stream: &mut impl Read) -> io::Result<[f32; N]> {
    let mut parts = [0.0; N];
    for part in &mut parts {
        *part = f32::from_le_bytes(array(stream)?);
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELL_M: f32 = 2.0;
    const EAST: usize = 0;

    /// Two cells side by side: a floor at 10 m that leads east, then a cellar and a ground floor.
    fn map() -> WayMap {
        let mut cells = vec![Vec::new(); CHUNK_CELLS];
        cells[0] = vec![Floor {
            steps: 1 << EAST,
            ..Floor::at(10.0, GroundKind::Road)
        }];
        cells[1] = vec![
            Floor::at(6.0, GroundKind::Water),
            Floor::at(10.4, GroundKind::Land).with_climbs(1 << EAST),
        ];
        cells[2] = vec![
            Floor::at(10.4, GroundKind::Land),
            Floor::at(12.9, GroundKind::Land),
            Floor::at(13.2, GroundKind::Land),
        ];
        let mut map = WayMap::new(CELL_M);
        map.put_chunk([1, 0], &cells);
        map.with_doors(vec![WayDoor {
            id: 7,
            name: DoorName::Enter,
            place: [66.0, 1.0, 10.0],
            sides: [[63.0, 1.0], [69.0, 1.0]],
        }])
        .with_pads(vec![WayPad {
            place: [65.0, 1.0, 10.0],
            landings: vec![[67.0, 1.0, 10.4], [69.0, 1.0, 12.9]],
        }])
        .with_gaps(BTreeMap::from([(
            FloorRef {
                cell: [33, 0],
                floor: 1,
            },
            vec![WayGap {
                to: FloorRef {
                    cell: [34, 0],
                    floor: 0,
                },
                through: vec![[67.5, 1.5], [68.0, 1.5]],
            }],
        )]))
        .with_held(vec![HeldFloors {
            gate: GATE.to_owned(),
            floors: vec![FloorRef {
                cell: [34, 0],
                floor: 2,
            }],
        }])
    }

    /// The gate of [`map`] that holds a floor.
    const GATE: &str = "LightBridge";

    #[test]
    fn a_floor_is_held_by_its_gate_only() {
        let map = map();
        let held = FloorRef {
            cell: [34, 0],
            floor: 2,
        };
        assert_eq!(map.held_by(held), Some(GATE));
        assert_eq!(map.held_by(FloorRef { floor: 1, ..held }), None);
    }

    #[test]
    fn a_map_reads_back_as_it_was_written() {
        let map = map();
        let bytes = map.to_bytes().expect("it writes");
        assert_eq!(WayMap::from_bytes(&bytes).expect("it reads"), map);
        assert!(WayMap::from_bytes(&bytes[1..]).is_err(), "no magic");
        assert!(
            WayMap::from_bytes(&bytes[..bytes.len() / 2]).is_err(),
            "cut"
        );
    }

    #[test]
    fn a_map_goes_to_other_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<WayMap>();
    }

    #[test]
    fn a_packed_map_reads_as_the_open_one_and_closes_what_no_search_read() {
        let map = map();
        let bytes = map.to_bytes().expect("it writes");
        let mut packed = WayMap::read_packed(bytes.as_slice()).expect("it reads");
        assert_eq!(packed, map);
        assert_eq!(packed.to_bytes().expect("it writes"), bytes);
        assert_eq!(packed.open.get(), 0, "a comparison opens nothing for good");
        let gap = FloorRef {
            cell: [33, 0],
            floor: 1,
        };
        assert_eq!(packed.gaps_from(gap), map.gaps_from(gap));
        assert_eq!(packed.gap_count(), 1);
        packed.close_unread(0);
        assert_eq!(packed.open.get(), 1, "read in this round");
        packed.close_unread(0);
        assert_eq!(packed.open.get(), 0, "not read in the last round");
        assert_eq!(packed.floors([34, 0]).len(), 3, "it opens again");
        assert_eq!(packed.open.get(), 1);
        assert!(WayMap::read_packed(&bytes[1..]).is_err(), "no magic");
    }

    #[test]
    fn a_step_leads_to_the_floor_nearest_in_height() {
        let map = map();
        let start = map
            .nearest_floor(map.cell_at([65.0, 1.0]), 10.0)
            .expect("the first cell of the chunk");
        assert_eq!(start.cell, [32, 0]);
        let next = map.next(start, EAST).expect("the step east");
        assert_eq!((next.cell, next.floor), ([33, 0], 1), "not the cellar");
        assert_eq!(map.next(next, EAST), None, "no step from there");
        assert_eq!(map.middle(next.cell), [67.0, 1.0]);
        assert!(map.floors([-1, 0]).is_empty(), "outside");
    }

    #[test]
    fn a_climb_leads_to_the_lowest_edge_over_the_step() {
        let map = map();
        let start = map.nearest_floor([33, 0], 10.4).expect("the ground floor");
        let top = map.climb(start, EAST).expect("the climb east");
        assert_eq!((top.cell, top.floor), ([34, 0], 1));
        assert_eq!(map.climb(top, EAST), None, "no climb from there");
        assert_eq!(map.floor_to_climb([34, 0], 6.0), None, "too high");
    }
}
