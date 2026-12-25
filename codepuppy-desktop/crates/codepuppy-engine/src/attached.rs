//! What an attached document or clip is to the engine: a record of where this computer has it, in place of its
//! bytes. The engine would load them whole, refuse a file above 20 MiB and hand the model a format few of them
//! read. The shipped extension knows a record by the name it goes under
//! (`packages/ext/src/staged-attachment-part.ts`) and tells the model which tool of this computer reads the
//! file. The one for documents reads below the folder of the chat only, so a document is copied there; a clip is
//! read where it is.

use std::fs;
use std::io::{Error, ErrorKind, Result, Write};
use std::path::Path;

use codepuppy_contracts::entities::MessageId;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_platform::crypto::encode_base64;
use codepuppy_platform::network::cloud::attachment::attachment_bytes;
use codepuppy_session::timeline::AttachmentPart;
use codepuppy_session::{MAX_ATTACHMENT_BYTES, MediaKind, classify_attachment};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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

impl Reader {
    /// The one for a file called `name`: the tools go by the extension.
    fn of(name: &str) -> Option<Self> {
        let (_, extension) = name.rsplit_once('.')?;
        [Self::Word, Self::Excel, Self::Powerpoint, Self::Pdf]
            .into_iter()
            .find(|reader| extension.eq_ignore_ascii_case(reader.extension()))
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
        let Ok([own, id, file]) = <[&str; 3]>::try_from(self.path.split('/').collect::<Vec<_>>()) else { return false };
        let is_id = id.split('-').map(str::len).eq([8, 4, 4, 4, 12])
            && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f' | b'-'));
        let is_file = !matches!(file, "" | "." | "..") && !file.contains('\\');
        self.v == 1 && own == "attachments" && is_id && is_file
    }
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

/// What the engine gets for the file at `path` that is attached to `message` as its attachment number `index`,
/// for a chat in `folder`. `None` for a file that goes along as it is: a picture, a text, a folder.
pub(crate) fn record_of(path: &Path, folder: &Path, message: &MessageId, index: usize) -> Result<Option<Value>> {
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
    let copy = format!("attachments/{}/{}", copy_id(message, index), copy_name(&name, reader));
    let size = put_copy(path, folder, &copy)?;
    let record = DocumentRecord { v: 1, name, mime: reader.mime().to_owned(), size, path: copy, reader };
    Ok(Some(under(DOCUMENT, &record)?))
}

fn under(name: &str, record: &impl Serialize) -> Result<Value> {
    let bytes = serde_json::to_vec(record)?;
    Ok(json!({ "uri": format!("data:text/plain;base64,{}", encode_base64(&bytes)), "name": name }))
}

/// Copies `file` to `copy` in the own directory of `folder`, and says how large it is. A repository that has a
/// link in its place gets no copy anywhere else, and one with a link in the place of what is written once has
/// nothing written behind it.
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
    // Sent again, the copy is there already; one of a file that cannot be written to could not be written over.
    fs::remove_file(&target).ok();
    fs::copy(file, &target)
}

/// The name of the directory of a copy, in the form of a UUID: the same for a message that is sent again.
fn copy_id(message: &MessageId, index: usize) -> String {
    let digest = Sha256Digest::hash_bytes(format!("{}/{index}", message.as_str()).as_bytes());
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
            let url = if record.is_of_a_copy() { format!("{OWN_DIRECTORY}/{}", record.path) } else { String::new() };
            Some(AttachmentPart { mime: record.mime, url, filename: Some(record.name) })
        }
        CLIP => {
            let ClipRecord { name, path, .. } = serde_json::from_slice(&bytes()?).ok()?;
            Some(AttachmentPart { mime: String::new(), url: path, filename: Some(name) })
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
        let send = |name: &str| record_of(&folder.file(name), &work, &message(), 0).unwrap();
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
            assert!(record_of(&locked, &work, &message(), 1).unwrap().is_some());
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
        assert!(record_of(&folder.0.join("gone.pdf"), &work, &message(), 0).is_err());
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
        let sent = record_of(&plan, &work, &message(), 0);
        assert_eq!((sent.map_err(|error| error.kind()), copies()), (Err(ErrorKind::FileTooLarge), 0));
        sized(20 * 1024 * 1024);
        assert!(record_of(&plan, &work, &message(), 0).unwrap().is_some());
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
            let record = record_of(&folder.file(name), &work, &message(), 0).unwrap().unwrap();
            let data = record["uri"].as_str().unwrap().split_once(',').unwrap().1;
            let shown = recorded(record["name"].as_str().unwrap(), data).unwrap();
            assert_eq!(shown.filename.as_deref(), Some(name));
            assert!(work.join(&shown.url).is_file(), "{} can be attached again", shown.url);
        }
        for path in ["../secret.docx", "attachments/../../secret.docx", "attachments/1/a.docx"] {
            let record = json!({ "v": 1, "name": "a.docx", "mime": "", "size": 1, "path": path, "reader": "word" });
            let shown = recorded(DOCUMENT, &encode_base64(record.to_string().as_bytes())).unwrap();
            assert_eq!((shown.url.as_str(), shown.filename.as_deref()), ("", Some("a.docx")), "{path} is no copy");
        }
        assert_eq!(recorded("notes.txt", "aGk="), None, "any other file is what it is");
        assert_eq!(recorded(DOCUMENT, "aGk="), None);
    }
}
