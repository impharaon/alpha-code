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
