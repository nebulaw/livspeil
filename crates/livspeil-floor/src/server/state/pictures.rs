// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared-memory pictures: who has each, and what it is charged.
//!
//! A picture is either kept by the Floor, in the content of the surface it
//! shows ([`StoredPicture`]), or lent to Live ([`Lendings`]). Both carry its
//! charge, so it is charged from its allocation until it is dropped, or given
//! back with nothing left to show it: once, and whatever happened to its
//! window, surface or client while Live had it. A buffer there is no room to
//! make a picture of waits, as a GPU buffer does (`super::room`).

use super::*;

/// A picture the Floor keeps, with what its client is charged for it.
#[derive(Debug)]
pub(super) struct StoredPicture {
    pub(super) picture: Picture,
    charge: Charge,
}

impl StoredPicture {
    /// A black `width` by `height` picture charged to `payer` in the place of
    /// `old`, which goes only if there is room for the new one. Memory the
    /// system does not have is no room for anyone.
    fn replace(
        budget: &Budget,
        payer: Payer,
        (width, height): (u32, u32),
        old: &mut Option<Self>,
    ) -> Result<Self, NoRoom> {
        let bytes = Self::bytes((width, height));
        budget.fits(payer, bytes, old.as_ref().map(|old| &old.charge))?;
        let picture = Picture::try_new(width, height).map_err(|_| NoRoom::Total)?;
        *old = None;
        let charge = budget.charge(payer, bytes)?;
        Ok(Self { picture, charge })
    }

    /// Its size, pixels.
    fn size(&self) -> (u32, u32) {
        (self.picture.width, self.picture.height)
    }

    /// What a picture of this size is charged.
    fn bytes((width, height): (u32, u32)) -> usize {
        (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
    }
}

/// A picture Live has.
#[derive(Debug)]
struct Lending {
    /// The window whose frame carried it.
    window: WindowId,
    /// The surface it shows.
    surface: ObjectId,
    charge: Charge,
}

/// The pictures Live has, by the number each was lent under. A number is
/// given once, so a return settles the lending it names and no other.
#[derive(Debug, Default)]
pub(super) struct Lendings {
    /// The last lending's number.
    last: u64,
    out: HashMap<u64, Lending>,
}

impl Lendings {
    /// Number `stored` and file what it is charged; the picture goes to Live
    /// in a frame of `window`, as the content of `surface`.
    pub(super) fn lend(
        &mut self,
        window: WindowId,
        surface: ObjectId,
        stored: StoredPicture,
    ) -> Picture {
        let StoredPicture {
            mut picture,
            charge,
        } = stored;
        self.last += 1;
        picture.lend = self.last;
        self.out.insert(
            self.last,
            Lending {
                window,
                surface,
                charge,
            },
        );
        picture
    }

    /// Live gave `picture` back in a frame of `window`: the picture is the
    /// Floor's again, with its charge and the surface it was lent for. A
    /// picture given back before, or lent for another window, is nothing.
    fn take_back(
        &mut self,
        window: WindowId,
        picture: Picture,
    ) -> Option<(ObjectId, StoredPicture)> {
        let Entry::Occupied(lending) = self.out.entry(picture.lend) else {
            return None;
        };
        if lending.get().window != window {
            return None;
        }
        let Lending {
            surface, charge, ..
        } = lending.remove();
        Some((surface, StoredPicture { picture, charge }))
    }

    /// How many pictures Live has.
    pub(super) fn len(&self) -> usize {
        self.out.len()
    }
}

/// Why a shared-memory buffer was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NotRead {
    /// There is no room for its picture; the surface has what it had.
    NoRoom(NoRoom),
    /// It cannot be, and never will.
    Unreadable,
}

impl ServerState {
    /// Show shared-memory `buffer`, committed on `surface` (`part` of window
    /// `index`) with `damage`, or keep it until Live gives back the picture it
    /// has of the surface: the one it replaces is let go then, and what both
    /// changed is read.
    pub(super) fn show_shared(
        &mut self,
        index: usize,
        part: PartOf,
        surface: &WlSurface,
        buffer: WlBuffer,
        damage: Area,
    ) {
        let Some(content) = self.part_state_mut(index, part) else {
            tracing::error!(?part, "floor: a surface's ledger disappeared before a read");
            buffer.release();
            return;
        };
        if content.lent.is_some() {
            let before = content.held.as_ref().map(|&(_, before)| before);
            let damage = before.map_or(damage, |before| before.union(damage));
            let older = content.take_held();
            content.held = Some((buffer.clone(), damage));
            self.drop_unsent(older, Some(&buffer));
            return;
        }
        match part {
            PartOf::Root => self.show(index, buffer, damage),
            PartOf::Child(part) => self.show_child(index, part, surface, buffer, damage),
        }
    }

    /// The picture of `buffer`, committed on `surface` (`part` of window
    /// `index`) with `damage`, to show in place of all the surface had; the buffer goes back to its client. Without room for the
    /// picture, the surface keeps what it had and the buffer waits (A93).
    pub(super) fn take_picture(
        &mut self,
        index: usize,
        part: PartOf,
        surface: &WlSurface,
        buffer: WlBuffer,
        damage: Area,
    ) -> Option<StoredPicture> {
        match self.read_picture(index, part, &buffer, damage) {
            Ok(stored) => {
                let unsent = self
                    .part_state_mut(index, part)
                    .and_then(PartState::clear_gpu);
                self.drop_unsent(unsent, None);
                let read = Unsent {
                    buffer,
                    release: None,
                };
                self.drop_unsent(Some(read), None);
                Some(stored)
            }
            Err(NotRead::NoRoom(why)) => {
                let unsent = Unsent {
                    buffer,
                    release: None,
                };
                self.wait_for_room(index, part, surface, unsent, why);
                None
            }
            Err(NotRead::Unreadable) => {
                buffer.release();
                None
            }
        }
    }

    /// Read what changed of `buffer` (`damage`, buffer pixels) into the picture
    /// kept of `part` of window `index` or, without one of its size, all of it
    /// into a new picture. The whole buffer, whatever of it is shown: a later
    /// commit may show another part without a buffer (A02). A buffer that cannot be
    /// read ends its client; nothing comes of one that is not shared memory.
    fn read_picture(
        &mut self,
        index: usize,
        part: PartOf,
        buffer: &WlBuffer,
        damage: Area,
    ) -> Result<StoredPicture, NotRead> {
        let payer = self.payer(index);
        let content = self
            .part_state_mut(index, part)
            .ok_or(NotRead::Unreadable)?;
        let size = shm::layout(buffer).ok_or(NotRead::Unreadable)?.size();
        let mut kept = content.picture.take();
        let (mut stored, area) = match kept.take_if(|kept| !content.whole && kept.size() == size) {
            Some(stored) => (stored, damage.within(size)),
            None => match StoredPicture::replace(&self.shm, payer, size, &mut kept) {
                Ok(stored) => {
                    let all = stored.picture.whole();
                    (stored, all)
                }
                Err(why) => {
                    if let Some(content) = self.part_state_mut(index, part) {
                        content.picture = kept;
                    }
                    return Err(NotRead::NoRoom(why));
                }
            },
        };
        let picture = &mut stored.picture;
        match shm::read_into(buffer, area, picture, &mut self.scratch) {
            Ok(()) => {}
            Err(ReadError::Foreign) => return Err(NotRead::Unreadable),
            Err(ReadError::Io(e)) => {
                tracing::info!("floor server: unreadable buffer ({e}): client disconnected");
                buffer.post_error(2u32, format!("the buffer cannot be read: {e}"));
                return Err(NotRead::Unreadable);
            }
        }
        picture.changed = picture.changed.union(area);
        if let Some(content) = self.part_state_mut(index, part) {
            content.whole = false;
        }
        Ok(stored)
    }

    /// Whether there is room for the picture of shared-memory `buffer`, in place
    /// of the one kept of `part` of window `index`. A buffer that shows nothing
    /// on `surface` needs none.
    pub(super) fn has_room_for_picture(
        &self,
        index: usize,
        part: PartOf,
        surface: &WlSurface,
        buffer: &WlBuffer,
    ) -> bool {
        let (Some(_), Some(layout)) = (view_of(surface, buffer), shm::layout(buffer)) else {
            return true;
        };
        let window = &self.windows[index];
        let content = match part {
            PartOf::Root => Some(&window.content),
            PartOf::Child(part) => window.child_content.get(&part),
        };
        let kept = content.and_then(|content| content.picture.as_ref());
        let bytes = StoredPicture::bytes(layout.size());
        self.shm
            .fits(self.payer(index), bytes, kept.map(|kept| &kept.charge))
            .is_ok()
    }

    /// Live gave `picture` back in a frame of `window`. The surface it was
    /// lent for has it again, if it still waits for this one, and a buffer
    /// kept meanwhile is read. Otherwise nothing shows it any more (its
    /// surface closed, or lost its content, since) and it is dropped, and no
    /// longer charged.
    pub(super) fn picture_returned(&mut self, window: WindowId, picture: Picture) {
        let lend = picture.lend;
        let Some((surface, mut stored)) = self.lendings.take_back(window, picture) else {
            return;
        };
        let Some(index) = self.windows.iter().position(|w| w.id == window) else {
            return;
        };
        let of = if self.windows[index].content.lent == Some(lend) {
            PartOf::Root
        } else if let Some(&part) = self.surface_parts.get(&surface) {
            PartOf::Child(part)
        } else {
            return;
        };
        let Some(content) = self
            .part_state_mut(index, of)
            .filter(|content| content.lent == Some(lend))
        else {
            return;
        };
        content.lent = None;
        if content.gpu.is_none() {
            stored.picture.changed = Area::EMPTY;
            content.picture = Some(stored);
            content.dirty = false;
        }
        // Forgotten while it was lent: it goes whole to be shown again.
        let forgotten = matches!(of, PartOf::Child(_)) && !content.presented;
        if forgotten {
            content.forget_sent();
        }
        let held = content.held.take();
        if forgotten {
            self.pending_surface_frames.insert(window);
        }
        let Some((buffer, damage)) = held else {
            return;
        };
        let surface = match of {
            PartOf::Root => self.windows[index].surface.clone(),
            PartOf::Child(_) => self.surfaces.get(&surface).cloned(),
        };
        match surface {
            Some(surface) => self.show_shared(index, of, &surface, buffer, damage),
            None => buffer.release(),
        }
    }
}

#[cfg(test)]
mod tests {
    use smithay::reexports::wayland_server::backend::ObjectId;

    use super::*;

    const CLIENT: Payer = Payer::Connection(ClientKey(1));
    const WINDOW: WindowId = WindowId(1);

    fn stored(budget: &Budget, side: u32) -> StoredPicture {
        StoredPicture::replace(budget, CLIENT, (side, side), &mut None).expect("fits")
    }

    /// N150 (A69): a lending's number is never given again, and a number
    /// Live made up or used before settles nothing.
    #[test]
    fn n150_a_lending_is_settled_once_by_its_own_number_and_window() {
        let budget = Budget::new(1 << 20, 1 << 20);
        let mut lendings = Lendings::default();
        let first = lendings.lend(WINDOW, ObjectId::null(), stored(&budget, 4));
        let second = lendings.lend(WINDOW, ObjectId::null(), stored(&budget, 8));
        assert_ne!(first.lend, second.lend);
        assert_eq!((lendings.len(), budget.total()), (2, 64 + 256));

        let mut made_up = first.clone();
        made_up.lend = 0;
        assert!(lendings.take_back(WINDOW, made_up).is_none());
        assert!(lendings.take_back(WindowId(2), first.clone()).is_none());
        assert_eq!((lendings.len(), budget.total()), (2, 64 + 256));

        drop(lendings.take_back(WINDOW, first.clone()).expect("lent"));
        assert_eq!((lendings.len(), budget.total()), (1, 256));
        let third = lendings.lend(WINDOW, ObjectId::null(), stored(&budget, 4));
        assert_ne!(third.lend, first.lend, "a number used again");
        assert!(lendings.take_back(WINDOW, first).is_none());
        assert_eq!((lendings.len(), budget.total()), (2, 256 + 64));
    }

    /// N150: a picture kept between two lendings stays charged, once.
    #[test]
    fn n150_a_picture_lent_again_is_charged_once() {
        let budget = Budget::new(1 << 20, 1 << 20);
        let mut lendings = Lendings::default();
        let mut picture = lendings.lend(WINDOW, ObjectId::null(), stored(&budget, 8));
        for _ in 0..3 {
            let (_, kept) = lendings.take_back(WINDOW, picture).expect("lent");
            assert_eq!((lendings.len(), budget.total()), (0, 256));
            picture = lendings.lend(WINDOW, ObjectId::null(), kept);
            assert_eq!((lendings.len(), budget.total()), (1, 256));
        }
        drop(lendings.take_back(WINDOW, picture));
        assert_eq!(budget.total(), 0);
    }
}
