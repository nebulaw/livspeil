// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The scene view: the picture of the room, and where it is seen from
//! (viewport spec, section 6.2).

mod orbit;
mod pane;
mod source;

use livspeil_node_api::{Scene, SceneItem};
use livspeil_ui_core::SurfaceId;
use livspeil_world::Viewpoint;

pub use orbit::Orbit;
pub(crate) use pane::{Buttons, CONTEXT, FRAME_ALL, SceneView};
pub use source::SceneSource;

/// The surface the picture of the room is shown on.
pub const SCENE_SURFACE: SurfaceId = SurfaceId(1);

/// Whose eye the picture is.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Look {
    /// The room's camera, wherever its nodes put it.
    #[default]
    Room,
    /// The person's own, which is not saved.
    Free(Orbit),
}

/// What the scene view keeps. It belongs to the app, not to the room.
#[derive(Debug, Default)]
pub struct View3d {
    look: Look,
    /// The room `look` was chosen in ([`crate::canvas::Editor::room`]).
    room: u64,
    problem: Option<String>,
}

/// The room's camera: the last camera item, as with the surroundings.
#[must_use]
pub fn room_camera(scene: &Scene) -> Option<Viewpoint> {
    scene.items().iter().rev().find_map(|item| match item {
        SceneItem::Camera(c) => Some(Viewpoint {
            eye: c.position,
            target: c.target,
            fov: c.fov,
        }),
        _ => None,
    })
}

impl View3d {
    /// Whose eye is used in room number `room`: another room starts with
    /// its own camera.
    #[must_use]
    pub fn look(&self, room: u64) -> Look {
        if self.room == room {
            self.look
        } else {
            Look::Room
        }
    }

    /// Look with another eye.
    pub fn set_look(&mut self, room: u64, look: Look) {
        self.room = room;
        self.look = look;
    }

    /// Where `scene` of room number `room` is seen from.
    #[must_use]
    pub fn viewpoint(&self, room: u64, scene: &Scene) -> Viewpoint {
        match self.look(room) {
            Look::Room => room_camera(scene).unwrap_or_default(),
            Look::Free(orbit) => orbit.viewpoint(),
        }
    }

    /// The person's own eye, starting from where the picture is seen now.
    #[must_use]
    pub fn orbit(&self, room: u64, scene: &Scene) -> Orbit {
        match self.look(room) {
            Look::Free(orbit) => orbit,
            Look::Room => Orbit::from_viewpoint(self.viewpoint(room, scene)),
        }
    }

    /// Why there is no picture, if there can be none.
    #[must_use]
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Say why there can be no picture.
    pub fn fail(&mut self, problem: String) {
        self.problem = Some(problem);
    }
}

#[cfg(test)]
mod tests {
    use livspeil_node_api::scene::SceneCamera;

    use super::*;

    fn camera(x: f64) -> SceneItem {
        SceneItem::Camera(SceneCamera {
            position: [x, 2.0, 3.0],
            target: [0.0; 3],
            fov: 30.0,
        })
    }

    #[test]
    fn the_room_camera_is_followed_until_the_person_looks_for_themselves() {
        let one = Scene::new(vec![camera(1.0)]).unwrap();
        let two = Scene::new(vec![camera(1.0), camera(5.0)]).unwrap();
        let mut view = View3d::default();
        assert_eq!(view.viewpoint(0, &one).eye, [1.0, 2.0, 3.0]);
        assert_eq!(view.viewpoint(0, &two).eye, [5.0, 2.0, 3.0]);
        assert_eq!(view.viewpoint(0, &Scene::default()), Viewpoint::default());

        let mut orbit = view.orbit(0, &one);
        orbit.zoom(2.0);
        view.set_look(0, Look::Free(orbit));
        assert_eq!(view.viewpoint(0, &two), orbit.viewpoint());
        // Another room is seen through its own camera again.
        assert_eq!(view.look(1), Look::Room);
        assert_eq!(view.viewpoint(1, &two).eye, [5.0, 2.0, 3.0]);
    }
}
