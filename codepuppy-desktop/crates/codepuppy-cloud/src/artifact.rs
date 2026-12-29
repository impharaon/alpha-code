//! What a cloud tool produced, by reference. An answer names a file by its descriptor
//! (`ArtifactDescriptorV1`) and never carries its bytes; they are read once, from the path the
//! descriptor gives, and used only when they are the ones it describes.

use std::path::Path;

use codepuppy_contracts::entities::RequestId;
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::Value;

use crate::DomainError;
use crate::delivery::LocalIoFailure;

/// Largest file the cloud hands out (`ARTIFACT_MAX_BYTES` of
/// `packages/ui-mac/src/shared/cloud-artifact-descriptor.ts`).
pub const MAX_ARTIFACT_BYTES: u64 = 100 * 1024 * 1024;
/// Longest artifact id.
const MAX_ID_BYTES: usize = 128;

/// Why a file the cloud produced is not used.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum ArtifactRefusal {
    #[error("the file is larger than the cloud hands out")]
    OverLimit,
    #[error("the file does not have the size the cloud announced")]
    SizeMismatch,
    #[error("the file does not have the digest the cloud announced")]
    DigestMismatch,
}

impl ArtifactRefusal {
    pub const fn code(self) -> &'static str {
        match self {
            Self::OverLimit => "over-limit",
            Self::SizeMismatch => "size-mismatch",
            Self::DigestMismatch => "sha256-mismatch",
        }
    }
}

/// A file the cloud keeps, and what its bytes have to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactRef {
    id: String,
    size: Option<u64>,
    sha256: Option<Sha256Digest>,
}

impl ArtifactRef {
    /// Reads a descriptor. One that says neither the size nor the digest of its bytes cannot be
    /// checked and is refused, as is one whose bytes are anywhere but under its own id.
    pub(crate) fn decode(descriptor: &Value) -> Option<Self> {
        let text = |name: &str| descriptor.get(name).and_then(Value::as_str);
        let id = text("id").filter(|id| {
            id.starts_with("art_")
                && id.len() <= MAX_ID_BYTES
                && id.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        })?;
        let artifact = Self {
            id: id.to_owned(),
            size: match descriptor.get("size") {
                None => None,
                Some(size) => Some(size.as_u64()?),
            },
            sha256: match descriptor.get("sha256") {
                None => None,
                Some(digest) => Some(Sha256Digest::parse_hex(digest.as_str()?).ok()?),
            },
        };
        let content = descriptor.get("contentRef")?;
        let known = (artifact.size.is_some() || artifact.sha256.is_some())
            && descriptor.get("schemaVersion").and_then(Value::as_u64) == Some(1)
            && content.get("kind").and_then(Value::as_str) == Some("http-stream")
            && content.get("url").and_then(Value::as_str) == Some(artifact.content_path().as_str());
        known.then_some(artifact)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub const fn size(&self) -> Option<u64> {
        self.size
    }

    pub const fn sha256(&self) -> Option<Sha256Digest> {
        self.sha256
    }

    /// Where its bytes are read, below the cloud endpoint.
    pub fn content_path(&self) -> String {
        format!("/v1/cloud/artifacts/{}/content", self.id)
    }

    /// Whether it may be read at all.
    pub fn check_size(&self) -> Result<(), ArtifactRefusal> {
        if self.size.is_some_and(|size| size > MAX_ARTIFACT_BYTES) { Err(ArtifactRefusal::OverLimit) } else { Ok(()) }
    }

    /// Whether `bytes` are the ones the descriptor announced.
    pub fn verify(&self, bytes: &[u8]) -> Result<(), ArtifactRefusal> {
        let size = bytes.len() as u64;
        if size > MAX_ARTIFACT_BYTES {
            Err(ArtifactRefusal::OverLimit)
        } else if self.size.is_some_and(|announced| announced != size) {
            Err(ArtifactRefusal::SizeMismatch)
        } else if self.sha256.is_some_and(|announced| announced != Sha256Digest::hash_bytes(bytes)) {
            Err(ArtifactRefusal::DigestMismatch)
        } else {
            Ok(())
        }
    }
}

/// The answer of `cloud_image_generate` (`ImageGenerationResultV1`), as far as saving it goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedImage {
    pub width: u64,
    pub height: u64,
    pub artifact: ArtifactRef,
}

impl GeneratedImage {
    pub fn decode(body: &[u8]) -> Result<Self, DomainError> {
        let read = || {
            let answer: Value = serde_json::from_slice(body).ok()?;
            let [artifact] = answer.get("artifacts")?.as_array()?.as_slice() else { return None };
            Some(Self {
                width: answer.get("width")?.as_u64()?,
                height: answer.get("height")?.as_u64()?,
                artifact: ArtifactRef::decode(artifact)?,
            })
        };
        read().ok_or(DomainError::ContractIncompatible)
    }

    /// Default project-relative output path when the caller named no `save_to`.
    pub fn default_relative_path(artifact: &ArtifactRef) -> String {
        Self::path_of(artifact.id())
    }

    pub(crate) fn path_of(artifact: &str) -> String {
        format!(".codepuppy/runs/{artifact}/artifacts/image.png")
    }

    /// Canonical `ImageGenerationResult` reply JSON once `bytes` are saved at `saved_path`.
    pub fn saved_document(&self, saved_path: &Path, bytes: &[u8]) -> String {
        serde_json::json!({
            "saved_path": saved_path,
            "width": self.width,
            "height": self.height,
            "sha256": Sha256Digest::hash_bytes(bytes).to_hex(),
        })
        .to_string()
    }
}

/// A generated image that lies where it belongs now. Only the delivery that put it there gives one
/// ([`crate::CloudJobService::deliver_generated_image`]), so it is the proof for the answer that goes with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedImage {
    pub(crate) request_id: RequestId,
    /// `ImageGenerationResult`, which says where it is.
    pub(crate) document: String,
}

impl SavedImage {
    pub fn document(&self) -> &str {
        &self.document
    }
}

/// Platform fact reported when writing a verified generated image into a project fails.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageSaveFailure {
    pub code: &'static str,
    pub why: String,
    /// Present when the failure is a retryable local filesystem problem; `None` when the path
    /// itself is outside the project and cannot succeed without changing the request.
    pub local: Option<LocalIoFailure>,
}

impl ImageSaveFailure {
    pub fn outside(why: impl Into<String>) -> Self {
        Self { code: "output-path-outside-project", why: why.into(), local: None }
    }

    pub fn not_a_file(why: impl Into<String>) -> Self {
        use crate::delivery::DiskFailure;
        Self { code: "disk", why: why.into(), local: Some(LocalIoFailure::Write(DiskFailure::ParentBlocked)) }
    }

    pub fn io(kind: std::io::ErrorKind, why: impl Into<String>) -> Self {
        use crate::delivery::DiskFailure;
        let disk = match kind {
            std::io::ErrorKind::PermissionDenied => DiskFailure::PermissionDenied,
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => DiskFailure::NoSpace,
            _ => DiskFailure::Other,
        };
        Self { code: "disk", why: why.into(), local: Some(LocalIoFailure::Write(disk)) }
    }
}
