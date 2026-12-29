//! The slides of a presentation as an office program draws them. The page of the application lays a presentation out
//! at once, and not everything in it as such a program does. Where one is there, its pages take the place of that
//! layout as soon as they are made; nobody waits for them, and nothing is said when there are none.

use std::path::PathBuf;
use std::sync::Arc;

use codepuppy_contracts::entities::{CanonicalDirectory, WindowId};
use codepuppy_contracts::primitives::Sha256Digest;

use crate::PreviewRequestId;
use crate::integrity::MAX_PREVIEW_BYTES;
use crate::office::CancellationToken;

/// A presentation with this many slides stays as the page lays it out: an office program takes too long for it
/// (`HUGE_DECK_SLIDES` of the released client).
pub(crate) const MANY_SLIDES: usize = 200;

/// The slides of one presentation, for an office program to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlidesJob {
    pub window: WindowId,
    pub request: PreviewRequestId,
    /// The folder of the workspace the presentation is in.
    pub folder: CanonicalDirectory,
    /// The presentation, by its real path.
    pub file: PathBuf,
    /// The digest of what is shown of it. The program draws nothing else.
    pub source_digest: Sha256Digest,
    /// Cancelled as soon as the presentation is not shown any more.
    pub cancel: CancellationToken,
}

impl SlidesJob {
    /// What its pages are kept under as the office program `pin` draws them: neither other slides nor another program
    /// makes the same.
    pub fn kept_as(&self, pin: Sha256Digest) -> String {
        format!("{}.{}.pdf", self.source_digest.to_hex(), pin.to_hex())
    }
}

/// Whether a folder of this `name` is one the extension draws slides in (`DOCUMENT_PREVIEW_JOB_PREFIX`). One that is
/// there while none are drawn was left behind.
pub fn is_slides_folder(name: &str) -> bool {
    name.starts_with("preview-")
}

/// The pages an office program made of a presentation: a PDF that can be shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DrawnSlides {
    pub(crate) digest: Sha256Digest,
    pub(crate) bytes: Arc<[u8]>,
}

impl DrawnSlides {
    /// The largest PDF that is shown.
    pub const MOST_BYTES: u64 = MAX_PREVIEW_BYTES;

    /// `None` for bytes that are no PDF, or one too large to be shown.
    pub fn of(bytes: Vec<u8>) -> Option<Self> {
        let is_shown = bytes.starts_with(b"%PDF-") && bytes.len() as u64 <= Self::MOST_BYTES;
        is_shown.then(|| Self { digest: Sha256Digest::hash_bytes(&bytes), bytes: Arc::from(bytes) })
    }

    pub const fn digest(&self) -> Sha256Digest {
        self.digest
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// Has an office program draw slides ([`crate::Effect::DrawSlides`]).
pub trait SlidesPort: Send + Sync {
    /// The pages of `job`. `None` when there is no such program here, when it could not draw them and when nobody
    /// waits for them any more. It may take minutes, so it is never called where windows are drawn.
    fn draw(&self, job: &SlidesJob) -> Option<DrawnSlides>;

    /// Nobody waits for `request` any more: [`Self::draw`] returns soon. Called where windows are drawn.
    fn stop(&self, request: PreviewRequestId);
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The same slides drawn by the same program are kept under one name, and whatever differs has another.
    #[test]
    fn slides_are_kept_by_what_they_were_drawn_from_and_with() {
        let [slides, others, pin, next] = ["a", "b", "1", "2"].map(|of| Sha256Digest::hash_bytes(of.as_bytes()));
        let job = |source_digest| SlidesJob {
            window: WindowId::new(1),
            request: PreviewRequestId::new(1),
            folder: CanonicalDirectory::new("/work").unwrap(),
            file: PathBuf::from("/work/deck.pptx"),
            source_digest,
            cancel: CancellationToken::default(),
        };
        let kept = job(slides).kept_as(pin);
        assert_eq!(kept, format!("{}.{}.pdf", slides.to_hex(), pin.to_hex()));
        assert_eq!(SlidesJob { window: WindowId::new(2), ..job(slides) }.kept_as(pin), kept);
        assert!(job(others).kept_as(pin) != kept && job(slides).kept_as(next) != kept);
        assert_eq!(["preview-1a2b", "job-1", "preview"].map(is_slides_folder), [true, false, false]);
    }
}
