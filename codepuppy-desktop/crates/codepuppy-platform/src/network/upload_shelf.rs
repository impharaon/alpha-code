//! The files that are uploaded now, where the cloud transport finds them by their digest.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use codepuppy_contracts::primitives::Sha256Digest;

use super::upload::UploadSourcePort;

/// Hears once that a file is on its way.
pub type UnderWay = Box<dyn FnOnce() + Send>;

/// The files of the uploads that run now. The cloud lane sends one request at a time, so a file is
/// here only while its own request needs it.
#[derive(Default)]
pub struct UploadShelf(Mutex<BTreeMap<Sha256Digest, Upload>>);

struct Upload {
    bytes: Arc<[u8]>,
    /// How many of them have left.
    left: usize,
    under_way: Option<UnderWay>,
}

impl UploadShelf {
    fn files(&self) -> MutexGuard<'_, BTreeMap<Sha256Digest, Upload>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Offers `files` to the transport until the returned hold is dropped.
    pub fn hold(self: Arc<Self>, files: impl IntoIterator<Item = Arc<[u8]>>) -> HeldUploads {
        let of = |bytes: Arc<[u8]>| (Sha256Digest::hash_bytes(&bytes), Upload { bytes, left: 0, under_way: None });
        let files: BTreeMap<_, _> = files.into_iter().map(of).collect();
        let digests = files.keys().copied().collect();
        self.files().extend(files);
        HeldUploads { shelf: self, digests }
    }

    /// [`Self::hold`] of one file, and `under_way` hears it once the transport takes that along.
    pub fn hold_one(self: Arc<Self>, file: Arc<[u8]>, under_way: UnderWay) -> HeldUploads {
        let digest = Sha256Digest::hash_bytes(&file);
        let held = self.hold([file]);
        if let Some(upload) = held.shelf.files().get_mut(&digest) {
            upload.under_way = Some(under_way);
        }
        held
    }

    /// How much of the file `digest` has left, and of how much.
    pub fn sent(&self, digest: &Sha256Digest) -> Option<(usize, usize)> {
        self.files().get(digest).map(|upload| (upload.left, upload.bytes.len()))
    }
}

impl UploadSourcePort for UploadShelf {
    fn file(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>> {
        let (bytes, under_way) = {
            let mut files = self.files();
            let upload = files.get_mut(digest)?;
            (Arc::clone(&upload.bytes), upload.under_way.take())
        };
        if let Some(tell) = under_way {
            tell();
        }
        Some(bytes)
    }

    fn left(&self, digest: &Sha256Digest, bytes: usize) {
        if let Some(upload) = self.files().get_mut(digest) {
            upload.left = bytes;
        }
    }
}

/// Files on the shelf; dropping it takes them away.
pub struct HeldUploads {
    shelf: Arc<UploadShelf>,
    digests: Vec<Sha256Digest>,
}

impl Drop for HeldUploads {
    fn drop(&mut self) {
        let mut files = self.shelf.files();
        for digest in &self.digests {
            files.remove(digest);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// A file is there for the transport while its upload runs, says how much of it has left, and is told of once.
    #[test]
    fn a_file_is_on_the_shelf_while_it_is_held_and_is_told_of_once() {
        let (shelf, told) = (Arc::<UploadShelf>::default(), Arc::<AtomicUsize>::default());
        let file: Arc<[u8]> = Arc::from(&b"a clip"[..]);
        let digest = Sha256Digest::hash_bytes(&file);
        assert_eq!((shelf.file(&digest), shelf.sent(&digest)), (None, None));

        let hears = Arc::clone(&told);
        let held =
            Arc::clone(&shelf).hold_one(Arc::clone(&file), Box::new(move || _ = hears.fetch_add(1, Ordering::SeqCst)));
        assert_eq!((shelf.sent(&digest), told.load(Ordering::SeqCst)), (Some((0, 6)), 0));
        assert_eq!([shelf.file(&digest), shelf.file(&digest)], [Some(Arc::clone(&file)), Some(file)]);
        assert_eq!(told.load(Ordering::SeqCst), 1);
        shelf.left(&digest, 4);
        assert_eq!(shelf.sent(&digest), Some((4, 6)));

        drop(held);
        assert_eq!((shelf.file(&digest), shelf.sent(&digest)), (None, None));
        shelf.left(&digest, 6);
        assert_eq!(shelf.sent(&digest), None, "what is over says nothing any more");
    }

    #[test]
    fn letting_go_of_one_upload_leaves_the_files_of_another() {
        let shelf = Arc::<UploadShelf>::default();
        let [one, other]: [Arc<[u8]>; 2] = [&b"one"[..], &b"other"[..]].map(Arc::from);
        let first = Arc::clone(&shelf).hold([Arc::clone(&one)]);
        let _second = Arc::clone(&shelf).hold([Arc::clone(&other)]);
        drop(first);
        let is_there = [one, other].map(|file| shelf.file(&Sha256Digest::hash_bytes(&file)).is_some());
        assert_eq!(is_there, [false, true]);
    }
}
