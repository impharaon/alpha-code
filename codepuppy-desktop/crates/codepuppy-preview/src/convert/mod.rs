//! What a verified Office document or PDF says, page by page (AC-10).
//!
//! The converter is a pure function of the verified bytes and the bounds of its job, so an adapter
//! can run it on any thread. It reads and runs nothing else: no macro, link, embedded object or
//! external entity. It carries the text in reading order with its headings and tables set apart, and
//! neither how it looks nor the pictures, which every rendition says of itself
//! ([`OfficeAdvisory::TextOnly`]). Bytes that are not a document
//! of the job's format convert to nothing.

pub(crate) mod inflate;
mod layout;
mod ooxml;
mod pdf;
pub(crate) mod xml;
mod zip;

use crate::content::OfficeFormat;
use crate::office::{CancellationToken, OfficeAdvisory, OfficeConversionJob, RenderedPage};

/// The converted pages of a document, and what they do not show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConvertedDocument {
    pub pages: Vec<RenderedPage>,
    pub advisories: Vec<OfficeAdvisory>,
}

/// Why a document has no pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConversionError {
    #[error("the bytes are not a readable document of this format")]
    Unreadable,
    #[error("the conversion was cancelled")]
    Cancelled,
}

/// Converts `source`, the verified bytes `job` names, within the job's limits.
pub fn convert_office(job: &OfficeConversionJob, source: &[u8]) -> Result<ConvertedDocument, ConversionError> {
    let limits = job.limits;
    let mut output = Output {
        pages: Vec::new(),
        page_limit: usize::try_from(limits.max_pages).unwrap_or(usize::MAX),
        text_room: limits.max_text_bytes,
        unpack_room: limits.max_unpacked_bytes,
        advisories: vec![OfficeAdvisory::TextOnly],
        cancel: &job.cancel,
    };
    let read = match job.format {
        OfficeFormat::Docx => ooxml::docx(source, &mut output),
        OfficeFormat::Xlsx => ooxml::xlsx(source, &mut output),
        OfficeFormat::Pptx => ooxml::pptx(source, &mut output),
        OfficeFormat::Pdf => pdf::pdf(source, &mut output),
    };
    // A cancelled reader stops wherever it is, which says nothing about the bytes.
    if job.cancel.is_cancelled() {
        return Err(ConversionError::Cancelled);
    }
    read.ok_or(ConversionError::Unreadable)?;
    Ok(ConvertedDocument { pages: output.pages, advisories: output.advisories })
}

/// How many slides the presentation in `source` has. None for bytes that are no presentation.
pub(crate) fn count_slides(source: &[u8]) -> usize {
    zip::Archive::open(source).map_or(0, |archive| archive.slides())
}

/// The pages so far and the room that is left.
struct Output<'a> {
    pages: Vec<RenderedPage>,
    page_limit: usize,
    /// Bytes of text all further pages may hold.
    text_room: usize,
    /// Bytes all further parts may unpack to.
    unpack_room: usize,
    advisories: Vec<OfficeAdvisory>,
    cancel: &'a CancellationToken,
}

impl Output<'_> {
    fn advise(&mut self, advisory: OfficeAdvisory) {
        if !self.advisories.contains(&advisory) {
            self.advisories.push(advisory);
        }
    }

    /// Whether another page fits; a document that has one more than that says so.
    fn has_room_for_page(&mut self) -> bool {
        let fits = self.pages.len() < self.page_limit;
        if !fits {
            self.advise(OfficeAdvisory::PagesTruncated { shown: count(self.pages.len()) });
        }
        fits
    }

    /// Whether collecting text goes on: there is room for `text` and nobody cancelled.
    fn goes_on(&self, text: &str) -> bool {
        text.len() <= self.text_room && !self.cancel.is_cancelled()
    }

    fn push(&mut self, title: Option<String>, text: &str) {
        let mut text = tidy(text);
        let title = title.map(|title| title.split_whitespace().collect::<Vec<_>>().join(" "));
        if text.len() > self.text_room {
            text.truncate(text.floor_char_boundary(self.text_room));
            self.advise(OfficeAdvisory::TextOmitted);
        }
        self.text_room -= text.len();
        let title = title.filter(|title| !title.is_empty());
        self.pages.push(RenderedPage { index: count(self.pages.len()), title, text });
    }

    /// The bytes of `inflated`, taken from the room that is left.
    fn unpacked(&mut self, inflated: inflate::Inflated) -> Vec<u8> {
        self.unpack_room = self.unpack_room.saturating_sub(inflated.bytes.len());
        if !inflated.whole {
            self.advise(OfficeAdvisory::TextOmitted);
        }
        inflated.bytes
    }
}

fn count(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}

/// The lines of `text` without what trails them, at most one empty line in a row and none around.
fn tidy(text: &str) -> String {
    let mut tidied = String::with_capacity(text.len());
    let mut empty = 0;
    // Nothing of a control character but a tab or the end of a line can be shown.
    let text = text.replace(|letter: char| letter.is_control() && !matches!(letter, '\t' | '\n'), "");
    for line in text.lines().map(str::trim_end) {
        if line.is_empty() {
            empty += 1;
            continue;
        }
        if !tidied.is_empty() {
            tidied.push_str(if empty > 0 { "\n\n" } else { "\n" });
        }
        empty = 0;
        tidied.push_str(line);
    }
    tidied
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
