//! What was typed in files and is not in them, as it outlives the application: it is kept while it is typed, and is
//! there again, still not saved, where a window shows its file next. Beside it is what the file held as it was
//! edited, so what somebody wrote there meanwhile is seen before anything is written over it.

use codepuppy_contracts::entities::CanonicalDirectory;
use serde::{Deserialize, Serialize};

use crate::commit::ObjectIdentity;
use crate::work::{DraftKey, FileDraft};

/// `v` of the document this build reads and writes.
const VERSION: u32 = 1;

/// A save whose outcome was not settled before the previous process ended: the next run looks it up
/// by this record and never writes blindly.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PendingSave {
    expected: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected_identity: Option<ObjectIdentity>,
    text: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct UnsavedFile {
    directory: CanonicalDirectory,
    path: String,
    /// What the file held as it was edited; `None` when it was gone by then or no text.
    base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_identity: Option<ObjectIdentity>,
    text: String,
    /// The line that was typed in, counted from 0.
    line: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unconfirmed: Option<PendingSave>,
}

/// What was typed in each file, that of earlier runs first. A file that was edited in two windows is there twice.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct UnsavedFiles(Vec<UnsavedFile>);

#[derive(Serialize, Deserialize)]
struct Document {
    v: u32,
    files: Vec<UnsavedFile>,
}

impl std::fmt::Debug for UnsavedFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // A file may hold secrets.
        f.debug_struct("UnsavedFiles").field("files", &self.0.len()).finish()
    }
}

impl UnsavedFiles {
    pub(crate) fn of<'a>(drafts: impl Iterator<Item = (&'a DraftKey, &'a FileDraft)>) -> Self {
        let kept = |(DraftKey { directory, path }, draft): (&DraftKey, &FileDraft)| {
            let unconfirmed = draft.pending_save_text().map(|(expected, expected_identity, text)| PendingSave {
                expected: expected.map(str::to_owned),
                expected_identity,
                text: text.to_owned(),
            });
            UnsavedFile {
                directory: directory.clone(),
                path: path.clone(),
                base: draft.base_text().map(str::to_owned),
                base_identity: draft.base_identity(),
                text: draft.text(),
                line: draft.selected(),
                unconfirmed,
            }
        };
        Self(drafts.map(kept).collect())
    }

    /// Whether this is what `drafts` say.
    pub(crate) fn are<'a>(&self, mut drafts: impl Iterator<Item = (&'a DraftKey, &'a FileDraft)>) -> bool {
        let is_said = |file: &UnsavedFile| {
            drafts.next().is_some_and(|(key, draft)| {
                let pending = draft.pending_save_text();
                let same_pending = match (&file.unconfirmed, pending) {
                    (None, None) => true,
                    (Some(stored), Some((exp, exp_id, text))) => {
                        stored.expected.as_deref() == exp && stored.expected_identity == exp_id && stored.text == text
                    }
                    _ => false,
                };
                (&file.directory, &file.path, file.line) == (&key.directory, &key.path, draft.selected())
                    && file.base.as_deref() == draft.base_text()
                    && file.base_identity == draft.base_identity()
                    && same_pending
                    && draft.says(file.text.as_bytes())
            })
        };
        self.0.iter().all(is_said) && drafts.next().is_none()
    }

    pub(crate) fn into_drafts(self) -> impl Iterator<Item = (DraftKey, FileDraft)> {
        self.0.into_iter().map(|UnsavedFile { directory, path, base, base_identity, text, line, unconfirmed }| {
            let key = DraftKey { directory, path };
            let mut draft = FileDraft::of_an_earlier_run(base.map(String::into_bytes), base_identity, &text, line);
            if let Some(PendingSave { expected, expected_identity, text: sent_text }) = unconfirmed {
                draft.mark_unconfirmed_from_earlier_run(
                    key.clone(),
                    expected.map(String::into_bytes),
                    expected_identity,
                    sent_text.into_bytes(),
                );
            }
            (key, draft)
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        // Strings and numbers always make a document.
        serde_json::to_vec(&Document { v: VERSION, files: self.0.clone() }).unwrap_or_default()
    }

    /// The files `bytes` keep; none when that is no document of this build.
    pub fn decode(bytes: &[u8]) -> Self {
        let document = serde_json::from_slice::<Document>(bytes).ok().filter(|document| document.v == VERSION);
        document.map(|document| Self(document.files)).unwrap_or_default()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn key(path: &str) -> DraftKey {
        DraftKey { directory: CanonicalDirectory::new("/repo").unwrap(), path: path.to_owned() }
    }

    fn opened(held: &str) -> FileDraft {
        FileDraft::open(held.as_bytes().to_vec()).unwrap()
    }

    /// What the next run has of `draft`.
    fn next_run(draft: &FileDraft) -> FileDraft {
        let key = key("a.txt");
        let files = UnsavedFiles::of(std::iter::once((&key, draft)));
        let read = UnsavedFiles::decode(&files.encode());
        assert!(read.are(std::iter::once((&key, draft))) && !read.are(std::iter::empty()));
        let (of, draft) = read.into_drafts().next().unwrap();
        assert_eq!(of, key);
        draft
    }

    #[test]
    fn a_draft_goes_on_in_the_next_run_where_it_was() {
        type Edit = fn(&mut FileDraft);
        let edits: [(&str, Edit); 5] = [
            ("one\r\ntwo\r\n", |draft| {
                draft.select(1);
                draft.type_line("2");
            }),
            ("one", |draft| draft.insert_below()),
            ("one\n", |draft| draft.insert_below()),
            ("one", |draft| draft.remove_line()),
            ("", |draft| draft.type_line("半句话 🚀")),
        ];
        for (held, edit) in edits {
            let mut draft = opened(held);
            edit(&mut draft);
            let next = next_run(&draft);
            assert_eq!((next.bytes(), next.selected()), (draft.bytes(), draft.selected()), "{held:?}");
            assert_eq!((next.line(), next.is_changed(), next.error()), (draft.line(), true, None), "{held:?}");
            assert_eq!(next.changed_parts(), draft.changed_parts(), "it is compared with the same version");
        }
        let long: String = (0..2_000).map(|line| format!("line {line}\n")).collect();
        let mut draft = opened(&long);
        draft.select(1_500);
        draft.type_line("mine");
        assert!(next_run(&draft).listed().any(|(index, text)| (index, text) == (1_500, "mine")), "it is in view");
    }

    #[test]
    fn what_is_no_document_of_this_build_keeps_nothing() {
        for bytes in ["", "{}", r#"{"v":2,"files":[]}"#, r#"{"v":1,"files":[{"path":"a"}]}"#] {
            assert_eq!(UnsavedFiles::decode(bytes.as_bytes()), UnsavedFiles::default(), "{bytes}");
        }
        assert_eq!(
            format!("{:?}", UnsavedFiles::of(std::iter::once((&key("a"), &opened("secret"))))),
            "UnsavedFiles { files: 1 }"
        );
    }
}
