// SPDX-License-Identifier: AGPL-3.0-or-later
//! The client's third-person camera on its boom behind the body (movement study 2026-09-20): the
//! camera a client sends in its input records for a body it stands at. The test bot sends it, as
//! the game client sends its own. The server never takes a body's place, height or floor from a
//! camera ([`crate::tracking`]): the camera gives it the look direction only.
//!
//! Retail's camera sits on a boom behind the body: the camera is the body moved back along the
//! view by the boom (horizontally `boom × cos(pitch)`), 0.50 m to the right of the body, and
//! `1.685 m + boom × sin(pitch)` above its feet, and while the body moves the camera trails it
//! by 0.06 s of its motion. The boom is the client's zoom.

use crate::character::yaw_axes;
use crate::movement::Position;
use crate::steering::{yaw_gap, yaw_toward};

/// How far the camera sits to the right of the body, m (Observed: the side offset of the camera
/// from the retail own place, median 0.50 m; 8,029 of 14,584 newchar samples within 0.01 m).
pub const SHOULDER_RIGHT_M: f32 = 0.50;
/// How far the camera sits above the feet besides the boom's rise, m (Observed: retail resting
/// camera height above the own place less `boom × sin(pitch)`, median 1.679 m over 2,492 tutorial
/// and 1.686 m over 5,071 open world samples, quartiles 1.67 to 1.69 m).
pub const CAMERA_RISE_M: f32 = 1.685;
/// How far behind its body's motion the camera trails, s (Observed: a fit of the retail moving
/// places against the camera with the resting boom: 0.060 s in the open world, 0.064 s in the
/// tutorial; the body under the camera then erred by a median 0.10 m instead of 0.22 m).
pub const CAMERA_LAG_S: f32 = 0.06;
/// The zoom lengths of the boom at rest, m (Observed: the retail resting booms of the newchar
/// capture gather at 3.00, 4.00, 5.00, 6.00 and 7.00 m, the zoom keys step between them, and
/// the short-boom key sets 2.75 m; in the retail towns session 2026-11-19, a keyboard player,
/// the client's own resting booms also gathered at 8.00 m; `libs/camera/gamecamera.xml`
/// `DynamicCamera`: `Distance` 2.0 plus a zoom of `MinZoom` 0.2 to `MaxZoom` 6.0, stepped by
/// `zoomAmount` 1.0).
pub const ZOOM_BOOMS_M: [f32; 7] = [2.75, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
/// The least distance ahead of the camera's pivot of a point under the crosshair, m (our choice:
/// it keeps the view of [`CameraView::of_body_on`] off the vertical, where a view has no
/// direction in the ground plane).
const LEAST_AHEAD_M: f32 = 0.1;
/// A body that does not move.
const STILL: [f32; 2] = [0.0; 2];

/// The client's camera of one input record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraView {
    /// The camera position.
    pub camera: Position,
    /// The camera yaw (radians; 0 faces north, positive turns west).
    pub yaw: f32,
    /// The camera pitch (radians; positive looks down).
    pub pitch: f32,
}

impl CameraView {
    /// The view of a camera at `camera` with `yaw` and `pitch`.
    pub const fn new(camera: Position, yaw: f32, pitch: f32) -> Self {
        Self { camera, yaw, pitch }
    }

    /// The ground-plane step of one metre of boom along the view.
    fn ray(&self) -> [f32; 2] {
        let (forward, _) = yaw_axes(self.yaw);
        let level = self.pitch.cos();
        [forward[0] * level, forward[1] * level]
    }

    /// The ground-plane point the boom starts from: the camera, the shoulder and the trail of a
    /// body moving at `velocity`.
    fn base(&self, velocity: [f32; 2]) -> [f32; 2] {
        let (_, right) = yaw_axes(self.yaw);
        [
            self.camera.x - SHOULDER_RIGHT_M * right[0] + CAMERA_LAG_S * velocity[0],
            self.camera.y - SHOULDER_RIGHT_M * right[1] + CAMERA_LAG_S * velocity[1],
        ]
    }

    /// The body under this camera with boom `boom`, moving at `velocity`.
    pub fn body(&self, boom: f32, velocity: [f32; 2]) -> Position {
        let ray = self.ray();
        let base = self.base(velocity);
        Position {
            x: base[0] + boom * ray[0],
            y: base[1] + boom * ray[1],
            z: self.camera.z - CAMERA_RISE_M - boom * self.pitch.sin(),
        }
    }

    /// The camera, looking with `yaw` and `pitch`, of a body at `body` moving at `velocity` on a
    /// boom of `boom` m: the place that [`Self::body`] takes back to `body`. A bot that walks
    /// with key records sends it as its records' camera, as the game client sends its own.
    pub fn of_body(body: Position, yaw: f32, pitch: f32, boom: f32, velocity: [f32; 2]) -> Self {
        let (forward, right) = yaw_axes(yaw);
        let level = pitch.cos();
        let camera = Position {
            x: body.x - boom * forward[0] * level + SHOULDER_RIGHT_M * right[0]
                - CAMERA_LAG_S * velocity[0],
            y: body.y - boom * forward[1] * level + SHOULDER_RIGHT_M * right[1]
                - CAMERA_LAG_S * velocity[1],
            z: body.z + CAMERA_RISE_M + boom * pitch.sin(),
        };
        Self::new(camera, yaw, pitch)
    }

    /// The camera of a still body at `body` on a boom of `boom` m with its crosshair on `point`:
    /// the camera, its pivot (the body's shoulder: [`SHOULDER_RIGHT_M`] to the right of the body
    /// and [`CAMERA_RISE_M`] above its feet) and the point lie on one line, so the body turns
    /// aside from the point by the shoulder's offset. A point nearer the body than that offset
    /// is as near the line as the offset lets it be. A bot that attacks sends it as its
    /// records' camera, as the game client sends the camera that holds its crosshair on a foe.
    pub fn of_body_on(body: Position, point: Position, boom: f32) -> Self {
        let distance_m = body.horizontal_distance(point);
        let aside = (SHOULDER_RIGHT_M / distance_m).min(1.0).asin();
        let yaw = yaw_gap(0.0, yaw_toward(body, point) + aside);
        let ahead_m = (distance_m * aside.cos()).max(LEAST_AHEAD_M);
        let drop_m = body.z + CAMERA_RISE_M - point.z;
        Self::of_body(body, yaw, drop_m.atan2(ahead_m), boom, STILL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLOSE_M: f32 = 0.01;
    const BOOM: f32 = 4.0;
    const PITCH: f32 = 0.2;

    /// The camera of a body at `body` with boom `boom`, yaw `yaw`, trailing `lag`.
    fn camera_of(body: Position, yaw: f32, boom: f32, lag: [f32; 2]) -> CameraView {
        let velocity = lag.map(|axis| axis / CAMERA_LAG_S);
        CameraView::of_body(body, yaw, PITCH, boom, velocity)
    }

    fn at(x: f32, y: f32) -> Position {
        Position { x, y, z: 10.0 }
    }

    #[test]
    fn the_camera_of_a_body_puts_the_same_body_back_on_its_boom() {
        const YAW: f32 = 0.7;
        const VELOCITY: [f32; 2] = [-2.0, 4.5];
        let body = at(500.0, 300.0);
        let view = CameraView::of_body(body, YAW, PITCH, BOOM, VELOCITY);
        let back = view.body(BOOM, VELOCITY);
        assert!((back.x - body.x).abs() < CLOSE_M, "{back:?}");
        assert!((back.y - body.y).abs() < CLOSE_M, "{back:?}");
        assert!((back.z - body.z).abs() < CLOSE_M, "{back:?}");
    }

    /// The camera of a body with its crosshair on a point puts the same body back on its boom,
    /// and its look passes through the point: one beside the body, one lower and behind it,
    /// one nearer than the shoulder's offset.
    #[test]
    fn the_camera_with_its_crosshair_on_a_point_looks_through_it_from_the_same_body() {
        const NEAR_M: f32 = 0.3;
        let body = Position {
            x: 12134.1,
            y: 5266.3,
            z: 51.3,
        };
        let beside = Position {
            x: body.x - 2.1,
            y: body.y + 0.4,
            z: body.z + 0.5,
        };
        let behind = Position {
            x: body.x + 6.0,
            y: body.y - 9.0,
            z: body.z - 3.0,
        };
        for point in [beside, behind] {
            let view = CameraView::of_body_on(body, point, BOOM);
            let back = view.body(BOOM, STILL);
            assert!(back.horizontal_distance(body) < CLOSE_M, "{back:?}");
            assert!((back.z - body.z).abs() < CLOSE_M, "{back:?}");
            let (forward, _) = yaw_axes(view.yaw);
            let level_m = view.camera.horizontal_distance(point);
            let along_m = level_m / view.pitch.cos();
            let on_look = Position {
                x: view.camera.x + forward[0] * level_m,
                y: view.camera.y + forward[1] * level_m,
                z: view.camera.z - along_m * view.pitch.sin(),
            };
            assert!(on_look.horizontal_distance(point) < CLOSE_M, "{on_look:?}");
            assert!((on_look.z - point.z).abs() < CLOSE_M, "{on_look:?}");
        }
        let near = Position {
            x: body.x,
            y: body.y + NEAR_M,
            z: body.z + 1.0,
        };
        let view = CameraView::of_body_on(body, near, BOOM);
        let back = view.body(BOOM, STILL);
        assert!(back.horizontal_distance(body) < CLOSE_M, "{back:?}");
        assert!(view.pitch > 0.0 && view.pitch < std::f32::consts::FRAC_PI_2);
    }

    #[test]
    fn the_feet_are_below_the_camera_by_the_rise_and_the_boom() {
        let body = Position {
            x: 1.0,
            y: 2.0,
            z: 22.5,
        };
        let view = camera_of(body, 0.3, BOOM, [0.0; 2]);
        assert!((view.body(BOOM, [0.0; 2]).z - body.z).abs() < CLOSE_M);
    }
}
