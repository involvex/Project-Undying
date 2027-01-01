// SPDX-License-Identifier: AGPL-3.0-or-later
//! A place in a level, in metres: the server's bodies and the level's points.

/// A world position in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    /// East.
    pub x: f32,
    /// North.
    pub y: f32,
    /// Up.
    pub z: f32,
}

impl Position {
    /// A level record's position (x, y, z metres).
    pub const fn of_point([x, y, z]: crate::records::Position) -> Self {
        Self { x, y, z }
    }

    /// Whether every axis is a finite number.
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    /// Distance in the ground plane.
    pub fn horizontal_distance(self, other: Self) -> f32 {
        let (east, north) = (self.x - other.x, self.y - other.y);
        // Not `hypot`: its overflow care is not needed in a level and it is several times
        // slower (live 2026-11-01: 5 % of the main thread of a sim of 366 players).
        (east * east + north * north).sqrt()
    }

    /// Straight-line distance.
    pub fn distance(self, other: Self) -> f32 {
        let (east, north, up) = (self.x - other.x, self.y - other.y, self.z - other.z);
        (east * east + north * north + up * up).sqrt()
    }
}
