//! The two cloud routes that upload files, as `multipart/form-data`.
//!
//! The domain names an uploaded file by its digest; the bytes stay with the composition root
//! ([`UploadSourcePort`]), which holds them only while the request is sent. A request whose bytes
//! are gone is not sent at all: the archive takes a refused turn as final and would lose it.
//!
//! - Video understanding is a cloud job (`readVideoMultipart` in the platform gateway): the parts
//!   `envelope`, `manifest` and `file`, in this order and with exactly these headers. The envelope
//!   carries the call's document as its input and the domain's idempotency key.
//! - A chat archive turn (`docs/contracts/chat-archive-upload.md` of alpha-web): the plain text
//!   field `turn`, then one `attachment_<index>` file per attachment the turn lists.

use std::ops::Range;
use std::sync::Arc;

use codepuppy_cloud::{CloudRoute, DirectCloudHttpRequest};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{Redacted, Sha256Digest};
use codepuppy_extensions::encoding::format_iso_utc;
use serde_json::{Value, json};

use crate::clock::SystemClock;
use crate::network::account::jwt_claims;
use crate::network::http::SentPort;

/// The files requests upload, by digest. `None` once a file is no longer being uploaded.
pub trait UploadSourcePort: Send + Sync {
    fn file(&self, digest: &Sha256Digest) -> Option<Arc<[u8]>>;

    /// That `bytes` of the file have left by now.
    fn left(&self, _digest: &Sha256Digest, _bytes: usize) {}
}

/// A body with its content type.
pub(super) struct UploadBody {
    pub(super) content_type: String,
    pub(super) bytes: Vec<u8>,
    /// The file whoever waits for this hears about, and where it lies in `bytes`.
    pub(super) watched: Option<(Sha256Digest, Range<usize>)>,
}

impl UploadBody {
    pub(super) const fn of(bytes: Vec<u8>, content_type: String) -> Self {
        Self { content_type, bytes, watched: None }
    }

    /// Tells `source` how much of the file has left once so much of the whole has.
    pub(super) fn progress(&self, source: Arc<dyn UploadSourcePort>) -> Option<SentPort> {
        let (digest, lies) = self.watched.clone()?;
        Some(Arc::new(move |sent| source.left(&digest, sent.clamp(lies.start, lies.end) - lies.start)))
    }
}

/// Whether `route` uploads files.
pub(super) const fn uploads(route: CloudRoute) -> bool {
    matches!(route, CloudRoute::VideoUnderstand | CloudRoute::ArchiveTurn)
}

/// The body of an upload route; `None` when a file is gone or the request does not fit the route.
/// `bearer` is the credential the request is sent with.
pub(super) fn body(
    request: &DirectCloudHttpRequest,
    bearer: &Redacted<String>,
    source: &dyn UploadSourcePort,
) -> Option<UploadBody> {
    match request.route() {
        CloudRoute::VideoUnderstand => video(request, bearer, source),
        CloudRoute::ArchiveTurn => archive_turn(request, source),
        _ => None,
    }
}

/// `multipart/form-data` as it is written, part by part.
struct Multipart {
    boundary: String,
    bytes: Vec<u8>,
}

impl Multipart {
    /// The boundary is `<prefix>-<uuid>`, taken from the request's own key: a request that is sent
    /// again is the same request.
    fn new(prefix: &str, seed: &str) -> Self {
        let hex = Sha256Digest::hash_bytes(seed.as_bytes()).to_hex();
        let part = |range: std::ops::Range<usize>| hex.get(range).unwrap_or_default().to_owned();
        let uuid = [part(0..8), part(8..12), part(12..16), part(16..20), part(20..32)].join("-");
        Self { boundary: format!("{prefix}-{uuid}"), bytes: Vec::new() }
    }

    fn part(&mut self, headers: &str, content: &[u8]) {
        let head = format!("--{}\r\nContent-Disposition: form-data; {headers}\r\n\r\n", self.boundary);
        self.bytes.reserve(head.len() + content.len() + self.boundary.len() + 8);
        self.bytes.extend_from_slice(head.as_bytes());
        self.bytes.extend_from_slice(content);
        self.bytes.extend_from_slice(b"\r\n");
    }

    fn json(&mut self, name: &str, content: &[u8]) {
        self.part(&format!("name=\"{name}\"\r\nContent-Type: application/json; charset=utf-8"), content);
    }

    fn file(&mut self, name: &str, filename: &str, mime: &str, content: &[u8]) {
        self.part(&format!("name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {mime}"), content);
    }

    fn finish(mut self) -> UploadBody {
        self.bytes.extend_from_slice(format!("--{}--\r\n", self.boundary).as_bytes());
        UploadBody::of(self.bytes, format!("multipart/form-data; boundary={}", self.boundary))
    }
}

fn video(
    request: &DirectCloudHttpRequest,
    bearer: &Redacted<String>,
    source: &dyn UploadSourcePort,
) -> Option<UploadBody> {
    let [upload] = request.uploads() else { return None };
    let clip = source.file(&upload.digest)?;
    let mime = video_mime(&clip)?;
    let key = request.idempotency_key()?.as_str();
    let input: Value = serde_json::from_slice(request.body()).ok().filter(Value::is_object)?;
    let envelope = json!({
        "schema_version": 1,
        "autonomy": "pipeline",
        "kind": "video-understanding",
        "input": input,
        "artifact_policy": { "delivery": "descriptor_only" },
        "idempotency_key": key,
    });
    // The gateway compares the manifest with the account the credential was issued to. The file goes
    // without its name; that the user agreed to upload it is the domain's check.
    let manifest = json!({
        "schema_version": 1,
        "manifest_id": key,
        "tenant_id": jwt_claims(bearer.expose_secret())?.sub.as_str(),
        "created_at": format_iso_utc(SystemClock::new().now_utc()),
        "retention_class": "standard",
        "consent_required": false,
        "egress": [{ "egress_class": "explicit.file-upload", "enforcement": "required" }],
        "file_count": 1,
        "total_bytes": upload.byte_size,
        "files": [{
            "path": "video", "size_bytes": upload.byte_size, "sha256": upload.digest.to_hex(), "media_type": mime,
        }],
    });
    let mut form = Multipart::new("codepuppy-video", key);
    form.json("envelope", envelope.to_string().as_bytes());
    form.json("manifest", manifest.to_string().as_bytes());
    form.file("file", "video", mime, &clip);
    // The line break stands behind it.
    let end = form.bytes.len() - 2;
    Some(UploadBody { watched: Some((upload.digest, end - clip.len()..end)), ..form.finish() })
}

/// The media type of a clip by its container, as the gateway names it (`VIDEO_MIMES`).
fn video_mime(clip: &[u8]) -> Option<&'static str> {
    match clip {
        [_, _, _, _, b'f', b't', b'y', b'p', b'q', b't', ..] => Some("video/mov"),
        [_, _, _, _, b'f', b't', b'y', b'p', b'3', b'g', ..] => Some("video/3gpp"),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => Some("video/mp4"),
        [_, _, _, _, b'm', b'o', b'o', b'v', ..] => Some("video/mov"),
        [0x1a, 0x45, 0xdf, 0xa3, ..] => Some("video/webm"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'A', b'V', b'I', b' ', ..] => Some("video/avi"),
        [b'F', b'L', b'V', ..] => Some("video/x-flv"),
        [0x30, 0x26, 0xb2, 0x75, ..] => Some("video/wmv"),
        [0, 0, 1, 0xba | 0xb3, ..] => Some("video/mpeg"),
        _ => None,
    }
}

fn archive_turn(request: &DirectCloudHttpRequest, source: &dyn UploadSourcePort) -> Option<UploadBody> {
    let turn: Value = serde_json::from_slice(request.body()).ok()?;
    let attachments = turn.get("attachments").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    let mut form = Multipart::new("codepuppy-archive", request.request_id().as_str());
    form.part("name=\"turn\"", request.body());
    for (index, attachment) in attachments.iter().enumerate() {
        let text = |name| attachment.get(name).and_then(Value::as_str);
        let bytes = source.file(&Sha256Digest::parse_hex(text("content_hash")?).ok()?)?;
        let name = format!("attachment_{index}");
        form.file(&name, &name, text("mime")?, &bytes);
    }
    Some(form.finish())
}
