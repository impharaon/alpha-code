//! How the bytes of one read are checked and put together (AC-10). Whoever reads them does this as well, right
//! there: with a large document it takes longer than a window may go undrawn.

use std::sync::Arc;

use codepuppy_contracts::primitives::Sha256Digest;

use crate::DomainError;
use crate::content::{ContentFacts, ContentKind, OfficeFormat, TextForm, classify, kind_of_extension};
use crate::convert::count_slides;
use crate::image::ImageSummary;
use crate::integrity::{ExpectedIntegrity, IntegrityStatus, IntegrityVerifier, VerifiedContent};
use crate::office::CancellationToken;
use crate::sheet::{JsonTree, TextTable};
use crate::slides::MANY_SLIDES;

/// Most bytes of a text entry shown, as in the released client (`shared/file-viewer.ts`); the rest is still read
/// and verified when a digest is recorded.
pub const MAX_TEXT_PREVIEW_BYTES: usize = 4 * 1024 * 1024;

/// How many bytes a preview reader should read from a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadLimit {
    /// Read the whole resource up to the reader's ceiling.
    Whole,
    /// Stop after at most `bytes` bytes, setting [`ReadPart::more`] when more bytes follow.
    AtMost(u64),
    /// Decide from the real target file name resolved on the background thread: unsupported kinds
    /// read nothing, text files stop at `text_excerpt` (when set), and other previewable kinds read whole.
    ByResolvedName { text_excerpt: Option<u64> },
}

impl ReadLimit {
    /// Byte limit for a resolved target file name. Returns `None` when the target kind is unsupported
    /// (nothing should be read), `Some(None)` to read the whole file, or `Some(Some(max))` to stop at `max`.
    pub fn for_name(self, name: &str) -> Option<Option<u64>> {
        match self {
            Self::Whole => Some(None),
            Self::AtMost(max) => Some(Some(max)),
            Self::ByResolvedName { text_excerpt } => match kind_of_extension(name) {
                None => None,
                Some(kind) if kind.is_text() => Some(text_excerpt),
                Some(_) => Some(None),
            },
        }
    }
}

/// Bytes delivered by a [`crate::PreviewReadPort::read_bounded`] call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadPart {
    pub chunks: Vec<Vec<u8>>,
    /// More bytes follow in the source past what was read.
    pub more: bool,
    /// Real target file name resolved on the background thread (e.g. after following symlinks).
    pub resolved_name: Option<String>,
    /// Whole-file filesystem revision stamp captured from the open handle without reading past `limit`.
    pub file_revision: Option<Sha256Digest>,
}

/// What the bytes of one read have to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadCheck {
    kind: Option<ContentKind>,
    form: TextForm,
    /// When `Some`, classification is finalized from `ReadPart::resolved_name` (falling back to `facts.name`).
    facts: Option<ContentFacts>,
    integrity: ExpectedIntegrity,
    ceiling: u64,
    office_ceiling: u64,
    cancel: CancellationToken,
}

impl ReadCheck {
    /// What is recorded as larger than `ceiling` is not read at all.
    pub(crate) fn new(
        kind: ContentKind,
        form: TextForm,
        integrity: ExpectedIntegrity,
        ceiling: u64,
        cancel: CancellationToken,
    ) -> Result<Self, DomainError> {
        IntegrityVerifier::new(integrity.clone(), ceiling)?;
        Ok(Self { kind: Some(kind), form, facts: None, integrity, ceiling, office_ceiling: ceiling, cancel })
    }

    /// A workspace file check whose kind is finalized from the resolved symlink target on the background thread.
    pub(crate) fn for_workspace_file(
        facts: ContentFacts,
        integrity: ExpectedIntegrity,
        default_ceiling: u64,
        office_ceiling: u64,
        cancel: CancellationToken,
    ) -> Result<Self, DomainError> {
        IntegrityVerifier::new(integrity.clone(), default_ceiling.max(office_ceiling))?;
        let provisional = classify(&facts);
        let form = TextForm::of(&facts);
        Ok(Self {
            kind: provisional,
            form,
            facts: Some(facts),
            integrity,
            ceiling: default_ceiling,
            office_ceiling,
            cancel,
        })
    }

    /// Whether it is a text in Markdown (when known up front).
    pub fn is_markdown(&self) -> bool {
        self.kind == Some(ContentKind::MarkdownDoc)
    }

    /// Cancellation flag flipped when the pane leaves or closes this load.
    pub fn cancel(&self) -> &CancellationToken {
        &self.cancel
    }

    /// Read policy telling the background reader how many bytes to read before stopping.
    pub fn read_limit(&self) -> ReadLimit {
        let unrecorded = !self.integrity.is_recorded() && self.integrity.total_bytes.is_none();
        if self.facts.is_some() {
            ReadLimit::ByResolvedName { text_excerpt: unrecorded.then_some(MAX_TEXT_PREVIEW_BYTES as u64) }
        } else if self.kind.is_some_and(ContentKind::is_text) && unrecorded {
            ReadLimit::AtMost(MAX_TEXT_PREVIEW_BYTES as u64)
        } else {
            ReadLimit::Whole
        }
    }

    /// Byte limit a reader should stop at when no recorded digest or size requires reading the whole source.
    pub fn excerpt_limit(&self) -> Option<u64> {
        (self.kind.is_some_and(ContentKind::is_text)
            && !self.integrity.is_recorded()
            && self.integrity.total_bytes.is_none())
        .then_some(MAX_TEXT_PREVIEW_BYTES as u64)
    }

    /// Checks `chunks` against everything recorded of them. They are the whole content, in order.
    pub fn check(self, chunks: &[Vec<u8>]) -> Result<CheckedRead, DomainError> {
        let Self { kind, form, facts, integrity, ceiling, office_ceiling, .. } = self;
        Self { kind, form, facts, integrity, ceiling, office_ceiling, cancel: CancellationToken::new() }
            .check_slices(chunks, false, None, None)?
            .ok_or(DomainError::Unread(crate::PreviewReadError::Io))
    }

    /// Checks a (possibly bounded) read against everything recorded of it. Returns `Ok(None)` when cancelled.
    pub fn check_part(self, part: ReadPart) -> Result<Option<CheckedRead>, DomainError> {
        self.check_slices(&part.chunks, part.more, part.resolved_name.as_deref(), part.file_revision)
    }

    fn check_slices(
        self,
        chunks: &[Vec<u8>],
        more: bool,
        resolved_name: Option<&str>,
        file_revision: Option<Sha256Digest>,
    ) -> Result<Option<CheckedRead>, DomainError> {
        let Self { kind, form, facts, integrity, ceiling, office_ceiling, cancel } = self;
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let (kind, form) = if let Some(mut facts) = facts {
            if let Some(real_name) = resolved_name {
                facts.name = real_name.to_owned();
            }
            let Some(kind) = classify(&facts) else {
                return Ok(Some(CheckedRead::unsupported()));
            };
            (kind, TextForm::of(&facts))
        } else {
            let Some(kind) = kind else {
                return Ok(Some(CheckedRead::unsupported()));
            };
            (kind, form)
        };
        let ceiling = match kind {
            ContentKind::OfficeDocument { .. } => office_ceiling,
            _ => ceiling,
        };
        let mut verifier = IntegrityVerifier::new(integrity, ceiling)?;
        // The verifier takes no more than its ceiling, which bounds every other kind.
        let limit = if kind.is_text() { MAX_TEXT_PREVIEW_BYTES } else { usize::MAX };
        let (mut kept, mut truncated) = (Vec::new(), more);
        for (index, bytes) in (0..).zip(chunks) {
            if cancel.is_cancelled() {
                return Ok(None);
            }
            verifier.accept(index, bytes)?;
            let (shown, rest) = bytes.split_at(bytes.len().min(limit.saturating_sub(kept.len())));
            kept.extend_from_slice(shown);
            truncated |= !rest.is_empty();
        }
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let mut content = verifier.finish()?;
        content.file_revision = file_revision;
        let kept = if kind.is_text() {
            let text = decode_text(kept, truncated);
            if cancel.is_cancelled() {
                return Ok(None);
            }
            let laid = text.as_deref().map(|text| TextLayout::of(text, form)).unwrap_or_default();
            Kept::Text { text, truncated, laid }
        } else {
            let image = if kind == ContentKind::ImageMedia { ImageSummary::of(&kept) } else { ImageSummary::default() };
            let is_deck = kind == ContentKind::OfficeDocument { format: OfficeFormat::Pptx };
            let has_few_slides = is_deck && (1..MANY_SLIDES).contains(&count_slides(&kept));
            Kept::Document { bytes: Arc::from(kept), image, has_few_slides }
        };
        Ok(Some(CheckedRead { kind: Some(kind), content, kept }))
    }
}

/// How the words of a text stand on the page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TextLayout {
    /// As the lines of the file.
    #[default]
    Lines,
    /// As the rows of a table.
    Table(TextTable),
    /// As the tree of a JSON document.
    Tree(JsonTree),
    /// As lines, for the file is no JSON although its name says so.
    NoJson,
}

impl TextLayout {
    fn of(text: &str, form: TextForm) -> Self {
        match form {
            TextForm::Lines => Self::Lines,
            TextForm::Table(by) => Self::Table(TextTable::of(text, by)),
            TextForm::Json => JsonTree::of(text).map_or(Self::NoJson, Self::Tree),
        }
    }
}

/// Bytes that passed their [`ReadCheck`], the only one that makes these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedRead {
    pub(crate) kind: Option<ContentKind>,
    pub(crate) content: VerifiedContent,
    pub(crate) kept: Kept,
}

impl CheckedRead {
    fn unsupported() -> Self {
        Self {
            kind: None,
            content: VerifiedContent {
                digest: Sha256Digest::hash_bytes(&[]),
                byte_len: 0,
                status: IntegrityStatus::Unverified,
                file_revision: None,
            },
            kept: Kept::Text { text: None, truncated: false, laid: TextLayout::Lines },
        }
    }

    /// The text that will be shown, if it is one.
    pub fn text(&self) -> Option<&Arc<str>> {
        if let Kept::Text { text, .. } = &self.kept { text.as_ref() } else { None }
    }

    /// Whether the resolved content is Markdown.
    pub fn is_markdown(&self) -> bool {
        self.kind == Some(ContentKind::MarkdownDoc)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    /// What is shown of a text; `None` when the bytes are none.
    Text { text: Option<Arc<str>>, truncated: bool, laid: TextLayout },
    /// Every byte of another kind, what the bytes of an image say of it, and whether it is a presentation an office
    /// program can be asked to draw.
    Document { bytes: Arc<[u8]>, image: ImageSummary, has_few_slides: bool },
}

/// Text of verified bytes. A text cut at the display limit may end inside a character, which is
/// dropped; any other invalid UTF-8 or a NUL byte means the content is not text.
fn decode_text(bytes: Vec<u8>, truncated: bool) -> Option<Arc<str>> {
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) if truncated && error.utf8_error().error_len().is_none() => {
            let valid = error.utf8_error().valid_up_to();
            let mut bytes = error.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).ok()?
        }
        Err(_) => return None,
    };
    (!text.contains('\0')).then(|| Arc::from(text))
}
