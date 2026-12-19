// SPDX-FileCopyrightText: 2026 Livspeil contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Shared-memory pictures: who has each, and what it is charged.
//!
//! A picture is either kept by the Floor, in the content of the surface it
//! shows ([`StoredPicture`]), or lent to Live ([`Lendings`]). Both carry its
//! charge, so it is charged from its allocation until it is dropped, or given
//! back with nothing left to show it: once, and whatever happened to its
//! window, surface or client while Live had it.

use super::*;

/// A picture the Floor keeps, with what its client is charged for it.
#[derive(Debug)]
pub(super) struct StoredPicture {
    pub(super) picture: Picture,
    charge: Charge,
}

impl StoredPicture {
    /// A black `width` by `height` picture charged to `payer`, or nothing
    /// when its budget or the memory does not allow it.
    fn allocate(budget: &Budget, payer: Payer, width: u32, height: u32) -> Option<Self> {
        let bytes = (width as usize)
            .checked_mul(height as usize)?
            .checked_mul(4)?;
        let charge = budget.charge(payer, bytes).ok()?;
        let picture = Picture::try_new(width, height).ok()?;
        Some(Self { picture, charge })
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

impl ServerState {
    /// Read what changed of `buffer` (`damage`, buffer pixels), shown as
    /// `view`, into `kept` or, without it, all of it into a new picture. A
    /// buffer that cannot be read, or does not fit `client`'s budget, ends
    /// it; nothing comes of a buffer that is not shared memory.
    pub(super) fn read_picture(
        &mut self,
        client: ClientKey,
        kept: Option<StoredPicture>,
        view: View,
        buffer: &WlBuffer,
        damage: Area,
    ) -> Option<StoredPicture> {
        let (width, height) = (view.crop.width, view.crop.height);
        let (mut stored, area) = match kept {
            Some(stored) => (stored, view.crop.damage(damage)),
            None => {
                let payer = Payer::Client(client);
                let Some(stored) = StoredPicture::allocate(&self.shm, payer, width, height) else {
                    tracing::warn!(
                        client = client.0,
                        width,
                        height,
                        "floor: shared-memory picture budget exhausted"
                    );
                    buffer.post_error(2u32, "shared-memory picture budget exhausted");
                    return None;
                };
                let all = stored.picture.whole();
                (stored, all)
            }
        };
        let picture = &mut stored.picture;
        match shm::read_into(buffer, view.crop, area, picture, &mut self.scratch) {
            Ok(()) => {}
            Err(ReadError::Foreign) => return None,
            Err(ReadError::Io(e)) => {
                tracing::info!("floor server: unreadable buffer ({e}): client disconnected");
                buffer.post_error(2u32, format!("the buffer cannot be read: {e}"));
                return None;
            }
        }
        picture.opaque = view.opaque;
        picture.logical = view.logical;
        picture.changed = picture.changed.union(area);
        Some(stored)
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
        let Some((buffer, damage)) = content.held.take() else {
            return;
        };
        match of {
            PartOf::Root => self.show(index, &buffer, damage),
            PartOf::Child(part) => {
                if let Some(surface) = self.surfaces.get(&surface).cloned() {
                    self.show_child(index, part, &surface, &buffer, damage);
                }
            }
        }
        buffer.release();
    }
}

#[cfg(test)]
mod tests {
    use smithay::reexports::wayland_server::backend::ObjectId;

    use super::*;

    const CLIENT: Payer = Payer::Client(ClientKey(1));
    const WINDOW: WindowId = WindowId(1);

    fn stored(budget: &Budget, side: u32) -> StoredPicture {
        StoredPicture::allocate(budget, CLIENT, side, side).expect("fits")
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
