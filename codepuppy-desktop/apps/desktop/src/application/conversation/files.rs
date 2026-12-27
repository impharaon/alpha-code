//! The one look at a file a message carries or names: off the frame, as it is chosen and again as the message goes
//! out, because it may have changed since. A file that does not go along is told by its name, and nothing is sent.

use std::io::ErrorKind;

use codepuppy_contracts::session::PromptPartSnapshotV1;
use codepuppy_engine::{copy_as_pressed, is_at, is_copied, read_as_pressed, versions_of};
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

    /// The files of `id`, which was just sent, are what they are now: what is in them is read off the frame, and one that
    /// changes before or since does not go along.
    pub(super) fn note_files(&mut self, id: &MessageId) {
        let Some(sent) = self.conversation.snapshot().outgoing.get(id) else { return };
        let (id, at_press) = (id.clone(), versions_of(&sent.submission));
        if at_press.is_empty() {
            return;
        }
        self.conversation.session.note_files_at_press(&id, &BTreeMap::new(), at_press.clone());
        let read = Job::on(LaneName::Folder, move || -> Settle<ConversationScope> {
            let files = read_as_pressed(&at_press);
            Box::new(move |own, _, _| {
                own.session.note_files_at_press(&id, &at_press, files);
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
        let refused = self.refuses(rec);
        refused.or_else(|| {
            let changed = copy_as_pressed(&rec.submission, &rec.files_at_press)?;
            let PromptPartSnapshotV1::File { url, filename, .. } = changed else { return None };
            let name = filename.clone().or_else(|| Some(name_of(&attachment_path(url)?)))?;
            Some(HeldBack::File(RefusedFile { name, why: FileRefusal::Unread }))
        })
    }

    fn refuses(&self, rec: &OutgoingRecord) -> Option<HeldBack> {
        rec.submission.parts.iter().find_map(|part| {
            let PromptPartSnapshotV1::File { mime, url, filename } = part else { return None };
            // A picture that was pasted is in no file.
            let path = attachment_path(url).filter(|_| !is_copied(&rec.submission, part))?;
            let name = filename.clone().unwrap_or_else(|| name_of(&path));
            let is_another = || rec.files_at_press.get(url).is_some_and(|was| !is_at(&path, was));
            let refused = self.look_at(&path, !is_clip(&name, mime)).err();
            let why = refused.or_else(|| is_another().then_some(FileRefusal::Unread))?;
            Some(HeldBack::File(RefusedFile { name, why }))
        })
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
