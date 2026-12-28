//! What an attached document or clip is to the engine: a record of where this computer has it, in place of its
//! bytes. The engine would load them whole, refuse a file above 20 MiB and hand the model a format few of them
//! read. The shipped extension knows a record by the name it goes under
//! (`packages/ext/src/staged-attachment-part.ts`) and tells the model which tool of this computer reads the
//! file. The one for documents reads below the folder of the chat only, so a document is copied there; a clip is
//! read where it is.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Error, ErrorKind, Result, Write};
use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::{CanonicalDirectory, MessageId};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::session::{PromptPartSnapshotV1, PromptSubmissionSnapshot};
use codepuppy_platform::crypto::encode_base64;
use codepuppy_platform::fs_identity::file_revision;
use codepuppy_platform::network::cloud::attachment::{attachment_bytes, attachment_path};
use codepuppy_session::timeline::{AttachmentPart, ReaderState};
use codepuppy_session::{FileVersion, MAX_ATTACHMENT_BYTES, MediaKind, classify_attachment};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::connection::{ConnectorState, EngineConnector};
use crate::sidecar_wire::DocumentReader as Reader;

/// The names records go under.
const DOCUMENT: &str = "codepuppy-attachment.json";
const CLIP: &str = "codepuppy-media.json";
/// The directory a folder keeps for the application. It keeps itself out of the version control of the folder.
const OWN_DIRECTORY: &str = ".codepuppy";
/// Longest file name of a copy, in characters.
const MAX_NAME_CHARS: usize = 128;
/// A record is some hundred bytes; what is larger is none.
const MAX_RECORD_BYTES: u64 = 64 * 1024;
/// As much of a file is read to see whether it is still the one that was sent; no larger clip gets a transcript either.
const MAX_COMPARED_BYTES: u64 = 100 * 1024 * 1024;

/// The connector of ours that reads clips, and its tool (`packages/ext/host/shared/media-attachment.ts`).
const CLIP_READER: (&str, &str) = ("codepuppy-video", "transcript");

impl Reader {
    const ALL: [Self; 4] = [Self::Word, Self::Excel, Self::Powerpoint, Self::Pdf];

    /// The one for a file called `name`: the tools go by the extension.
    fn of(name: &str) -> Option<Self> {
        let (_, extension) = name.rsplit_once('.')?;
        Self::ALL.into_iter().find(|reader| extension.eq_ignore_ascii_case(reader.extension()))
    }

    /// The connector of ours, and its tool (`packages/ext/host/shared/attachment-path.ts`).
    const fn tool(self) -> (&'static str, &'static str) {
        match self {
            Self::Word => ("codepuppy-word", "read_docx"),
            Self::Excel => ("codepuppy-excel", "read_xlsx"),
            Self::Powerpoint => ("codepuppy-powerpoint", "read_pptx"),
            Self::Pdf => ("codepuppy-pdf", "read_pdf"),
        }
    }

    const fn extension(self) -> &'static str {
        match self {
            Self::Word => "docx",
            Self::Excel => "xlsx",
            Self::Powerpoint => "pptx",
            Self::Pdf => "pdf",
        }
    }

    const fn mime(self) -> &'static str {
        match self {
            Self::Word => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            Self::Excel => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Self::Powerpoint => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            Self::Pdf => "application/pdf",
        }
    }
}

#[derive(Serialize, Deserialize)]
struct DocumentRecord {
    v: u32,
    name: String,
    mime: String,
    size: u64,
    /// Of the copy, seen from [`OWN_DIRECTORY`].
    path: String,
    reader: Reader,
}

impl DocumentRecord {
    fn is_of_a_copy(&self) -> bool {
        self.v == 1 && address_of(&self.path).is_some()
    }
}

/// The address that `copy`, seen from [`OWN_DIRECTORY`], has in its message; `None` for what is no copy.
pub(crate) fn address_of(copy: &str) -> Option<String> {
    let [own, id, file] = <[&str; 3]>::try_from(copy.split('/').collect::<Vec<_>>()).ok()?;
    let is_id = id.split('-').map(str::len).eq([8, 4, 4, 4, 12])
        && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f' | b'-'));
    let is_file = !matches!(file, "" | "." | "..") && !file.contains('\\');
    (own == "attachments" && is_id && is_file).then(|| format!("{OWN_DIRECTORY}/{copy}"))
}

/// The connector of this computer that reads a file called `name` when the model asks for it. `None` for a file that
/// goes along in its message: a picture, a text, a folder.
pub fn reader_of(name: &str) -> Option<&'static str> {
    let is_clip = classify_attachment(name, "").media().is_some();
    if is_clip { Some(CLIP_READER.0) } else { Reader::of(name).map(|reader| reader.tool().0) }
}

/// Where the connectors stand that read the files of messages, by what an engine lists for a folder. It lists none of
/// them while it opens that one, which says nothing yet.
pub fn reader_states(listed: &BTreeMap<String, EngineConnector>) -> BTreeMap<&'static str, ReaderState> {
    let state = |connector: &str| match listed.get(connector) {
        Some(found) if found.state == ConnectorState::Connected => ReaderState::Runs,
        Some(found) if found.state == ConnectorState::Pending && found.why().is_none() => ReaderState::Starts,
        _ => ReaderState::Gone,
    };
    let readers: Vec<_> = Reader::ALL.iter().map(|reader| reader.tool().0).chain([CLIP_READER.0]).collect();
    let is_known = readers.iter().any(|connector| listed.contains_key(*connector));
    readers.into_iter().filter(|_| is_known).map(|connector| (connector, state(connector))).collect()
}

/// The address in its message of the file that a call of `tool` of `connector` with `input` is to read. `None` for any
/// other tool, and for a document that is no copy.
pub(crate) fn read_by(connector: &str, tool: &str, input: &Value) -> Option<String> {
    let said = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    if (connector, tool) == CLIP_READER {
        let source = input.get("source")?;
        return said(source, "path").filter(|_| said(source, "kind").as_deref() == Some("path"));
    }
    let path = Reader::ALL.iter().any(|reader| reader.tool() == (connector, tool)).then(|| said(input, "path"))??;
    let parts: Vec<&str> = path.split('/').filter(|part| !matches!(*part, "" | ".")).collect();
    let [.., OWN_DIRECTORY, copies, id, file] = parts.as_slice() else { return None };
    address_of(&format!("{copies}/{id}/{file}"))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClipRecord {
    kind: String,
    path: String,
    name: String,
    bytes: u64,
    /// The reader finds it out itself.
    duration_ms: Option<u64>,
}

/// What the engine gets for the file at `path` that is attached to `message`, for a chat in `folder`. `None` for a file that goes along as it is: a picture, a text, a folder.
pub(crate) fn record_of(path: &Path, folder: &Path, message: &MessageId) -> Result<Option<Value>> {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    if let Some(kind) = classify_attachment(&name, "").media() {
        let kind = match kind {
            MediaKind::Audio => "audio",
            MediaKind::Video => "video",
        };
        let (path, bytes) = (path.to_string_lossy().into_owned(), fs::metadata(path)?.len());
        let record = ClipRecord { kind: String::from(kind), path, name, bytes, duration_ms: None };
        return Ok(Some(under(CLIP, &record)?));
    }
    let Some(reader) = Reader::of(&name).filter(|_| !path.is_dir()) else { return Ok(None) };
    let copy = copy_of(path, reader, message);
    let size = match size_of_copy(folder, &copy) {
        // The one that was made as the message went out first: that is what the user sent.
        Some(size) => size,
        None => put_copy(path, folder, &copy)?,
    };
    let record = DocumentRecord { v: 1, name, mime: reader.mime().to_owned(), size, path: copy, reader };
    Ok(Some(under(DOCUMENT, &record)?))
}

fn under(name: &str, record: &impl Serialize) -> Result<Value> {
    let bytes = serde_json::to_vec(record)?;
    Ok(json!({ "uri": format!("data:text/plain;base64,{}", encode_base64(&bytes)), "name": name }))
}

/// Where the copy of the document at `path` is that is attached to `message`, seen from [`OWN_DIRECTORY`].
fn copy_of(path: &Path, reader: Reader, message: &MessageId) -> String {
    let name = path.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
    format!("attachments/{}/{}", copy_id(message, path), copy_name(&name, reader))
}

/// How large `copy` is, when `folder` has it. A link in its place, or on the way there, is none.
fn size_of_copy(folder: &Path, copy: &str) -> Option<u64> {
    let there = folder.canonicalize().ok()?.join(OWN_DIRECTORY).join(copy);
    let is_there = there.canonicalize().is_ok_and(|real| real == there);
    fs::metadata(&there).ok().filter(|copy| is_there && copy.is_file()).map(|copy| copy.len())
}

/// Whether `part` of `submission` goes out as the copy that is there of it, whatever became of the file itself.
pub fn is_copied(submission: &PromptSubmissionSnapshot, part: &PromptPartSnapshotV1) -> bool {
    let copy = attached_at(part).and_then(|path| copy_in(submission, &path));
    copy.is_some_and(|copy| size_of_copy(Path::new(submission.directory.as_str()), &copy).is_some())
}

fn copy_in(submission: &PromptSubmissionSnapshot, path: &Path) -> Option<String> {
    let reader = Reader::of(&path.file_name()?.to_string_lossy())?;
    Some(copy_of(path, reader, &submission.message_id))
}

/// Makes the copies of `submission` that are not there yet, each of the file as `at_press` has it. Returns the name of
/// the one that is another by now, of which there is no copy then. One that cannot be made is told as it goes out.
pub fn copy_as_pressed(
    submission: &PromptSubmissionSnapshot,
    at_press: &BTreeMap<String, FileVersion>,
) -> Option<String> {
    let folder = Path::new(submission.directory.as_str());
    submission.parts.iter().find_map(|part| {
        let PromptPartSnapshotV1::File { url, filename, .. } = part else { return None };
        let (path, was) = attached_at(part).zip(at_press.get(url))?;
        if is_copied(submission, part) || record_of(&path, folder, &submission.message_id).is_err() {
            return None;
        }
        let copy = copy_in(submission, &path).map(|copy| folder.join(OWN_DIRECTORY).join(copy));
        let is_it = match (&copy, was.read) {
            // The file may have been another one while it was copied, whatever it is again by now.
            (Some(copy), Some(read)) => file_revision(copy, MAX_COMPARED_BYTES).is_ok_and(|copied| copied == read),
            _ => is_still_at(url, *was),
        };
        if is_it {
            return None;
        }
        copy.and_then(|copy| fs::remove_file(copy).ok());
        filename.clone().or_else(|| Some(path.file_name()?.to_string_lossy().into_owned()))
    })
}

/// What the file at `url` is now, where `was` is what is known of it, as the system says it without a look at what is in
/// it. A file nobody has any more is what it was: there is no newer one. `None` when nothing can be told, as of a folder,
/// or of a larger file than a message takes whole: what the system says of that changes by itself.
pub fn version_now(url: &str, was: Option<FileVersion>) -> Option<FileVersion> {
    let path = attachment_path(url)?;
    if path.exists() && !is_read_whole(&path) {
        return was.filter(|was| was.told.is_none());
    }
    let told = version_at(&path);
    if told.is_none() || was.is_some_and(|was| was.told == told) {
        return was;
    }
    Some(FileVersion { told, read: None, before: was.and_then(|was| was.read.or(was.before)) })
}

/// The files `at_press` has of which nobody read yet what is in them, each with what was in it then. One that changed
/// since is not among them.
pub fn read_as_pressed(at_press: &BTreeMap<String, FileVersion>) -> BTreeMap<String, FileVersion> {
    let read = |url: &str, was: &FileVersion| {
        let path = attachment_path(url)?;
        let read = Some(file_revision(&path, MAX_COMPARED_BYTES).ok()?);
        // It is what it was as this was read.
        (version_at(&path) == was.told).then_some(FileVersion { read, before: None, ..*was })
    };
    let unread = at_press.iter().filter(|(_, was)| was.read.is_none());
    unread.filter_map(|(url, was)| Some((url.clone(), read(url, was)?))).collect()
}

/// A file that went out with a message, as the history of the chat names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentFile {
    url: String,
    /// What it was as it was sent; `None` for one nobody knows to have been.
    was: Option<FileVersion>,
    /// Where the copy is that went out in place of the file, below the folder of the chat.
    copy: Option<(PathBuf, String)>,
}

impl SentFile {
    /// The one at `url` of `message`, which went out from the chat in `folder` with the files `sent`, each as it was then.
    pub fn of(
        url: &str,
        message: &MessageId,
        folder: &CanonicalDirectory,
        sent: Option<&BTreeMap<String, FileVersion>>,
    ) -> Self {
        let copy = url.strip_prefix(OWN_DIRECTORY).and_then(|copy| copy.strip_prefix('/'));
        let is_it = |original: &str| match copy {
            None => original == url,
            // The history names the copy alone.
            Some(copy) => attachment_path(original).is_some_and(|path| {
                let reader = path.file_name().and_then(|name| Reader::of(&name.to_string_lossy()));
                reader.is_some_and(|reader| copy_of(&path, reader, message) == copy)
            }),
        };
        let was = sent.into_iter().flatten().find(|(original, _)| is_it(original)).map(|(_, was)| *was);
        let copy = copy.map(|copy| (PathBuf::from(folder.as_str()), copy.to_owned()));
        Self { url: url.to_owned(), was, copy }
    }

    /// What is in it, when that is what was sent of it. `None` when it is another by now, or nobody can tell any more.
    pub fn bytes(&self, limit: u64) -> Option<Vec<u8>> {
        let Some((folder, copy)) = &self.copy else { return bytes_as_sent(&self.url, self.was, limit) };
        size_of_copy(folder, copy).filter(|size| (1..=limit).contains(size))?;
        let bytes = fs::read(folder.join(OWN_DIRECTORY).join(copy)).ok()?;
        // It is the copy that went out. Whether somebody wrote into it since shows where it is known what was in the file.
        is_read_as(self.was?, &bytes).unwrap_or(true).then_some(bytes)
    }
}

/// What is in the file at `url`, when that is what was sent of it, as which it `was` known then. `None` when it is another
/// by now, or nobody can tell any more. An address that has the content in it was sent with that.
fn bytes_as_sent(url: &str, was: Option<FileVersion>, limit: u64) -> Option<Vec<u8>> {
    let bytes = attachment_bytes(url, limit)?;
    let Some(path) = attachment_path(url) else { return Some(bytes) };
    let was = was?;
    // Else that nothing was written into it since the press, nor while it was read.
    let is_told = || was.told.is_some() && version_at(&path) == was.told;
    is_read_as(was, &bytes).unwrap_or_else(is_told).then_some(bytes)
}

/// Whether `bytes` are what was in the file that `was` sent; `None` while nobody read that.
fn is_read_as(was: FileVersion, bytes: &[u8]) -> Option<bool> {
    was.read.map(|read| read == Sha256Digest::hash_bytes(bytes))
}

/// Whether the file at `url` is the one it `was`, by what the system says or by what is in it.
pub fn is_still_at(url: &str, was: FileVersion) -> bool {
    let is_told = version_now(url, Some(was)).is_some_and(|now| was.is_still(now));
    let read = || attachment_path(url).filter(|path| is_read_whole(path));
    let is_in_it = |path: PathBuf| file_revision(&path, MAX_COMPARED_BYTES).is_ok_and(|now| was.read == Some(now));
    is_told || read().is_some_and(is_in_it)
}

fn is_read_whole(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|file| file.is_file() && file.len() <= MAX_COMPARED_BYTES)
}

fn version_at(path: &Path) -> Option<Sha256Digest> {
    file_revision(path, 0).ok()
}

/// Where the file is that the user attached as `part` by its path. One the message only mentions has a kind of its own.
pub(crate) fn attached_at(part: &PromptPartSnapshotV1) -> Option<PathBuf> {
    match part {
        PromptPartSnapshotV1::File { mime, url, .. } if mime.is_empty() => attachment_path(url),
        _ => None,
    }
}

/// Copies `file` to `copy` in the own directory of `folder`, and says how large it is. A repository that has a
/// link in its place gets no copy anywhere else, and one with a link in the place of what is written once has
/// nothing written behind it. It is there whole or not at all.
fn put_copy(file: &Path, folder: &Path, copy: &str) -> Result<u64> {
    if fs::metadata(file)?.len() > MAX_ATTACHMENT_BYTES {
        return Err(Error::from(ErrorKind::FileTooLarge));
    }
    let own = folder.canonicalize()?.join(OWN_DIRECTORY);
    let target = own.join(copy);
    let Some(parent) = target.parent() else { return Err(Error::from(ErrorKind::InvalidInput)) };
    fs::create_dir_all(&own)?;
    if own.canonicalize()? != own {
        return Err(Error::from(ErrorKind::NotADirectory));
    }
    match fs::File::create_new(own.join(".gitignore")) {
        Ok(mut ignored) => ignored.write_all(b"*\n")?,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    fs::create_dir_all(parent)?;
    if parent.canonicalize()? != parent {
        return Err(Error::from(ErrorKind::NotADirectory));
    }
    let beside = parent.join(".part");
    // What is left of one that was broken off. That of a file that cannot be written to could not be written over.
    fs::remove_file(&beside).ok();
    let size = fs::copy(file, &beside)?;
    fs::File::open(&beside)?.sync_all()?;
    fs::rename(&beside, &target).map(|()| size)
}

/// The name of the directory of the copy of `path`, in the form of a UUID: the same for a message that is sent again,
/// also when less of it is.
fn copy_id(message: &MessageId, path: &Path) -> String {
    let digest = Sha256Digest::hash_bytes(format!("{}/{}", message.as_str(), path.display()).as_bytes());
    let hex: String = digest.as_bytes().iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

/// The name of a copy of `name`: no control character, not hidden, not too long, and with the extension the tool
/// asks for.
fn copy_name(name: &str, reader: Reader) -> String {
    let extension = reader.extension();
    let plain: String = name.chars().filter(|c| !c.is_control()).collect();
    let stem = plain.trim().rsplit_once('.').map_or("", |(stem, _)| stem);
    let stem: String = stem.chars().take(MAX_NAME_CHARS - 1 - extension.len()).collect();
    let stem = if stem.is_empty() || stem.starts_with('.') { "attachment" } else { stem.as_str() };
    format!("{stem}.{extension}")
}

/// The file a message says it carries, when what it carries is the record of one: `data` is what the engine keeps
/// under `name`. Its address is its path, that of a copy seen from the folder of the chat, or empty when the record
/// names something that is no copy.
pub(crate) fn recorded(name: &str, data: &str) -> Option<AttachmentPart> {
    let bytes = || attachment_bytes(&format!("data:;base64,{data}"), MAX_RECORD_BYTES);
    match name {
        DOCUMENT => {
            let record: DocumentRecord = serde_json::from_slice(&bytes()?).ok()?;
            let copy = address_of(&record.path).filter(|_| record.is_of_a_copy());
            // What names no copy nobody can read.
            let reader = copy.is_some().then(|| record.reader.tool().0);
            let (mime, url, size) = (record.mime, copy.unwrap_or_default(), Some(record.size));
            Some(AttachmentPart { mime, url, filename: Some(record.name), size, reader })
        }
        CLIP => {
            let ClipRecord { name, path, bytes, .. } = serde_json::from_slice(&bytes()?).ok()?;
            let (filename, size, reader) = (Some(name), Some(bytes), Some(CLIP_READER.0));
            Some(AttachmentPart { mime: String::new(), url: path, filename, size, reader })
        }
        _ => None,
    }
}

/// The document a message carries, for a chat in `folder`: its copy there, how large it was, and what reads it.
/// `None` for anything else, and for a record that names something that is no copy (`stagedAttachmentOf`).
pub(crate) fn attached_document(name: &str, data: &str, folder: &Path) -> Option<(String, u64, Reader)> {
    let record: DocumentRecord = (name == DOCUMENT).then_some(data).and_then(|data| {
        serde_json::from_slice(&attachment_bytes(&format!("data:;base64,{data}"), MAX_RECORD_BYTES)?).ok()
    })?;
    let copy = folder.join(OWN_DIRECTORY).join(&record.path).into_os_string().into_string().ok()?;
    record.is_of_a_copy().then_some((copy, record.size, record.reader))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::session::PromptDelivery;

    use super::*;

    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().canonicalize().unwrap();
            let folder = root.join(format!("cp-attached-{name}-{}", std::process::id()));
            fs::remove_dir_all(&folder).ok();
            fs::create_dir_all(folder.join("work")).unwrap();
            Self(folder)
        }

        fn file(&self, name: &str) -> std::path::PathBuf {
            let path = self.0.join(name);
            fs::write(&path, name).unwrap();
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).ok();
        }
    }

    fn message() -> MessageId {
        MessageId::new("msg_1").unwrap()
    }

    fn read(record: &Value) -> Value {
        let data = record["uri"].as_str().unwrap().strip_prefix("data:text/plain;base64,").unwrap();
        serde_json::from_slice(&attachment_bytes(&format!("data:;base64,{data}"), MAX_RECORD_BYTES).unwrap()).unwrap()
    }

    /// The shapes are those `packages/ext/host/shared/{attachment-path,media-attachment}.ts` read.
    #[test]
    fn a_document_is_copied_below_the_folder_and_a_clip_stays_where_it_is() {
        let folder = Folder::new("record");
        let work = folder.0.join("work");
        let send = |name: &str| record_of(&folder.file(name), &work, &message()).unwrap();
        let record = send("季度 报告.DOCX").unwrap();
        assert_eq!(record["name"], DOCUMENT);
        let meta = read(&record);
        let path = meta["path"].as_str().unwrap().to_owned();
        let [_, id, copy] = path.split('/').collect::<Vec<_>>().try_into().unwrap();
        assert_eq!(id.split('-').map(str::len).collect::<Vec<_>>(), [8, 4, 4, 4, 12], "{path}");
        assert_eq!(copy, "季度 报告.docx");
        assert_eq!(meta["reader"], "word");
        assert_eq!((&meta["v"], &meta["name"], &meta["size"]), (&json!(1), &json!("季度 报告.DOCX"), &json!(18)));
        assert_eq!(fs::read_to_string(work.join(OWN_DIRECTORY).join(&path)).unwrap(), "季度 报告.DOCX");
        assert_eq!(fs::read_to_string(work.join(OWN_DIRECTORY).join(".gitignore")).unwrap(), "*\n");
        assert_eq!(send("季度 报告.DOCX").as_ref(), Some(&record), "sent again it is the same copy");
        let locked = folder.file("locked.pdf");
        let mut permissions = fs::metadata(&locked).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&locked, permissions).unwrap();
        for _ in 0..2 {
            assert!(record_of(&locked, &work, &message()).unwrap().is_some());
        }
        for (name, reader) in [("a.xlsx", "excel"), ("a.pptx", "powerpoint"), ("a.pdf", "pdf")] {
            assert_eq!(read(&send(name).unwrap())["reader"], reader, "{name}");
        }

        let record = send("会议.mp4").unwrap();
        assert_eq!(record["name"], CLIP);
        let path = folder.0.join("会议.mp4").to_string_lossy().into_owned();
        assert_eq!(
            read(&record),
            json!({ "kind": "video", "path": path, "name": "会议.mp4", "bytes": 10, "durationMs": null })
        );
        assert_eq!(read(&send("a.m4a").unwrap())["kind"], "audio");
        for name in ["a.png", "a.rs", "a.txt", "docx"] {
            assert_eq!(send(name), None, "{name} goes along as it is");
        }
        assert!(record_of(&folder.0.join("gone.pdf"), &work, &message()).is_err());
    }

    /// The copy is of the message: what becomes of the file after it was made, the message goes out with it again. One that
    /// was broken off as it was written is none.
    #[test]
    fn a_message_that_is_sent_again_takes_the_copy_it_has() {
        let folder = Folder::new("again");
        let work = folder.0.join("work");
        let report = folder.file("report.pdf");
        let send = |message: &str| {
            let record = record_of(&report, &work, &MessageId::new(message).unwrap());
            let meta = record.map_err(|error| error.kind()).map(|record| read(&record.unwrap()));
            meta.map(|meta| {
                let copy = work.join(OWN_DIRECTORY).join(meta["path"].as_str().unwrap());
                let beside = fs::read_dir(copy.parent().unwrap()).unwrap().count() - 1;
                (fs::read_to_string(&copy).unwrap(), meta["size"].as_u64().unwrap(), beside)
            })
        };
        let first = send("msg_1");
        fs::write(&report, "another report").unwrap();
        let after_a_change = (send("msg_1"), send("msg_2"));
        fs::remove_file(&report).unwrap();
        let after_it_is_gone = (send("msg_1"), send("msg_3"));
        let old = || Ok((String::from("report.pdf"), 10, 0));
        let new = Ok((String::from("another report"), 14, 0));
        assert_eq!((first, after_a_change, after_it_is_gone), (old(), (old(), new), (old(), Err(ErrorKind::NotFound))));

        // The copy of a second one was broken off half way.
        let (report, broken) = (folder.file("plan.pdf"), MessageId::new("msg_4").unwrap());
        let directory = work.join(OWN_DIRECTORY).join("attachments").join(copy_id(&broken, &report));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(".part"), "pl").unwrap();
        // As the file it is of, it cannot be written to.
        let mut permissions = fs::metadata(directory.join(".part")).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(directory.join(".part"), permissions).unwrap();
        let record = read(&record_of(&report, &work, &broken).unwrap().unwrap());
        assert_eq!((&record["size"], fs::read_dir(&directory).unwrap().count()), (&json!(8), 1));
    }

    /// The copy is of the file as it was at the press, however late that one changes, and it is found again when less of
    /// the message goes out.
    #[test]
    fn a_copy_is_of_the_file_the_message_was_sent_with() {
        let folder = Folder::new("version");
        let work = folder.0.join("work");
        let files = ["a.pdf", "b.pdf"].map(|name| folder.file(name));
        let part = |path: &PathBuf| PromptPartSnapshotV1::File {
            mime: String::new(),
            url: format!("file://{}", path.display()),
            filename: None,
        };
        let sent = |message: &str| PromptSubmissionSnapshot {
            message_id: MessageId::new(message).unwrap(),
            session_id: None,
            directory: CanonicalDirectory::new(work.to_str().unwrap()).unwrap(),
            delivery: PromptDelivery::Queue,
            text: String::new(),
            parts: files.iter().map(part).collect(),
            agent: None,
            tier: None,
            model: None,
            variant: None,
        };
        let told_of = |sent: &PromptSubmissionSnapshot| -> BTreeMap<String, FileVersion> {
            let files = sent.parts.iter().filter_map(|part| match part {
                PromptPartSnapshotV1::File { url, .. } => Some((url.clone(), version_now(url, None)?)),
                _ => None,
            });
            files.collect()
        };
        let copied =
            |sent: &PromptSubmissionSnapshot| sent.parts.iter().map(|part| is_copied(sent, part)).collect::<Vec<_>>();
        for is_read in [false, true] {
            let (message, was) = (sent(&format!("msg_{is_read}")), ["a.pdf", "b.pdf"]);
            files.iter().zip(was).for_each(|(file, was)| fs::write(file, was).unwrap());
            let mut at_press = told_of(&message);
            assert_eq!(at_press.len(), 2);
            if is_read {
                at_press = read_as_pressed(&at_press);
                assert_eq!(at_press.len(), 2);
                // Written again with the same in it, it is the same one.
                fs::write(&files[0], "a.pdf").unwrap();
            }
            fs::write(&files[1], "other").unwrap();
            assert_eq!(copy_as_pressed(&message, &at_press), Some(String::from("b.pdf")), "{is_read}");
            assert_eq!(copied(&message), [true, false], "{is_read}");

            fs::write(&files[1], "b.pdf").unwrap();
            assert_eq!(copy_as_pressed(&message, &told_of(&message)), None);
            files.iter().for_each(|file| fs::write(file, "changed since").unwrap());
            assert_eq!(copy_as_pressed(&message, &at_press), None, "{is_read}");
            let mut left = message.clone();
            left.parts.remove(0);
            assert_eq!(copied(&left), [true], "{is_read}");
            let record = read(&record_of(&files[1], &work, &left.message_id).unwrap().unwrap());
            let copy = work.join(OWN_DIRECTORY).join(record["path"].as_str().unwrap());
            assert_eq!(fs::read_to_string(copy).unwrap(), "b.pdf", "{is_read}");
        }
        // What is read once the file is another one says nothing of the one that was sent.
        let at_press = told_of(&sent("msg_late"));
        fs::write(&files[0], "another one").unwrap();
        let read = read_as_pressed(&at_press);
        let is_told = |file: &PathBuf| {
            let read = read.get(&format!("file://{}", file.display())).and_then(|file| file.read);
            read == Some(Sha256Digest::hash_bytes(&fs::read(file).unwrap()))
        };
        assert_eq!([is_told(&files[0]), is_told(&files[1])], [false, true]);
    }

    /// A document is another one while it is copied, and what it was before again right after. What was copied is not what was
    /// sent, whatever the file is by then: there is no copy of it, or the right one.
    #[test]
    fn a_copy_is_told_by_what_is_in_it_and_not_by_the_file() {
        let mut wrong = 0;
        for attempt in 0..10 {
            let folder = Folder::new(&format!("while-copied-{attempt}"));
            let (work, file) = (folder.0.join("work"), folder.file("a.docx"));
            let url = format!("file://{}", file.display());
            let sent = PromptSubmissionSnapshot {
                message_id: message(),
                session_id: None,
                directory: CanonicalDirectory::new(work.to_str().unwrap()).unwrap(),
                delivery: PromptDelivery::Queue,
                text: String::new(),
                parts: vec![PromptPartSnapshotV1::File { mime: String::new(), url: url.clone(), filename: None }],
                agent: None,
                tier: None,
                model: None,
                variant: None,
            };
            let at_press = read_as_pressed(&BTreeMap::from([(url.clone(), version_now(&url, None).unwrap())]));
            fs::write(&file, "never sent").unwrap();
            let copy = work.join(OWN_DIRECTORY).join(copy_in(&sent, &file).unwrap());
            let told = std::thread::scope(|scope| {
                scope.spawn(|| {
                    let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
                    let is_copied = || fs::read(copy.with_file_name(".part")).is_ok_and(|copied| !copied.is_empty());
                    while !is_copied() && std::time::Instant::now() < until {}
                    fs::write(&file, "a.docx").unwrap();
                });
                copy_as_pressed(&sent, &at_press)
            });
            let copied = fs::read_to_string(&copy).ok();
            let right = if told.is_some() { None } else { Some("a.docx") };
            wrong += usize::from(copied.as_deref() != right);
        }
        assert_eq!(wrong, 0);
    }

    /// What is known of a file is that as long as the system says the same of it. Of one it says something else of only what
    /// was in it before is known, however often that happens; of one that is something else by now nothing is; and one
    /// nobody has any more is what it was.
    #[test]
    fn a_file_is_what_it_was_until_the_system_says_something_else_of_it() {
        let folder = Folder::new("now");
        let file = folder.file("notes.txt");
        let url = format!("file://{}", file.display());
        let (now, told) = (|was| version_now(&url, was), version_now(&url, None).unwrap());
        assert_eq!((told.told.is_some(), told.read, told.before), (true, None, None));
        let of = |told: &FileVersion| BTreeMap::from([(url.clone(), *told)]);
        let read = read_as_pressed(&of(&told))[&url];
        assert_eq!(read, FileVersion { read: Some(Sha256Digest::hash_bytes(b"notes.txt")), ..told });
        assert_eq!((now(Some(read)), read_as_pressed(&of(&read)).len()), (Some(read), 0));

        let mut known = read;
        for (words, is_it) in [("other", false), ("notes.txt", true)] {
            fs::write(&file, words).unwrap();
            let next = now(Some(known)).unwrap();
            assert_ne!(next.told, known.told);
            assert_eq!((next.read, next.before), (None, read.read), "{words}");
            assert_eq!((read.is_still(next), is_still_at(&url, read), is_still_at(&url, next)), (false, is_it, true));
            assert_eq!(read.is_still(read_as_pressed(&of(&next))[&url]), is_it);
            known = next;
        }
        // Of a larger one nothing was ever told, and it is what it was.
        let large = FileVersion { told: None, ..read };
        fs::File::options().write(true).open(&file).unwrap().set_len(MAX_COMPARED_BYTES + 1).unwrap();
        assert_eq!((now(None), now(Some(read)), now(Some(large))), (None, None, Some(large)));
        assert!(!is_still_at(&url, read) && is_still_at(&url, large));
        fs::remove_file(&file).unwrap();
        assert_eq!((now(None), now(Some(read))), (None, Some(read)));
        fs::create_dir(&file).unwrap();
        assert_eq!((now(None), now(Some(read)), is_still_at(&url, read)), (None, None, false));
        assert_eq!(version_now("data:image/png;base64,AA==", None), None);
    }

    /// Two files can look the same to the system, as when a program puts the times of one on the other. Where it is known
    /// what was sent, that decides, and where it is not, what the system says.
    #[test]
    fn what_was_sent_is_told_by_what_was_in_it_where_that_is_known() {
        let folder = Folder::new("as-sent");
        let url = format!("file://{}", folder.file("b.png").display());
        let told = version_now(&url, None).unwrap();
        let of = |was: Option<&[u8]>| {
            let read = was.map(Sha256Digest::hash_bytes);
            bytes_as_sent(&url, Some(FileVersion { read, ..told }), 100).map(|bytes| String::from_utf8(bytes).unwrap())
        };
        let sent = Some(String::from("b.png"));
        assert_eq!([of(None), of(Some(b"b.png")), of(Some(b"a.png"))], [sent.clone(), sent, None]);
    }

    /// As much as the engine takes of any other file, and as the released client took.
    #[test]
    fn a_document_above_the_limit_is_not_copied() {
        let folder = Folder::new("large");
        let work = folder.0.join("work");
        let plan = folder.file("plan.pdf");
        let sized = |bytes: u64| fs::File::options().write(true).open(&plan).unwrap().set_len(bytes).unwrap();
        let copies = || fs::read_dir(work.join(OWN_DIRECTORY).join("attachments")).map_or(0, Iterator::count);
        sized(20 * 1024 * 1024 + 1);
        let sent = record_of(&plan, &work, &message());
        assert_eq!((sent.map_err(|error| error.kind()), copies()), (Err(ErrorKind::FileTooLarge), 0));
        sized(20 * 1024 * 1024);
        assert!(record_of(&plan, &work, &message()).unwrap().is_some());
        assert_eq!(copies(), 1);
    }

    #[test]
    fn the_name_of_a_copy_is_one_the_tool_takes() {
        let long = format!("{}.pdf", "长".repeat(300));
        for (name, copy) in [("a\u{7}b.PDF", "ab.pdf"), (".pdf", "attachment.pdf"), ("..x.pdf", "attachment.pdf")] {
            assert_eq!(copy_name(name, Reader::Pdf), copy, "{name:?}");
        }
        let copy = copy_name(&long, Reader::Pdf);
        assert!(copy.ends_with("长.pdf") && copy.chars().count() == MAX_NAME_CHARS, "{copy}");
    }

    #[test]
    fn a_message_shows_the_file_and_not_its_record() {
        let folder = Folder::new("shown");
        let work = folder.0.join("work");
        for name in ["说明.pdf", "会议.mov"] {
            let record = record_of(&folder.file(name), &work, &message()).unwrap().unwrap();
            let data = record["uri"].as_str().unwrap().split_once(',').unwrap().1;
            let shown = recorded(record["name"].as_str().unwrap(), data).unwrap();
            assert_eq!(shown.filename.as_deref(), Some(name));
            assert!(work.join(&shown.url).is_file(), "{} can be attached again", shown.url);
            assert_eq!((shown.size, shown.reader), (Some(name.len() as u64), reader_of(name)), "{name}");
            assert!(shown.reader.is_some(), "{name} is read here");
        }
        for name in ["图.png", "笔记.txt", "旧.doc", "数据.csv", "目录"] {
            assert_eq!(reader_of(name), None, "{name} goes along as it is");
            assert_eq!(record_of(&folder.file(name), &work, &message()).unwrap(), None, "{name}");
        }
        for path in ["../secret.docx", "attachments/../../secret.docx", "attachments/1/a.docx"] {
            let record = json!({ "v": 1, "name": "a.docx", "mime": "", "size": 1, "path": path, "reader": "word" });
            let shown = recorded(DOCUMENT, &encode_base64(record.to_string().as_bytes())).unwrap();
            assert_eq!((shown.url.as_str(), shown.filename.as_deref()), ("", Some("a.docx")), "{path} is no copy");
            assert_eq!(shown.reader, None, "nobody can read {path}");
        }
        assert_eq!(recorded("notes.txt", "aGk="), None, "any other file is what it is");
        assert_eq!(recorded(DOCUMENT, "aGk="), None);
    }
}
