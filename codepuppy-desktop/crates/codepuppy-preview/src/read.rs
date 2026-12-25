//! How the bytes of one read are checked and put together (AC-10). Whoever reads them does this as well, right
//! there: with a large document it takes longer than a window may go undrawn.

use std::sync::Arc;

use crate::DomainError;
use crate::content::{ContentKind, TextForm};
use crate::image::ImageSummary;
use crate::integrity::{ExpectedIntegrity, IntegrityVerifier, VerifiedContent};
use crate::sheet::{JsonTree, TextTable};

/// Most bytes of a text entry shown, as in the released client (`shared/file-viewer.ts`); the rest is still read
/// and verified.
pub const MAX_TEXT_PREVIEW_BYTES: usize = 4 * 1024 * 1024;

/// What the bytes of one read have to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadCheck {
    kind: ContentKind,
    form: TextForm,
    integrity: ExpectedIntegrity,
    ceiling: u64,
}

impl ReadCheck {
    /// What is recorded as larger than `ceiling` is not read at all.
    pub(crate) fn new(
        kind: ContentKind,
        form: TextForm,
        integrity: ExpectedIntegrity,
        ceiling: u64,
    ) -> Result<Self, DomainError> {
        IntegrityVerifier::new(integrity.clone(), ceiling)?;
        Ok(Self { kind, form, integrity, ceiling })
    }

    /// Whether it is a text in Markdown.
    pub fn is_markdown(&self) -> bool {
        self.kind == ContentKind::MarkdownDoc
    }

    /// Checks `chunks` against everything recorded of them. They are the whole content, in order.
    pub fn check(self, chunks: &[Vec<u8>]) -> Result<CheckedRead, DomainError> {
        let Self { kind, form, integrity, ceiling } = self;
        let mut verifier = IntegrityVerifier::new(integrity, ceiling)?;
        // The verifier takes no more than its ceiling, which bounds every other kind.
        let limit = if kind.is_text() { MAX_TEXT_PREVIEW_BYTES } else { usize::MAX };
        let (mut kept, mut truncated) = (Vec::new(), false);
        for (index, bytes) in (0..).zip(chunks) {
            verifier.accept(index, bytes)?;
            let (shown, rest) = bytes.split_at(bytes.len().min(limit.saturating_sub(kept.len())));
            kept.extend_from_slice(shown);
            truncated |= !rest.is_empty();
        }
        let content = verifier.finish()?;
        let kept = if kind.is_text() {
            let text = decode_text(kept, truncated);
            let laid = text.as_deref().map(|text| TextLayout::of(text, form)).unwrap_or_default();
            Kept::Text { text, truncated, laid }
        } else {
            let image = if kind == ContentKind::ImageMedia { ImageSummary::of(&kept) } else { ImageSummary::default() };
            Kept::Document { bytes: Arc::from(kept), image }
        };
        Ok(CheckedRead { content, kept })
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
    pub(crate) content: VerifiedContent,
    pub(crate) kept: Kept,
}

impl CheckedRead {
    /// The text that will be shown, if it is one.
    pub fn text(&self) -> Option<&Arc<str>> {
        if let Kept::Text { text, .. } = &self.kept { text.as_ref() } else { None }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    /// What is shown of a text; `None` when the bytes are none.
    Text { text: Option<Arc<str>>, truncated: bool, laid: TextLayout },
    /// Every byte of another kind, and what the bytes of an image say of it.
    Document { bytes: Arc<[u8]>, image: ImageSummary },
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
