// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Explicit sync (`linux-drm-syncobj-v1`): the render node its timelines are
//! imported on, commits that wait for their acquire point, and the release
//! point of each commit.
//!
//! A commit's release point is one value, [`Release`], from the commit until
//! it is dropped, which signals it. It is part of the surface's
//! double-buffered state ([`Committed`]), so it goes with its commit whatever
//! that waits for (its acquire point, its parent, a FIFO barrier), and is
//! signalled when the commit is replaced or its surface goes. It owns the
//! render node opening it needs, which so closes with the last one that needs
//! it: nobody has to know who still does.

use smithay::backend::drm::WeakDrmDeviceFd;
use smithay::reexports::wayland_protocols::wp::linux_drm_syncobj::v1::server::{
    wp_linux_drm_syncobj_manager_v1::{self, WpLinuxDrmSyncobjManagerV1},
    wp_linux_drm_syncobj_surface_v1,
    wp_linux_drm_syncobj_timeline_v1::{self, WpLinuxDrmSyncobjTimelineV1},
};
use smithay::reexports::wayland_server::delegate_global_dispatch;
use smithay::utils::HookId;
use smithay::wayland::compositor::{Cacheable, remove_pre_commit_hook};
use smithay::wayland::drm_syncobj::{
    DrmSyncPoint, DrmSyncobjGlobalData, DrmSyncobjHandler, DrmSyncobjState, DrmSyncobjSurfaceData,
    DrmSyncobjTimelineData, supports_syncobj_eventfd,
};

use super::*;

/// Commits of one client waiting on an acquire point. Each costs an
/// eventfd and a source in the loop, so a client that sets points it
/// never signals is cut off past this many.
const MAX_WAITS: usize = 64;

/// Timelines imported since the render node was last opened again that
/// make it opened again (see [`Syncobj`]), and the least time between
/// two openings.
const REOPEN_IMPORTS: u64 = 32;
const REOPEN_GAP: Duration = Duration::from_secs(1);

/// The most openings of the render node at once, the one now included: a
/// client that keeps release points of ever newer ones only delays the next.
const MAX_OPENINGS: usize = 32;

/// The `linux-drm-syncobj-v1` global and Live's render node, through which
/// Smithay imports timelines and waits on them.
///
/// Smithay 0.7 never frees the handle of a timeline it imported (only
/// closing the device file does), and GPU clients import timelines as
/// they go (a swapchain made again on each resize). So the render node
/// is opened again when a client disconnects (once any timeline was
/// imported), or after [`REOPEN_IMPORTS`] imports, at most once per
/// [`REOPEN_GAP`]: Smithay imports the timelines still alive on the new file
/// (`update_device`), and the old file, with every handle on it, closes
/// with the last [`Release`] made under it (a timeline whose object the
/// client destroyed keeps the file it was imported on).
#[derive(Debug)]
pub(super) struct Syncobj {
    state: DrmSyncobjState,
    /// The render node opened now, and its number (`dev_t`).
    device: DrmDeviceFd,
    dev: u64,
    /// Every opening that may still be open.
    openings: Vec<WeakDrmDeviceFd>,
    /// Timelines imported since the last opening, and since the start.
    imports: u64,
    any: bool,
    /// The clients that imported a timeline, logged once each; the dead
    /// ones go when any client does.
    users: HashSet<ClientId>,
    /// It is to be opened again.
    due: bool,
    /// When it was last opened.
    opened: Instant,
    /// A timer will open it again.
    timer: bool,
    /// The places of the timelines each client imported, one a timeline.
    timelines: HashMap<ClientId, Vec<HeldFile>>,
    /// The points set for the next commit, by the object that set them.
    pending: HashMap<ObjectId, PendingPoints>,
}

/// The places of the points a client set for the next commit of a surface:
/// each point keeps its timeline's file open, also once the client destroyed
/// the timeline.
#[derive(Debug, Default)]
struct PendingPoints {
    acquire: Option<HeldFile>,
    release: Option<HeldFile>,
}

impl Syncobj {
    /// How many openings of the render node are open.
    fn openings(&mut self) -> usize {
        self.openings.retain(|opening| opening.upgrade().is_some());
        self.openings.len()
    }

    /// Clients went: forget those of its users that `lives` does not know,
    /// and open the render node again, which closes their timelines.
    pub(super) fn clients_gone(&mut self, lives: impl Fn(&ClientId) -> bool) {
        self.users.retain(&lives);
        self.timelines.retain(|client, _| lives(client));
        self.due |= self.any;
    }
}

/// A commit's release point, signalled when this is dropped: the client may
/// use its buffer again.
#[derive(Debug)]
pub(super) struct Release {
    point: DrmSyncPoint,
    /// The render node opening its timeline may live on.
    _opening: DrmDeviceFd,
    /// The place of its timeline's file.
    _file: Option<HeldFile>,
}

impl Drop for Release {
    fn drop(&mut self) {
        if let Err(e) = self.point.signal() {
            tracing::debug!("floor server: cannot signal a release point: {e}");
        }
    }
}

/// The release point of a surface's commit, double-buffered with the rest of
/// the commit.
#[derive(Debug, Default)]
struct Committed(Option<Release>);

impl Cacheable for Committed {
    fn commit(&mut self, _dh: &DisplayHandle) -> Self {
        Committed(self.0.take())
    }

    fn merge_into(self, into: &mut Self, _dh: &DisplayHandle) {
        // A commit without a buffer has no point, and replaces none.
        if self.0.is_some() {
            *into = self;
        }
    }
}

/// The pre-commit hook of a surface with explicit sync.
struct CommitHook(HookId);

/// Take the release point of the commit `surface` last applied, so that it is
/// handled once.
pub(super) fn take_release(surface: &WlSurface) -> Option<Release> {
    with_states(surface, |states| {
        let mut committed = states.cached_state.get::<Committed>();
        committed.current().0.take()
    })
}

/// A commit waiting on an acquire point.
#[derive(Debug)]
pub(super) struct Wait {
    pub(super) client: ClientKey,
    pub(super) surface: ObjectId,
    /// The source that wakes it, and the place of its eventfd.
    token: RegistrationToken,
    _file: Option<HeldFile>,
}

impl ServerState {
    /// Take over the points of the commit pending on `surface`: the commit
    /// keeps its release point, and waits for its acquire point.
    fn take_points(&mut self, surface: &WlSurface) {
        let Some(syncobj) = self.syncobj.as_mut() else {
            return;
        };
        let opening = syncobj.device.clone();
        let mut files = with_states(surface, synced_object)
            .and_then(|object| syncobj.pending.remove(&object.id()))
            .unwrap_or_default();
        let (acquire, dmabuf) = with_states(surface, |states| {
            let mut points = states.cached_state.get::<DrmSyncobjCachedState>();
            let points = points.pending();
            if let Some(point) = points.release_point.take() {
                states.cached_state.get::<Committed>().pending().0 = Some(Release {
                    point,
                    _opening: opening,
                    _file: files.release.take(),
                });
            }
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            let dmabuf = match attributes.pending().buffer.as_ref() {
                Some(BufferAssignment::NewBuffer(buffer)) => get_dmabuf(buffer).cloned().ok(),
                _ => None,
            };
            (points.acquire_point.take(), dmabuf)
        });
        if let Some(acquire) = acquire
            && !self.wait_for_point(surface, &acquire, files.acquire)
            && let Some(dmabuf) = dmabuf
        {
            self.wait_for_drawing(surface, &dmabuf);
        }
    }

    /// Block the commit pending on `surface` until `point` is signalled.
    /// False when it cannot wait on it. A client with [`MAX_WAITS`] commits
    /// waiting already is cut off instead.
    fn wait_for_point(
        &mut self,
        surface: &WlSurface,
        point: &DrmSyncPoint,
        file: Option<HeldFile>,
    ) -> bool {
        let (Some(client), Some(key)) = (surface.client(), self.client_key(surface)) else {
            return false;
        };
        if self.waits.values().filter(|w| w.client == key).count() >= MAX_WAITS {
            tracing::info!("floor server: too many commits waiting: client cut off");
            let why = format!("more than {MAX_WAITS} commits wait on acquire points");
            cut_off(&client, &self.dh, why);
            return true;
        }
        let (blocker, source) = match point.generate_blocker() {
            Ok(made) => made,
            Err(e) => {
                tracing::debug!("floor server: cannot wait on an acquire point: {e}");
                return false;
            }
        };
        self.next_wait += 1;
        let n = self.next_wait;
        let inserted = self.handle.insert_source(source, move |(), _, data| {
            data.state.waits.remove(&n);
            let dh = data.state.dh.clone();
            data.state
                .client_compositor_state(&client)
                .blocker_cleared(&mut data.state, &dh);
            Ok(())
        });
        let Ok(token) = inserted else {
            return false;
        };
        self.waits.insert(
            n,
            Wait {
                client: key,
                surface: surface.id(),
                token,
                _file: file,
            },
        );
        add_blocker(surface, blocker);
        true
    }

    /// Drop the waits `which` picks: the commits will never be applied.
    pub(super) fn drop_waits(&mut self, which: impl Fn(&Wait) -> bool) {
        let dropped = self.waits.extract_if(|_, wait| which(wait));
        for (_, wait) in dropped {
            self.handle.remove(wait.token);
        }
    }

    /// Open the render node again if it is due (see [`Syncobj`]), or set
    /// a timer when the last opening was too recent.
    pub(super) fn reopen_if_due(&mut self) {
        let Some(syncobj) = self.syncobj.as_mut() else {
            return;
        };
        // At the limit it stays due, for when an opening closes.
        if !syncobj.due || syncobj.openings() >= MAX_OPENINGS {
            return;
        }
        let since = syncobj.opened.elapsed();
        if since < REOPEN_GAP {
            if !syncobj.timer {
                syncobj.timer = true;
                let timer = Timer::from_duration(REOPEN_GAP - since);
                let set = self.handle.insert_source(timer, |_, (), data| {
                    if let Some(syncobj) = data.state.syncobj.as_mut() {
                        syncobj.timer = false;
                    }
                    data.state.reopen_if_due();
                    TimeoutAction::Drop
                });
                if set.is_err()
                    && let Some(syncobj) = self.syncobj.as_mut()
                {
                    syncobj.timer = false;
                }
            }
            return;
        }
        syncobj.due = false;
        syncobj.imports = 0;
        syncobj.opened = Instant::now();
        let file = match open_device(syncobj.dev) {
            Ok(file) => file,
            Err(e) => {
                tracing::debug!("floor server: render node not opened again: {e}");
                return;
            }
        };
        let device = DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(file)));
        syncobj.state.update_device(device.clone());
        syncobj.openings.push(device.downgrade());
        syncobj.device = device;
    }

    /// Offer `linux-drm-syncobj-v1` on render node `dev` (a `dev_t`), if
    /// its device can wait on a point with an eventfd; otherwise clients
    /// keep implicit sync.
    pub(super) fn offer_syncobj(&mut self, dev: u64) {
        if std::mem::replace(&mut self.syncobj_tried, true) {
            return;
        }
        let file = match open_device(dev) {
            Ok(file) => file,
            Err(e) => {
                tracing::info!("floor server: no explicit sync (render node: {e})");
                return;
            }
        };
        let device = DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(file)));
        if !supports_syncobj_eventfd(&device) {
            tracing::info!("floor server: no explicit sync (no syncobj eventfd)");
            return;
        }
        let state = DrmSyncobjState::new::<ServerState>(&self.dh, device.clone());
        self.syncobj = Some(Syncobj {
            state,
            openings: vec![device.downgrade()],
            device,
            dev,
            imports: 0,
            any: false,
            users: HashSet::new(),
            due: false,
            opened: Instant::now(),
            timer: false,
            timelines: HashMap::new(),
            pending: HashMap::new(),
        });
    }

    /// `client` imports a timeline, whose file has `place`.
    fn timeline_imported(&mut self, client: &Client, dh: &DisplayHandle, place: HeldFile) {
        let Some(syncobj) = self.syncobj.as_mut() else {
            return;
        };
        // Which clients use explicit sync (the seat's evidence for A48):
        // the first import of each, by its process.
        if syncobj.users.insert(client.id()) {
            // XWayland's socket pair reports the Floor's process.
            let xwayland = client
                .get_data::<smithay::xwayland::XWaylandClientData>()
                .is_some();
            tracing::info!(
                xwayland,
                pid = client.get_credentials(dh).map(|c| c.pid).unwrap_or(0),
                "floor server: a client uses explicit sync"
            );
        }
        syncobj
            .timelines
            .entry(client.id())
            .or_default()
            .push(place);
        syncobj.imports += 1;
        syncobj.any = true;
        syncobj.due |= syncobj.imports >= REOPEN_IMPORTS;
    }
}

/// The explicit sync object of a surface, if it has one (Smithay keeps it).
pub(super) fn synced_object(states: &SurfaceData) -> Option<WpLinuxDrmSyncobjSurfaceV1> {
    let kept = states
        .data_map
        .get::<RefCell<Option<WpLinuxDrmSyncobjSurfaceV1>>>()?;
    kept.try_borrow().ok()?.clone()
}

/// Disconnect `client`, for which no protocol error fits.
fn cut_off(client: &Client, dh: &DisplayHandle, why: String) {
    client.kill(
        dh,
        ProtocolError {
            code: 2,
            object_id: 1,
            object_interface: "wl_display".to_owned(),
            message: why,
        },
    );
}

/// Run [`ServerState::take_points`] with each commit of `surface`, after
/// Smithay's own hook, which checks the points and was just added.
fn hook_commits(surface: &WlSurface) {
    let hook = add_pre_commit_hook::<ServerState, _>(surface, |state, _dh, surface| {
        state.take_points(surface);
    });
    let older = with_states(surface, |states| {
        states
            .data_map
            .insert_if_missing(|| RefCell::new(None::<CommitHook>));
        let kept = states.data_map.get::<RefCell<Option<CommitHook>>>()?;
        kept.replace(Some(CommitHook(hook)))
    });
    if let Some(CommitHook(older)) = older {
        remove_pre_commit_hook(surface, older);
    }
}

/// Open the device file of `dev` (a `dev_t`) in `/dev/dri` to read and
/// write.
fn open_device(dev: u64) -> std::io::Result<File> {
    for entry in std::fs::read_dir("/dev/dri")? {
        let Ok(entry) = entry else {
            continue;
        };
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.file_type().is_char_device() || meta.rdev() != dev {
            continue;
        }
        let file = OpenOptions::new().read(true).write(true).open(&path)?;
        // The same device still (not replaced since it was looked at).
        let meta = file.metadata()?;
        if meta.file_type().is_char_device() && meta.rdev() == dev {
            return Ok(file);
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "no device in /dev/dri has that number",
    ))
}

impl DrmSyncobjHandler for ServerState {
    fn drm_syncobj_state(&mut self) -> Option<&mut DrmSyncobjState> {
        self.syncobj.as_mut().map(|s| &mut s.state)
    }
}

// Smithay's `delegate_drm_syncobj!`, but the files clients hand over have
// their places.
delegate_global_dispatch!(ServerState: [
    WpLinuxDrmSyncobjManagerV1: DrmSyncobjGlobalData
] => DrmSyncobjState);

impl Dispatch<WpLinuxDrmSyncobjManagerV1, ()> for ServerState {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &WpLinuxDrmSyncobjManagerV1,
        request: wp_linux_drm_syncobj_manager_v1::Request,
        data: &(),
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use wp_linux_drm_syncobj_manager_v1::{Error, Request};
        let synced = match &request {
            Request::ImportTimeline { .. } => match state.take_file(client) {
                Ok(place) => {
                    state.timeline_imported(client, dh, place);
                    None
                }
                Err(full) => {
                    resource.post_error(Error::InvalidTimeline, full.to_string());
                    return;
                }
            },
            Request::GetSurface { surface, .. } => Some(surface.clone()),
            _ => None,
        };
        <DrmSyncobjState as Dispatch<WpLinuxDrmSyncobjManagerV1, (), Self>>::request(
            state, client, resource, request, data, dh, data_init,
        );
        if let Some(surface) = synced {
            hook_commits(&surface);
        }
    }
}

impl Dispatch<WpLinuxDrmSyncobjSurfaceV1, DrmSyncobjSurfaceData> for ServerState {
    fn request(
        state: &mut Self,
        client: &Client,
        synced: &WpLinuxDrmSyncobjSurfaceV1,
        request: wp_linux_drm_syncobj_surface_v1::Request,
        data: &DrmSyncobjSurfaceData,
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        use wp_linux_drm_syncobj_surface_v1::Request;
        if matches!(
            request,
            Request::SetAcquirePoint { .. } | Request::SetReleasePoint { .. }
        ) {
            let place = match state.take_file(client) {
                Ok(place) => Some(place),
                // No error of this protocol fits.
                Err(full) => return cut_off(client, dh, full.to_string()),
            };
            if let Some(syncobj) = state.syncobj.as_mut() {
                let pending = syncobj.pending.entry(synced.id()).or_default();
                match request {
                    Request::SetAcquirePoint { .. } => pending.acquire = place,
                    _ => pending.release = place,
                }
            }
        }
        type Object = WpLinuxDrmSyncobjSurfaceV1;
        <DrmSyncobjState as Dispatch<Object, DrmSyncobjSurfaceData, Self>>::request(
            state, client, synced, request, data, dh, data_init,
        );
    }

    fn destroyed(
        state: &mut Self,
        _client: ClientId,
        synced: &WpLinuxDrmSyncobjSurfaceV1,
        _data: &DrmSyncobjSurfaceData,
    ) {
        if let Some(syncobj) = state.syncobj.as_mut() {
            syncobj.pending.remove(&synced.id());
        }
    }
}

impl Dispatch<WpLinuxDrmSyncobjTimelineV1, DrmSyncobjTimelineData> for ServerState {
    fn request(
        state: &mut Self,
        client: &Client,
        timeline: &WpLinuxDrmSyncobjTimelineV1,
        request: wp_linux_drm_syncobj_timeline_v1::Request,
        data: &DrmSyncobjTimelineData,
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        type Object = WpLinuxDrmSyncobjTimelineV1;
        <DrmSyncobjState as Dispatch<Object, DrmSyncobjTimelineData, Self>>::request(
            state, client, timeline, request, data, dh, data_init,
        );
    }

    fn destroyed(
        state: &mut Self,
        client: ClientId,
        timeline: &WpLinuxDrmSyncobjTimelineV1,
        data: &DrmSyncobjTimelineData,
    ) {
        if let Some(syncobj) = state.syncobj.as_mut()
            && let Entry::Occupied(mut places) = syncobj.timelines.entry(client.clone())
        {
            places.get_mut().pop();
            if places.get().is_empty() {
                places.remove();
            }
        }
        type Object = WpLinuxDrmSyncobjTimelineV1;
        <DrmSyncobjState as Dispatch<Object, DrmSyncobjTimelineData, Self>>::destroyed(
            state, client, timeline, data,
        );
    }
}

#[cfg(test)]
mod tests;
