// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Explicit sync (`linux-drm-syncobj-v1`): the render node its timelines are
//! imported on, commits that wait for their acquire point, and the release
//! point of each commit.
//!
//! A commit's release point is one value, [`Release`], from the commit until
//! it is dropped, which signals it. It is kept with its surface, by the number
//! of its commit, which is part of the surface's double-buffered state
//! ([`Committed`]): so it goes with its commit whatever that waits for (its
//! acquire point, its parent, a FIFO barrier), and is dropped when a later
//! commit is applied or the surface is destroyed.
//!
//! A point owns its [`Timeline`], and with it the timeline's file and the
//! render node opening the timeline is on, which so closes with the last
//! timeline that needs it: nobody has to know who still does.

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

use std::sync::Mutex;

use super::*;

/// Commits of one client waiting on an acquire point. Each costs an
/// eventfd and a source in the loop, so a client that sets points it
/// never signals is cut off past this many.
const MAX_WAITS: usize = 64;

/// Surfaces of one client given another explicit sync object, not used yet.
const MAX_UNNOTED: usize = 64;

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
/// with the last [`Timeline`] that stayed on it (one whose object the client
/// destroyed is not moved).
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
    /// The timelines each client has, which Smithay moves to a new opening.
    timelines: HashMap<ClientId, Timelines>,
    /// The timelines of the points set for the next commit, by the object
    /// that set them.
    pending: HashMap<ObjectId, PendingPoints>,
    /// Surfaces whose object Smithay did not note (see [`note_object`]).
    unnoted: HashMap<ClientId, Vec<WlSurface>>,
    /// The release points of each surface's commits not handled yet, by the
    /// commit's number, and the last number given.
    releases: HashMap<ObjectId, BTreeMap<u64, Release>>,
    last_commit: u64,
}

/// A timeline a client imported: what keeps it usable. Points own a share of
/// it, as they work on after the client destroyed the timeline.
#[derive(Debug)]
struct Timeline {
    /// The render node opening it is on.
    opening: Mutex<DrmDeviceFd>,
    /// The place of its file.
    _file: HeldFile,
}

/// The timelines of a client whose objects it has not destroyed. An object is
/// known only from its first use (Smithay makes it, and does not say which it
/// made); until then its timeline is any of the `unused`, which are alike.
#[derive(Debug, Default)]
struct Timelines {
    unused: Vec<Arc<Timeline>>,
    used: HashMap<ObjectId, Arc<Timeline>>,
}

impl Timelines {
    /// The timeline of `object`, which is used now.
    fn of(&mut self, object: ObjectId) -> Option<Arc<Timeline>> {
        match self.used.entry(object) {
            Entry::Occupied(used) => Some(used.get().clone()),
            Entry::Vacant(first) => Some(first.insert(self.unused.pop()?).clone()),
        }
    }

    /// The client destroyed `object`: only its points still need its timeline.
    fn destroyed(&mut self, object: &ObjectId) {
        if self.used.remove(object).is_none() {
            self.unused.pop();
        }
    }

    fn all(&self) -> impl Iterator<Item = &Arc<Timeline>> {
        self.unused.iter().chain(self.used.values())
    }
}

/// The timelines of the points a client set for a surface's next commit.
#[derive(Debug, Default)]
struct PendingPoints {
    acquire: Option<Arc<Timeline>>,
    release: Option<Arc<Timeline>>,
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
        self.unnoted.retain(|client, _| lives(client));
        self.due |= self.any;
    }
}

/// A commit's release point, signalled when this is dropped: the client may
/// use its buffer again.
#[derive(Debug)]
pub(super) struct Release {
    point: DrmSyncPoint,
    _timeline: Arc<Timeline>,
}

impl Drop for Release {
    fn drop(&mut self) {
        if let Err(e) = self.point.signal() {
            tracing::debug!("floor server: cannot signal a release point: {e}");
        }
    }
}

/// The number of a surface's last commit that attached a buffer or removed it
/// (0: none), double-buffered with the rest of the commit.
#[derive(Debug, Default)]
struct Committed(u64);

impl Cacheable for Committed {
    fn commit(&mut self, _dh: &DisplayHandle) -> Self {
        Committed(std::mem::take(&mut self.0))
    }

    fn merge_into(self, into: &mut Self, _dh: &DisplayHandle) {
        // Other commits leave the buffer, and so its release point.
        if self.0 != 0 {
            *into = self;
        }
    }
}

/// The pre-commit hook of a surface with explicit sync.
struct CommitHook(HookId);

/// A commit waiting on an acquire point.
#[derive(Debug)]
pub(super) struct Wait {
    pub(super) client: ClientKey,
    pub(super) surface: ObjectId,
    /// The source that wakes it, and the place of its eventfd.
    token: RegistrationToken,
    _file: HeldFile,
    /// The kernel forgets who waits on a timeline that is gone.
    _timeline: Arc<Timeline>,
}

impl ServerState {
    /// Take the release point of the commit `surface` last applied, so that it
    /// is handled once. Those of commits it replaced unseen are signalled.
    pub(super) fn take_release(&mut self, surface: &WlSurface) -> Option<Release> {
        let releases = &mut self.syncobj.as_mut()?.releases;
        let Entry::Occupied(mut of_surface) = releases.entry(surface.id()) else {
            return None;
        };
        let applied = with_states(surface, |states| {
            states.cached_state.get::<Committed>().current().0
        });
        let later = of_surface.get_mut().split_off(&applied);
        let mut handled = std::mem::replace(of_surface.get_mut(), later);
        let release = of_surface.get_mut().remove(&applied);
        if of_surface.get().is_empty() {
            of_surface.remove();
        }
        handled.clear();
        release
    }

    /// `surface` is destroyed: its commits not applied never will be, however
    /// long something keeps a handle of it.
    pub(super) fn forget_releases(&mut self, surface: &WlSurface) {
        if let Some(syncobj) = self.syncobj.as_mut() {
            syncobj.releases.remove(&surface.id());
            for unnoted in syncobj.unnoted.values_mut() {
                unnoted.retain(|other| other != surface);
            }
        }
    }

    /// Take over the points of the commit pending on `surface`: the commit
    /// keeps its release point, and waits for its acquire point.
    fn take_points(&mut self, surface: &WlSurface) {
        let Some(syncobj) = self.syncobj.as_mut() else {
            return;
        };
        let timelines = with_states(surface, synced_object)
            .and_then(|object| syncobj.pending.remove(&object.id()))
            .unwrap_or_default();
        syncobj.last_commit += 1;
        let commit = syncobj.last_commit;
        let (acquire, release, dmabuf) = with_states(surface, |states| {
            let mut points = states.cached_state.get::<DrmSyncobjCachedState>();
            let points = points.pending();
            let mut attributes = states.cached_state.get::<SurfaceAttributes>();
            let attached = attributes.pending().buffer.as_ref();
            if attached.is_some() {
                states.cached_state.get::<Committed>().pending().0 = commit;
            }
            let dmabuf = match attached {
                Some(BufferAssignment::NewBuffer(buffer)) => get_dmabuf(buffer).cloned().ok(),
                _ => None,
            };
            (
                points.acquire_point.take(),
                points.release_point.take(),
                dmabuf,
            )
        });
        if let (Some(point), Some(timeline)) = (release, timelines.release) {
            let release = Release {
                point,
                _timeline: timeline,
            };
            let of_surface = syncobj.releases.entry(surface.id()).or_default();
            of_surface.insert(commit, release);
        }
        if let (Some(point), Some(timeline)) = (acquire, timelines.acquire)
            && !self.wait_for_point(surface, &point, timeline)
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
        timeline: Arc<Timeline>,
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
        let file = match self.take_file(&client) {
            Ok(file) => file,
            Err(full) => {
                cut_off(&client, &self.dh, full.to_string());
                return true;
            }
        };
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
                _timeline: timeline,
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
        for timeline in syncobj.timelines.values().flat_map(Timelines::all) {
            if let Ok(mut opening) = timeline.opening.lock() {
                *opening = device.clone();
            }
        }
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
            unnoted: HashMap::new(),
            releases: HashMap::new(),
            last_commit: 0,
        });
    }

    /// `client` made an explicit sync object of `surface`: if Smithay did not
    /// note it, [`note_object`] will. A client with [`MAX_UNNOTED`] such
    /// surfaces already, which each first point looks through, is cut off.
    fn watch_unnoted(&mut self, client: &Client, surface: WlSurface) {
        let Some(syncobj) = self.syncobj.as_mut() else {
            return;
        };
        if with_states(&surface, synced_object).is_some() {
            return;
        }
        let unnoted = syncobj.unnoted.entry(client.id()).or_default();
        if unnoted.contains(&surface) {
            return;
        }
        if unnoted.len() >= MAX_UNNOTED {
            let why = format!("more than {MAX_UNNOTED} surfaces have a new sync object unused");
            return cut_off(client, &self.dh, why);
        }
        unnoted.push(surface);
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
        let timeline = Timeline {
            opening: Mutex::new(syncobj.device.clone()),
            _file: place,
        };
        let timelines = syncobj.timelines.entry(client.id()).or_default();
        timelines.unused.push(Arc::new(timeline));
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

/// Note `synced` as the object of its surface, if it is one of `client`'s
/// `unnoted`: Smithay 0.7 notes only a surface's first object, so after the
/// client destroyed that one and made another, neither its checks nor
/// [`synced_object`] would find it. Which surface it is of shows with its
/// first point: no other of them has one.
fn note_object(syncobj: &mut Syncobj, client: &ClientId, synced: &WpLinuxDrmSyncobjSurfaceV1) {
    let Some(unnoted) = syncobj.unnoted.get_mut(client) else {
        return;
    };
    let its = unnoted.iter().position(|surface| {
        with_states(surface, |states| {
            let mut points = states.cached_state.get::<DrmSyncobjCachedState>();
            let points = points.pending();
            points.acquire_point.is_some() || points.release_point.is_some()
        })
    });
    let Some(surface) = its.map(|its| unnoted.swap_remove(its)) else {
        return;
    };
    if unnoted.is_empty() {
        syncobj.unnoted.remove(client);
    }
    with_states(&surface, |states| {
        let kept = states
            .data_map
            .get::<RefCell<Option<WpLinuxDrmSyncobjSurfaceV1>>>();
        if let Some(mut kept) = kept.and_then(|kept| kept.try_borrow_mut().ok()) {
            *kept = Some(synced.clone());
        }
    });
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
            state.watch_unnoted(client, surface);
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
        let timeline = match &request {
            Request::SetAcquirePoint { timeline, .. }
            | Request::SetReleasePoint { timeline, .. } => Some(timeline.id()),
            _ => None,
        };
        if let Some(timeline) = timeline
            && let Some(syncobj) = state.syncobj.as_mut()
        {
            let timelines = syncobj.timelines.entry(client.id()).or_default();
            let timeline = timelines.of(timeline);
            let pending = syncobj.pending.entry(synced.id()).or_default();
            match &request {
                Request::SetAcquirePoint { .. } => pending.acquire = timeline,
                _ => pending.release = timeline,
            }
        }
        type Object = WpLinuxDrmSyncobjSurfaceV1;
        <DrmSyncobjState as Dispatch<Object, DrmSyncobjSurfaceData, Self>>::request(
            state, client, synced, request, data, dh, data_init,
        );
        if let Some(syncobj) = state.syncobj.as_mut() {
            note_object(syncobj, &client.id(), synced);
        }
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
            && let Some(timelines) = syncobj.timelines.get_mut(&client)
        {
            timelines.destroyed(&timeline.id());
        }
        type Object = WpLinuxDrmSyncobjTimelineV1;
        <DrmSyncobjState as Dispatch<Object, DrmSyncobjTimelineData, Self>>::destroyed(
            state, client, timeline, data,
        );
    }
}

#[cfg(test)]
mod tests;
