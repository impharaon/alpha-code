//! Office conversion jobs and the rendition cache (AC-10).
//!
//! The bundled Office preview port converts verified bytes into pages. A job names the verified
//! digest it must render, its bounds and a cancellation token; pages come back in chunks and are
//! accepted only for that digest, in order, up to the page bound. A finished rendition is cached
//! by its source digest, so reopening unchanged content reuses its pages without converting again.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::primitives::Sha256Digest;

use crate::PreviewRequestId;
use crate::content::OfficeFormat;
use crate::service::MAX_TEXT_PREVIEW_BYTES;

/// Bounds of one conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OfficeLimits {
    /// Largest source the converter is given.
    pub max_bytes: u64,
    /// Most pages shown; the rest is announced as truncated.
    pub max_pages: u32,
    /// Pages per delivered chunk.
    pub pages_per_chunk: u32,
    /// Most text shown of all pages together; the rest is announced as omitted.
    pub max_text_bytes: usize,
    /// Most bytes the parts of a source may unpack to, however little they are packed.
    pub max_unpacked_bytes: usize,
}

impl Default for OfficeLimits {
    fn default() -> Self {
        Self {
            max_bytes: 64 * 1024 * 1024,
            max_pages: 200,
            pages_per_chunk: 8,
            max_text_bytes: MAX_TEXT_PREVIEW_BYTES,
            max_unpacked_bytes: 64 * 1024 * 1024,
        }
    }
}

/// Shared cancellation flag of one job. Equality is identity: two tokens are equal only when
/// they are the same flag.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl PartialEq for CancellationToken {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for CancellationToken {}

/// One conversion the adapter runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeConversionJob {
    pub window: WindowId,
    pub request: PreviewRequestId,
    pub format: OfficeFormat,
    /// Verified digest of the source; the converter renders exactly these bytes.
    pub source_digest: Sha256Digest,
    pub source_bytes: u64,
    pub limits: OfficeLimits,
    pub cancel: CancellationToken,
}

/// One converted page: a page of a document or PDF, a sheet of a workbook, a slide of a deck.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RenderedPage {
    pub index: u32,
    /// The name of the sheet or the title of the slide.
    pub title: Option<String>,
    /// What the page says, in reading order, laid out for a font of fixed width: a rule is under each
    /// heading, and the cells of a table stand under each other with `│` between them.
    pub text: String,
}

/// What a rendition does not show faithfully.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OfficeAdvisory {
    /// Only the first `shown` pages are shown.
    PagesTruncated {
        shown: u32,
    },
    FontsSubstituted,
    MacrosIgnored,
    /// Pictures, charts or embedded files.
    EmbeddedContentOmitted,
    /// The pages carry the text with its headings and tables, and not how it looks.
    TextOnly,
    /// They stand in for the layout, which the view could not draw.
    LayoutFailed,
    /// Some of the text is missing: it is beyond the bounds, or the document does not say what it is.
    TextOmitted,
}

/// The pages of one source digest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OfficeRendition {
    pub source_digest: Sha256Digest,
    pub format: OfficeFormat,
    pub pages: Vec<RenderedPage>,
    pub advisories: Vec<OfficeAdvisory>,
}

/// Number of renditions kept.
pub const OFFICE_CACHE_CAPACITY: usize = 16;

/// Least-recently-used cache of finished renditions, keyed by source digest and format.
#[derive(Clone, Debug, Default)]
pub struct OfficeRenditionCache {
    entries: VecDeque<OfficeRendition>,
}

impl OfficeRenditionCache {
    /// The rendition of `digest` as `format`, refreshed as most recently used.
    pub fn get(&mut self, digest: &Sha256Digest, format: OfficeFormat) -> Option<OfficeRendition> {
        let position =
            self.entries.iter().position(|entry| &entry.source_digest == digest && entry.format == format)?;
        let entry = self.entries.remove(position)?;
        self.entries.push_back(entry.clone());
        Some(entry)
    }

    pub fn insert(&mut self, rendition: OfficeRendition) {
        self.entries
            .retain(|entry| !(entry.source_digest == rendition.source_digest && entry.format == rendition.format));
        self.entries.push_back(rendition);
        while self.entries.len() > OFFICE_CACHE_CAPACITY {
            self.entries.pop_front();
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
