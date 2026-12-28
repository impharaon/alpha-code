//! The one look at a file a message carries or names: off the frame, as it is chosen and again as the message goes
//! out, because it may have changed since. A file that does not go along is told by its name, and nothing is sent.

use std::io::ErrorKind;

use codepuppy_contracts::session::PromptPartSnapshotV1;
use codepuppy_engine::{copy_as_pressed, is_copied, is_still_at, read_as_pressed};
use codepuppy_permissions::protected::ProtectedRoots;
use codepuppy_platform::network::cloud::attachment::attachment_path;
use codepuppy_session::outgoing::OutgoingRecord;
use codepuppy_session::{AttachmentRef, FileRefusal, HeldBack, MAX_ATTACHMENT_BYTES, RefusedFile};

use super::*;
use crate::composition::local::protected_for_user;

#[derive(Clone)]
pub(super) struct FileCheck(Arc<dyn Fn() -> ProtectedRoots + Send + Sync>);

impl HostCore {
    pub(super) fn file_check(&self) -> FileCheck {
        FileCheck(Arc::clone(self.approvals.protected()))
    }

    /// What is in the files of `id`, which was just sent, is read off the frame, as far as nobody knows it. One that
    /// changes before or since does not go along.
    pub(super) fn note_files(&mut self, id: &MessageId) {
        let sent = self.conversation.snapshot().outgoing.get(id);
        let (id, sent) = (id.clone(), sent.map(|sent| sent.confirmed.revisions.clone()));
        let Some(at_press) = sent.filter(|files| files.values().any(|file| file.read.is_none())) else { return };
        let read = Job::on(LaneName::Folder, move || -> Settle<ConversationScope> {
            let files = read_as_pressed(&at_press);
            Box::new(move |own, _, _| {
                own.session.note_files_read(&id, &files);
                None
            })
        });
        self.submit(read.within(&[Scope::Account])).ok();
    }
}

impl FileCheck {
    /// Whether what is at `path` goes along, a folder by the names in it. A link is what it leads to. One that is
    /// taken `whole` may not be larger than the engine takes.
    pub(super) fn look_at(&self, path: &Path, whole: bool) -> Result<(), FileRefusal> {
        let (real, file) = match directory_identity(path) {
            Ok(folder) => (folder.canonical, None),
            Err(_) => {
                let root = path.ancestors().last().unwrap_or(path);
                let below = path.strip_prefix(root).unwrap_or(path);
                let file = resolve_contained_file(root, below).map_err(refusal)?;
                (file.file.clone(), Some(file))
            }
        };
        let real = real.to_string_lossy();
        if protected_for_user((self.0)()).credentials().iter().any(|store| store.holds(&real)) {
            return Err(FileRefusal::Credentials);
        }
        match file {
            Some(file) if whole && file.bytes > MAX_ATTACHMENT_BYTES => Err(FileRefusal::TooLarge),
            Some(file) => file.check_readable().map_err(refusal),
            None => Ok(()),
        }
    }

    /// Why `rec` does not go out: the first of its files that does not go along, or is another one than at the press. The
    /// copy of one goes along whatever became of the file, and is made of the one that was sent.
    pub(super) fn holds_back(&self, rec: &OutgoingRecord) -> Option<HeldBack> {
        let refused = rec.submission.parts.iter().find_map(|part| {
            let PromptPartSnapshotV1::File { mime, url, filename } = part else { return None };
            // A picture that was pasted is in no file.
            let path = attachment_path(url).filter(|_| !is_copied(&rec.submission, part))?;
            let name = filename.clone().unwrap_or_else(|| name_of(&path));
            let is_another = || rec.confirmed.revisions.get(url).is_some_and(|was| !is_still_at(url, *was));
            let refused = self.look_at(&path, !is_clip(&name, mime)).err();
            let why = refused.or_else(|| is_another().then_some(FileRefusal::Unread))?;
            Some(RefusedFile { name, why })
        });
        let changed = |name| RefusedFile { name, why: FileRefusal::Unread };
        refused.or_else(|| copy_as_pressed(&rec.submission, &rec.confirmed.revisions).map(changed)).map(HeldBack::File)
    }
}

/// Whether the file `name` is an audio or video file the user attached: a tool reads it where it is. One the
/// message only names, with a kind of its own, is loaded by the engine.
pub(super) fn is_clip(name: &str, mime: &str) -> bool {
    mime.is_empty() && classify_attachment(name, mime).media().is_some()
}

/// Where the clip `file` is, when it is one and has an address files that are attached here have.
pub(super) fn clip_at(file: &AttachmentRef) -> Option<PathBuf> {
    let path = attachment_path(&file.url)?;
    let is_ours = conversation_binding::file_attachment(&path).url == file.url;
    (is_ours && is_clip(&name_of(&path), &file.mime)).then_some(path)
}

pub(super) fn name_of(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

const fn refusal(error: ContainmentError) -> FileRefusal {
    match error {
        ContainmentError::Missing | ContainmentError::Io(ErrorKind::NotADirectory) => FileRefusal::Gone,
        ContainmentError::Io(ErrorKind::PermissionDenied) => FileRefusal::NoPermission,
        ContainmentError::Outside | ContainmentError::NotAFile => FileRefusal::Unusable,
        ContainmentError::Io(_) => FileRefusal::Unread,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use codepuppy_contracts::entities::{EngineGeneration, WorkspaceId};
    use codepuppy_contracts::layout::{BuildChannel, DataRoot, DataRootLayout, EngineStorageRoots};
    use codepuppy_contracts::ports::SequentialIdMint;
    use codepuppy_contracts::session::PromptDelivery;
    use codepuppy_platform::own_files;
    use codepuppy_session::outgoing::OutgoingStep;
    use codepuppy_session::{Command, PrefetchKey, SessionService, TranscriptPrefetchState};

    use super::*;

    const SAID: &str = "what is said";

    /// A clip that was edited since its transcript was made is written once more while the files of its message are looked at
    /// the last time, as the document beside it is copied. The message comes back, or goes without the transcript.
    #[test]
    fn a_clip_that_is_written_during_the_last_look_takes_no_older_transcript_along() {
        let goes_with_it = |attempt: usize| {
            let root = std::env::temp_dir().join(format!("cp-last-look-{attempt}"));
            own_files::remove_folder(&root).ok();
            own_files::make_folder(&root).unwrap();
            let root = own_files::real(&root).unwrap();
            let writes = |name: &str, what: &[u8]| own_files::put(&root, name, what).unwrap();
            writes("talk.mp4", b"the first");
            writes("report.docx", b"PK report");
            let layout =
                DataRootLayout { channel: BuildChannel::Dev, root: DataRoot::new(root.join("data-root")).unwrap() };
            let composition = crate::compose(&layout, &EngineStorageRoots::IsolatedUnderDataRoot).unwrap();
            let host = crate::desktop_host(&composition, None).unwrap();
            let roots = host.core.borrow().file_check().0;
            let (looks, folder, writer) = (AtomicUsize::new(0), root.clone(), Arc::new(Mutex::new(None)));
            let started = Arc::clone(&writer);
            let check = FileCheck(Arc::new(move || {
                if looks.fetch_add(1, Ordering::SeqCst) == 1 {
                    let folder = folder.clone();
                    *started.lock().unwrap() = Some(std::thread::spawn(move || {
                        let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
                        let is_copied = || folder.join(".codepuppy/attachments").exists();
                        while !is_copied() && std::time::Instant::now() < until {}
                        own_files::put(&folder, "talk.mp4", b"the third one").unwrap();
                    }));
                }
                roots()
            }));

            let (mut sessions, ids) = (SessionService::new(), SequentialIdMint::default());
            let workspace = WorkspaceId::new("ws_1").unwrap();
            let session = Some(SessionId::new("ses_1").unwrap());
            let key = DraftKey { window: WindowId::new(1), workspace: workspace.clone(), session };
            sessions.apply(Command::EditDraft { key: key.clone(), text: String::from("listen") }).unwrap();
            let digest = Sha256Digest::hash_bytes(b"the first");
            for (name, content) in [("talk.mp4", Some(digest)), ("report.docx", None)] {
                let attachment = conversation_binding::file_attachment(&root.join(name));
                sessions.apply(Command::AttachToDraft { key: key.clone(), attachment, content }).unwrap();
            }
            let state = TranscriptPrefetchState::Ready { transcript_summary: SAID.to_owned(), segment_count: 1 };
            sessions.apply(Command::TranscriptProgress { prefetch: PrefetchKey { workspace, digest }, state }).unwrap();
            writes("talk.mp4", b"the second");
            sessions.look_at_files(&key, &codepuppy_engine::version_now);
            let (dir, model) = (CanonicalDirectory::new(root.to_str().unwrap()).unwrap(), (None, None, true));
            let id = sessions.prepare_outgoing_submission(&key, model, dir, PromptDelivery::Queue, &ids, &[]).unwrap();
            sessions.begin_outgoing_step(&OutgoingStep::Send { id: id.clone(), engine: EngineGeneration::new(1) });
            let rec = sessions.snapshot().outgoing[&id].clone();
            let mut sent = sessions.snapshot().prepared(&id).unwrap();
            let is_said = |part: &PromptPartSnapshotV1| matches!(part, PromptPartSnapshotV1::Text { text } if text.contains(SAID));
            assert!(sent.submission().parts.iter().any(is_said), "nobody read the clip yet");
            let (_, why) = sent.looks_last(read_as_pressed, || check.holds_back(&rec));
            writer.lock().unwrap().take().unwrap().join().unwrap();
            own_files::remove_folder(&root).ok();
            why.is_none() && sent.submission().parts.iter().any(is_said)
        };
        assert_eq!((0..10).filter(|attempt| goes_with_it(*attempt)).count(), 0);
    }
}
