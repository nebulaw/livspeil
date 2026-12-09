// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Pieces shared by the nested and the TTY backends: the calloop data
//! type, the Wayland socket and display sources, backend-independent input
//! translation and client spawning.

use std::{
    process::{Child, Command},
    sync::Arc,
};

use smithay::{
    backend::input::{
        AbsolutePositionEvent, Axis, ButtonState, InputBackend, InputEvent, KeyState,
        KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
    },
    reexports::{
        calloop::{Interest, LoopHandle, Mode as PollMode, PostAction, generic::Generic},
        wayland_server::Display,
    },
    wayland::socket::ListeningSocketSource,
};

use crate::state::{ClientState, FloorState};

/// Keep a client-controlled command useful in diagnostics without allowing a
/// malformed launch option to create an unbounded log record.
const MAX_COMMAND_LOG_BYTES: usize = 512;

/// Data owned by the event loop.
pub struct Data {
    pub state: FloorState,
    pub display: Display<FloorState>,
}

impl std::fmt::Debug for Data {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Data")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

/// Fatal error of a backend.
#[derive(Debug)]
pub struct BackendError(pub String);

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for BackendError {}

/// Wrap an error with what was being attempted.
pub fn ctx(what: &str, err: impl std::fmt::Display) -> BackendError {
    BackendError(format!("{what}: {err}"))
}

/// Give a nested client only the compositor-owned session identity.
///
/// In particular, remove `WAYLAND_SOCKET` as well as `DISPLAY`: either
/// inherited value can route a client to the compositor that hosts this
/// nested instance. If this Floor owns XWayland, `x11_display` adds its
/// display after the inherited value has been removed. Keeping this policy
/// beside the spawn helpers makes the development, TTY-adjacent and Live
/// launch paths agree.
pub fn configure_client_environment(
    command: &mut Command,
    socket_name: &str,
    x11_display: Option<u32>,
) {
    command
        .env("WAYLAND_DISPLAY", socket_name)
        .env("XDG_SESSION_TYPE", "wayland")
        .env("XDG_CURRENT_DESKTOP", "Livspeil")
        .env("XDG_SESSION_DESKTOP", "livspeil")
        .env_remove("WAYLAND_SOCKET")
        .env_remove("DISPLAY");
    if let Some(display) = x11_display {
        command.env("DISPLAY", format!(":{display}"));
    }
}

/// Create the listening socket and the display dispatch source. Returns the
/// socket name (`wayland-N`) for `WAYLAND_DISPLAY`.
pub fn insert_wayland_sources(
    handle: &LoopHandle<'_, Data>,
    display: &mut Display<FloorState>,
) -> Result<String, BackendError> {
    let socket = ListeningSocketSource::new_auto().map_err(|e| ctx("wayland socket", e))?;
    let name = socket.socket_name().to_string_lossy().into_owned();
    handle
        .insert_source(socket, |stream, _, data| {
            if let Err(err) = data
                .display
                .handle()
                .insert_client(stream, Arc::new(ClientState::default()))
            {
                tracing::warn!("client rejected: {err}");
            }
        })
        .map_err(|e| ctx("socket source", e))?;

    // The display's poll fd wakes the loop when clients send requests.
    let poll_fd = display
        .backend()
        .poll_fd()
        .try_clone_to_owned()
        .map_err(|e| ctx("poll fd", e))?;
    handle
        .insert_source(
            Generic::new(poll_fd, Interest::READ, PollMode::Level),
            |_, _, data| {
                if let Err(err) = data.display.dispatch_clients(&mut data.state) {
                    tracing::warn!("dispatch: {err}");
                }
                Ok(PostAction::Continue)
            },
        )
        .map_err(|e| ctx("display source", e))?;
    Ok(name)
}

/// Translate backend input into Floor state changes.
pub fn handle_input<B: InputBackend>(state: &mut FloorState, event: InputEvent<B>) {
    match event {
        InputEvent::Keyboard { event } => {
            state.key(event.key_code(), event.state() == KeyState::Pressed);
        }
        InputEvent::PointerMotion { event } => {
            let (x, y) = state.pointer;
            state.pointer_motion(x + event.delta_x(), y + event.delta_y());
        }
        InputEvent::PointerMotionAbsolute { event } => {
            let (w, h) = state.output_size();
            state.pointer_motion(event.x_transformed(w), event.y_transformed(h));
        }
        InputEvent::PointerButton { event } => {
            state.pointer_button(event.button_code(), event.state() == ButtonState::Pressed);
        }
        InputEvent::PointerAxis { event } => {
            let step = |axis| {
                event
                    .amount(axis)
                    .or_else(|| event.amount_v120(axis).map(|v| v * 15.0 / 120.0))
                    .unwrap_or(0.0)
            };
            state.pointer_axis(step(Axis::Horizontal), step(Axis::Vertical));
        }
        _ => {}
    }
}

/// Spawned clients; killed on drop.
#[derive(Debug, Default)]
pub struct Children(Vec<Child>);

impl Children {
    /// Start `cmd` through `sh -c` with `WAYLAND_DISPLAY` set (and `DISPLAY`
    /// removed so X11 apps do not leak into the host).
    pub fn spawn(&mut self, cmd: &str, socket_name: &str) {
        self.reap_finished();
        let mut command = shell_command(cmd);
        configure_client_environment(&mut command, socket_name, None);
        match command.spawn() {
            Ok(c) => self.0.push(c),
            Err(err) => {
                tracing::warn!(command = %bounded_command(cmd), %err, "cannot start client")
            }
        }
    }

    /// Reap children that have exited so repeated client launches cannot
    /// accumulate zombies until the backend itself is dropped.
    fn reap_finished(&mut self) {
        self.0
            .retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_))));
    }
}

/// Build a shell command without allowing a command beginning with `-` to be
/// parsed as another shell option. The argument after `-c` supplies `$0`.
fn shell_command(cmd: &str) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", "--", cmd]);
    command
}

fn bounded_command(command: &str) -> String {
    if command.len() <= MAX_COMMAND_LOG_BYTES {
        return command.to_owned();
    }
    let mut end = MAX_COMMAND_LOG_BYTES.saturating_sub('…'.len_utf8());
    while !command.is_char_boundary(end) {
        end = end.saturating_sub(1);
    }
    let mut bounded = command[..end].to_owned();
    bounded.push('…');
    bounded
}

impl Drop for Children {
    fn drop(&mut self) {
        for c in &mut self.0 {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::{OsStr, OsString};
    use std::process::Command;
    use std::time::{Duration, Instant};

    use super::{
        Children, MAX_COMMAND_LOG_BYTES, bounded_command, configure_client_environment,
        shell_command,
    };

    fn value(command: &Command, name: &str) -> Option<OsString> {
        command
            .get_envs()
            .find_map(|(key, value)| (key == OsStr::new(name)).then(|| value.map(OsString::from)))
            .flatten()
    }

    #[test]
    fn nested_client_environment_replaces_outer_display_and_socket() {
        let mut command = Command::new("true");
        configure_client_environment(&mut command, "wayland-42", None);

        assert_eq!(
            value(&command, "WAYLAND_DISPLAY"),
            Some("wayland-42".into())
        );
        assert_eq!(value(&command, "XDG_SESSION_TYPE"), Some("wayland".into()));
        assert_eq!(
            value(&command, "XDG_CURRENT_DESKTOP"),
            Some("Livspeil".into())
        );
        assert_eq!(
            value(&command, "XDG_SESSION_DESKTOP"),
            Some("livspeil".into())
        );
        assert_eq!(value(&command, "WAYLAND_SOCKET"), None);
        assert_eq!(value(&command, "DISPLAY"), None);

        configure_client_environment(&mut command, "wayland-42", Some(7));
        assert_eq!(value(&command, "DISPLAY"), Some(":7".into()));
    }

    #[test]
    fn shared_children_reap_finished_processes_before_new_launches() {
        let mut children = Children::default();
        children.spawn("exit 0", "wayland-42");

        let deadline = Instant::now() + Duration::from_secs(1);
        while !matches!(children.0[0].try_wait(), Ok(Some(_))) {
            assert!(Instant::now() < deadline, "shell child did not exit");
            std::thread::yield_now();
        }

        children.spawn("sleep 1", "wayland-42");
        assert_eq!(children.0.len(), 1);
    }

    #[test]
    fn client_command_diagnostics_are_bounded_at_utf8_boundaries() {
        let command = "é".repeat(MAX_COMMAND_LOG_BYTES);
        let bounded = bounded_command(&command);
        assert!(bounded.len() <= MAX_COMMAND_LOG_BYTES);
        assert!(bounded.ends_with('…'));
        assert!(bounded.is_char_boundary(bounded.len()));
    }

    #[test]
    fn shell_command_keeps_a_leading_dash_in_the_script() {
        let command = shell_command("--not-a-shell-option");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args,
            [
                OsStr::new("-c"),
                OsStr::new("--"),
                OsStr::new("--not-a-shell-option")
            ]
        );
    }
}
