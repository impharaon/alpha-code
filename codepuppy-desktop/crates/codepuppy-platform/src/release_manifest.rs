//! Release distribution (`release-distribution` writer): the signed `ReleaseManifestV1`
//! (`codepuppy.release.manifest.v1`) and its trust root
//! (`docs/contracts/desktop-release-manifest.trust.json`), inherited unchanged from the
//! desktop release contract: an ed25519 signature over the exact manifest bytes, signing keys
//! named by the SHA-256 of their SPKI DER bytes, key rotation windows and manifest recall.
//!
//! Verification fails closed on an unknown schema, recalled manifest, unknown, revoked, not yet
//! valid or expired key, or a bad signature; only then is the manifest decoded (strictly:
//! unknown fields are refused). Update admission then refuses a cross-channel splice, a foreign
//! repository and any version that is not newer, and staging checks exact size and digest.
//! The ed25519 primitive itself is injected through [`ManifestSignatureVerifier`].

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::io::{self, Read};
use std::path::Path;

use codepuppy_contracts::entities::{ArtifactDigest, BuildChannel, ReleaseChannel, SigningKeyId};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};
use serde::Deserialize;

use crate::crypto::{Sha256, decode_base64, sha256};

pub const RELEASE_MANIFEST_SCHEMA: &str = "codepuppy.release.manifest.v1";
pub const RELEASE_TRUST_SCHEMA: &str = "codepuppy.release-manifest.trust.v1";
const ED25519_SIGNATURE_BYTES: usize = 64;

/// The release channel a build channel updates from.
pub const fn release_channel_of(channel: BuildChannel) -> ReleaseChannel {
    match channel {
        BuildChannel::Prod => ReleaseChannel::Stable,
        BuildChannel::Beta => ReleaseChannel::Preview,
        BuildChannel::Dev => ReleaseChannel::Dev,
    }
}

/// The manifest's wire spelling of a release channel.
pub const fn wire_channel(channel: ReleaseChannel) -> &'static str {
    match channel {
        ReleaseChannel::Stable => "prod",
        ReleaseChannel::Preview => "beta",
        ReleaseChannel::Dev => "dev",
    }
}

fn channel_of_wire(text: &str) -> Option<ReleaseChannel> {
    match text {
        "prod" => Some(ReleaseChannel::Stable),
        "beta" => Some(ReleaseChannel::Preview),
        "dev" => Some(ReleaseChannel::Dev),
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ReleaseVerifyError {
    #[error("trust root field {0} is invalid")]
    TrustSchema(&'static str),
    #[error("the manifest is not a JSON object")]
    ManifestNotJson,
    #[error("unknown manifest schema (fail closed)")]
    UnknownManifestSchema,
    #[error("the manifest key id is malformed")]
    MalformedKeyId,
    #[error("the manifest was recalled: {reason}")]
    ManifestRevoked { reason: String },
    #[error("unknown signing key (fail closed)")]
    UnknownSigningKey,
    #[error("the signing key is revoked")]
    SigningKeyRevoked,
    #[error("the signing key is not yet valid")]
    SigningKeyNotYetValid,
    #[error("the signing key expired")]
    SigningKeyExpired,
    #[error("the signature is not a base64 ed25519 signature")]
    MalformedSignature,
    #[error("signature verification failed")]
    SignatureInvalid,
    #[error("manifest field {0} is invalid")]
    ManifestShape(&'static str),
    #[error("the manifest is for channel {found:?}, expected {expected:?}")]
    ChannelMismatch { expected: ReleaseChannel, found: ReleaseChannel },
    #[error("the manifest names an untrusted repository")]
    RepositoryMismatch,
    #[error("the manifest version or tag differs from the offered update")]
    VersionMismatch,
    #[error("the manifest version is not newer than the installed version")]
    NotNewer,
    #[error("the manifest lists no artifact of that name")]
    ArtifactUnknown,
    #[error("the artifact is not an update payload")]
    ArtifactNotStageable,
    #[error("the artifact is for another platform")]
    ArtifactPlatformMismatch,
    #[error("the staged artifact has a different size")]
    ArtifactSizeMismatch,
    #[error("the staged artifact has a different digest")]
    ArtifactDigestMismatch,
}

/// The ed25519 primitive over exact bytes. `public_key_spki_der` is the trust root's key.
pub trait ManifestSignatureVerifier: Send + Sync {
    fn verify_ed25519(&self, public_key_spki_der: &[u8], message: &[u8], signature: &[u8]) -> bool;
}

/// Parses an RFC 3339 UTC or offset timestamp (`2026-08-19T05:08:13Z`, `….000Z`, `…+08:00`).
pub fn parse_rfc3339(text: &str) -> Option<UtcTimestamp> {
    let bytes = text.as_bytes();
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let slice = bytes.get(range)?;
        if slice.is_empty() || !slice.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(slice).ok()?.parse().ok()
    };
    let separators = [(4, b'-'), (7, b'-'), (13, b':'), (16, b':')];
    if separators.iter().any(|(at, byte)| bytes.get(*at) != Some(byte)) || !matches!(bytes.get(10), Some(b'T' | b't')) {
        return None;
    }
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    let mut cursor = 19;
    let mut millis = 0i64;
    if bytes.get(cursor) == Some(&b'.') {
        let start = cursor + 1;
        let digits = bytes.get(start..)?.iter().take_while(|byte| byte.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        for (index, digit) in bytes.get(start..start + digits.min(3))?.iter().enumerate() {
            millis += i64::from(digit - b'0') * [100, 10, 1][index];
        }
        cursor = start + digits;
    }
    let offset_minutes = match bytes.get(cursor..)? {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
            let hours = number(cursor + 1..cursor + 3)?;
            let minutes = number(cursor + 4..cursor + 6)?;
            if hours > 23 || minutes > 59 {
                return None;
            }
            let total = hours * 60 + minutes;
            if *sign == b'-' { -total } else { total }
        }
        _ => return None,
    };
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let month_days = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let days_in_month = *month_days.get(usize::try_from(month.checked_sub(1)?).ok()?)?;
    if !(1..=days_in_month).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let year_of_era = shifted - era * 400;
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    let seconds = days * 86_400 + hour * 3_600 + minute * 60 + second - offset_minutes * 60;
    Some(UtcTimestamp::from_epoch_millis(seconds * 1_000 + millis))
}

/// One pre-release identifier of a semantic version.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PreRelease {
    Numeric(u64),
    Text(String),
}

impl Ord for PreRelease {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreRelease {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A `major.minor.patch[-pre]` release version, ordered by SemVer 2.0 precedence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseVersion {
    core: [u64; 3],
    pre: Vec<PreRelease>,
    text: String,
}

fn numeric_identifier(text: &str) -> Option<u64> {
    let canonical =
        !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) && (text == "0" || !text.starts_with('0'));
    if canonical { text.parse().ok() } else { None }
}

impl ReleaseVersion {
    pub fn parse(text: &str) -> Option<Self> {
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let parts: Vec<u64> = core.split('.').map(numeric_identifier).collect::<Option<_>>()?;
        let [major, minor, patch] = parts.as_slice() else {
            return None;
        };
        let pre = match pre {
            None => Vec::new(),
            Some(pre) => pre
                .split('.')
                .map(|identifier| {
                    let valid = !identifier.is_empty()
                        && identifier.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
                    if !valid {
                        return None;
                    }
                    if identifier.bytes().all(|byte| byte.is_ascii_digit()) {
                        numeric_identifier(identifier).map(PreRelease::Numeric)
                    } else {
                        Some(PreRelease::Text(identifier.to_owned()))
                    }
                })
                .collect::<Option<_>>()?,
        };
        Some(Self { core: [*major, *minor, *patch], pre, text: text.to_owned() })
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }
}

impl Ord for ReleaseVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core.cmp(&other.core).then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => self.pre.cmp(&other.pre),
        })
    }
}

impl PartialOrd for ReleaseVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Lifecycle state of a trust key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrustKeyStatus {
    Active,
    Retiring,
    Revoked,
}

/// A signing key of the trust root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustKey {
    pub key_id: SigningKeyId,
    pub public_key_spki_der: Vec<u8>,
    pub status: TrustKeyStatus,
    pub not_before: UtcTimestamp,
    pub expires_at: Option<UtcTimestamp>,
}

/// A recalled manifest, by the SHA-256 of its exact bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevokedManifest {
    pub digest: Sha256Digest,
    pub reason: String,
    pub revoked_at: UtcTimestamp,
}

/// The vendored release trust root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseTrustRootV1 {
    pub sequence: u64,
    pub published_at: UtcTimestamp,
    pub keys: Vec<TrustKey>,
    pub revoked_manifests: Vec<RevokedManifest>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TrustWire {
    schema: String,
    sequence: u64,
    published_at: String,
    keys: Vec<TrustKeyWire>,
    revoked_manifests: Vec<RevokedWire>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct TrustKeyWire {
    key_id: String,
    public_key: String,
    status: TrustKeyStatus,
    not_before: String,
    #[serde(default)]
    not_after: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct RevokedWire {
    sha256: String,
    reason: String,
    revoked_at: String,
}

impl ReleaseTrustRootV1 {
    /// Parses and validates the trust document strictly: every key id must equal the SHA-256
    /// of its public key bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self, ReleaseVerifyError> {
        let wire: TrustWire = serde_json::from_slice(bytes).map_err(|_| ReleaseVerifyError::TrustSchema("document"))?;
        let bad = ReleaseVerifyError::TrustSchema;
        if wire.schema != RELEASE_TRUST_SCHEMA {
            return Err(bad("schema"));
        }
        if wire.sequence == 0 {
            return Err(bad("sequence"));
        }
        let published_at = parse_rfc3339(&wire.published_at).ok_or(bad("publishedAt"))?;
        if wire.keys.is_empty() {
            return Err(bad("keys"));
        }
        let mut seen = BTreeSet::new();
        let mut keys = Vec::with_capacity(wire.keys.len());
        for key in wire.keys {
            let digest = Sha256Digest::parse_hex(&key.key_id).map_err(|_| bad("keys[].keyId"))?;
            if !(40..=120).contains(&key.public_key.len()) {
                return Err(bad("keys[].publicKey"));
            }
            let public_key_spki_der = decode_base64(&key.public_key).ok_or(bad("keys[].publicKey"))?;
            if sha256(&public_key_spki_der) != digest {
                return Err(bad("keys[].keyId does not match publicKey"));
            }
            if !seen.insert(key.key_id.clone()) {
                return Err(bad("keys[].keyId is duplicated"));
            }
            keys.push(TrustKey {
                key_id: SigningKeyId::new(key.key_id).map_err(|_| bad("keys[].keyId"))?,
                public_key_spki_der,
                status: key.status,
                not_before: parse_rfc3339(&key.not_before).ok_or(bad("keys[].notBefore"))?,
                expires_at: key.not_after.map(|text| parse_rfc3339(&text).ok_or(bad("keys[].notAfter"))).transpose()?,
            });
        }
        let revoked_manifests = wire
            .revoked_manifests
            .into_iter()
            .map(|revoked| {
                Ok(RevokedManifest {
                    digest: Sha256Digest::parse_hex(&revoked.sha256).map_err(|_| bad("revokedManifests[].sha256"))?,
                    reason: if revoked.reason.is_empty() {
                        return Err(bad("revokedManifests[].reason"));
                    } else {
                        revoked.reason
                    },
                    revoked_at: parse_rfc3339(&revoked.revoked_at).ok_or(bad("revokedManifests[].revokedAt"))?,
                })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { sequence: wire.sequence, published_at, keys, revoked_manifests })
    }
}

/// Operating system an artifact installs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArtifactPlatform {
    Darwin,
    Win32,
}

/// The artifact platform of this build, if it is a release platform.
pub const fn host_artifact_platform() -> Option<ArtifactPlatform> {
    if cfg!(target_os = "macos") {
        Some(ArtifactPlatform::Darwin)
    } else if cfg!(target_os = "windows") {
        Some(ArtifactPlatform::Win32)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArtifactArch {
    Arm64,
    X64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArtifactKind {
    Installer,
    UpdaterArchive,
    Blockmap,
}

/// Signing facts the producer recorded for an artifact.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum ArtifactSigning {
    Apple {
        signed: bool,
        identity: Option<String>,
        #[serde(rename = "teamId")]
        team_id: Option<String>,
        notarized: bool,
        stapled: bool,
    },
    Authenticode {
        signed: bool,
        status: String,
        publisher: Option<String>,
        thumbprint: Option<String>,
    },
}

/// One final release file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseArtifact {
    pub filename: String,
    pub platform: ArtifactPlatform,
    pub arch: ArtifactArch,
    pub kind: ArtifactKind,
    pub manual_download_only: bool,
    pub size_bytes: u64,
    /// electron-updater's base64 SHA-512, compared against the feed as is.
    pub sha512_base64: String,
    pub digest: ArtifactDigest,
    pub signing: Option<ArtifactSigning>,
}

/// One updater feed file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdaterFeed {
    pub filename: String,
    pub size_bytes: u64,
    pub digest: Sha256Digest,
    pub version: ReleaseVersion,
}

/// The release's software bill of materials.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SbomEntry {
    pub filename: String,
    pub size_bytes: u64,
    pub digest: Sha256Digest,
    pub format: String,
    pub component_count: u64,
}

/// A verified release manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseManifestV1 {
    pub channel: ReleaseChannel,
    pub version: ReleaseVersion,
    pub release_tag: String,
    pub repo: String,
    pub published_at: UtcTimestamp,
    pub signing_key_id: SigningKeyId,
    pub artifacts: Vec<ReleaseArtifact>,
    pub feeds: Vec<UpdaterFeed>,
    pub sbom: SbomEntry,
    /// SHA-256 of the exact signed bytes (the recall key).
    pub manifest_digest: Sha256Digest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ManifestWire {
    schema: String,
    channel: String,
    version: String,
    release_tag: String,
    repo: String,
    published_at: String,
    key_id: String,
    artifacts: Vec<ArtifactWire>,
    updater: UpdaterWire,
    sbom: SbomWire,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ArtifactWire {
    filename: String,
    platform: String,
    arch: String,
    kind: String,
    #[serde(default)]
    manual_download_only: Option<bool>,
    size: u64,
    sha512: String,
    sha256: String,
    #[serde(default)]
    signing: Option<ArtifactSigning>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdaterWire {
    feeds: Vec<FeedWire>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FeedWire {
    filename: String,
    size: u64,
    sha256: String,
    version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct SbomWire {
    filename: String,
    size: u64,
    sha256: String,
    format: String,
    component_count: u64,
}

fn valid_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.chars().any(|character| character == '/' || character == '\\' || character.is_control())
}

fn valid_sha512_base64(text: &str) -> bool {
    text.len() == 88 && text.ends_with("==") && decode_base64(text).is_some_and(|bytes| bytes.len() == 64)
}

impl ManifestWire {
    fn into_manifest(self, manifest_digest: Sha256Digest) -> Result<ReleaseManifestV1, ReleaseVerifyError> {
        let shape = ReleaseVerifyError::ManifestShape;
        let channel = channel_of_wire(&self.channel).ok_or(shape("channel"))?;
        let version = ReleaseVersion::parse(&self.version).ok_or(shape("version"))?;
        if self.release_tag.is_empty() || self.repo.is_empty() {
            return Err(shape("releaseTag"));
        }
        let mut names = BTreeSet::new();
        let mut artifacts = Vec::with_capacity(self.artifacts.len());
        for artifact in self.artifacts {
            if !valid_filename(&artifact.filename) || !names.insert(artifact.filename.clone()) {
                return Err(shape("artifacts[].filename"));
            }
            let platform = match artifact.platform.as_str() {
                "darwin" => ArtifactPlatform::Darwin,
                "win32" => ArtifactPlatform::Win32,
                _ => return Err(shape("artifacts[].platform")),
            };
            let arch = match artifact.arch.as_str() {
                "arm64" => ArtifactArch::Arm64,
                "x64" => ArtifactArch::X64,
                _ => return Err(shape("artifacts[].arch")),
            };
            let kind = match artifact.kind.as_str() {
                "installer" => ArtifactKind::Installer,
                "updater-archive" => ArtifactKind::UpdaterArchive,
                "blockmap" => ArtifactKind::Blockmap,
                _ => return Err(shape("artifacts[].kind")),
            };
            let manual_download_only = match artifact.manual_download_only {
                None => false,
                Some(true) => true,
                Some(false) => return Err(shape("artifacts[].manualDownloadOnly")),
            };
            if artifact.size == 0 {
                return Err(shape("artifacts[].size"));
            }
            if !valid_sha512_base64(&artifact.sha512) {
                return Err(shape("artifacts[].sha512"));
            }
            let digest = Sha256Digest::parse_hex(&artifact.sha256).map_err(|_| shape("artifacts[].sha256"))?;
            artifacts.push(ReleaseArtifact {
                filename: artifact.filename,
                platform,
                arch,
                kind,
                manual_download_only,
                size_bytes: artifact.size,
                sha512_base64: artifact.sha512,
                digest: ArtifactDigest::new(digest),
                signing: artifact.signing,
            });
        }
        if artifacts.is_empty() {
            return Err(shape("artifacts"));
        }
        let feeds = self
            .updater
            .feeds
            .into_iter()
            .map(|feed| {
                if !valid_filename(&feed.filename) || feed.size == 0 {
                    return Err(shape("updater.feeds[].filename"));
                }
                Ok(UpdaterFeed {
                    filename: feed.filename,
                    size_bytes: feed.size,
                    digest: Sha256Digest::parse_hex(&feed.sha256).map_err(|_| shape("updater.feeds[].sha256"))?,
                    version: ReleaseVersion::parse(&feed.version).ok_or(shape("updater.feeds[].version"))?,
                })
            })
            .collect::<Result<_, _>>()?;
        if !valid_filename(&self.sbom.filename) || self.sbom.size == 0 || self.sbom.format.is_empty() {
            return Err(shape("sbom"));
        }
        let sbom = SbomEntry {
            filename: self.sbom.filename,
            size_bytes: self.sbom.size,
            digest: Sha256Digest::parse_hex(&self.sbom.sha256).map_err(|_| shape("sbom.sha256"))?,
            format: self.sbom.format,
            component_count: self.sbom.component_count,
        };
        Ok(ReleaseManifestV1 {
            channel,
            version,
            release_tag: self.release_tag,
            repo: self.repo,
            published_at: parse_rfc3339(&self.published_at).ok_or(shape("publishedAt"))?,
            signing_key_id: SigningKeyId::new(self.key_id).map_err(|_| shape("keyId"))?,
            artifacts,
            feeds,
            sbom,
            manifest_digest,
        })
    }
}

/// Verifies the exact published manifest bytes and their detached base64 signature against the
/// trust root at the clock's current time, then decodes the manifest strictly.
pub fn verify_release_manifest(
    bytes: &[u8],
    signature: &str,
    trust: &ReleaseTrustRootV1,
    verifier: &dyn ManifestSignatureVerifier,
    clock: &dyn ClockPort,
) -> Result<ReleaseManifestV1, ReleaseVerifyError> {
    let document: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| ReleaseVerifyError::ManifestNotJson)?;
    let object = document.as_object().ok_or(ReleaseVerifyError::ManifestNotJson)?;
    if object.get("schema").and_then(serde_json::Value::as_str) != Some(RELEASE_MANIFEST_SCHEMA) {
        return Err(ReleaseVerifyError::UnknownManifestSchema);
    }
    let key_id = object
        .get("keyId")
        .and_then(serde_json::Value::as_str)
        .filter(|key_id| Sha256Digest::parse_hex(key_id).is_ok())
        .ok_or(ReleaseVerifyError::MalformedKeyId)?;

    let manifest_digest = sha256(bytes);
    if let Some(revoked) = trust.revoked_manifests.iter().find(|revoked| revoked.digest == manifest_digest) {
        return Err(ReleaseVerifyError::ManifestRevoked { reason: revoked.reason.clone() });
    }
    let key =
        trust.keys.iter().find(|key| key.key_id.as_str() == key_id).ok_or(ReleaseVerifyError::UnknownSigningKey)?;
    if key.status == TrustKeyStatus::Revoked {
        return Err(ReleaseVerifyError::SigningKeyRevoked);
    }
    let now = clock.now_utc();
    if now < key.not_before {
        return Err(ReleaseVerifyError::SigningKeyNotYetValid);
    }
    if key.expires_at.is_some_and(|expires_at| now > expires_at) {
        return Err(ReleaseVerifyError::SigningKeyExpired);
    }
    let signature = decode_base64(signature.trim())
        .filter(|signature| signature.len() == ED25519_SIGNATURE_BYTES)
        .ok_or(ReleaseVerifyError::MalformedSignature)?;
    if !verifier.verify_ed25519(&key.public_key_spki_der, bytes, &signature) {
        return Err(ReleaseVerifyError::SignatureInvalid);
    }

    let wire: ManifestWire =
        serde_json::from_slice(bytes).map_err(|_| ReleaseVerifyError::ManifestShape("document"))?;
    if wire.schema != RELEASE_MANIFEST_SCHEMA {
        return Err(ReleaseVerifyError::UnknownManifestSchema);
    }
    wire.into_manifest(manifest_digest)
}

/// What the running build expects of an offered update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateExpectation {
    pub channel: ReleaseChannel,
    pub repository: String,
    pub installed: ReleaseVersion,
    pub offered: ReleaseVersion,
}

/// Size and SHA-256 of a staged file, measured from its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ArtifactObservation {
    pub digest: Sha256Digest,
    pub size_bytes: u64,
}

/// Streams `path` through SHA-256.
pub fn observe_file(path: &Path) -> io::Result<ArtifactObservation> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut size_bytes = 0u64;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(buffer.get(..read).unwrap_or_default());
        size_bytes = size_bytes.saturating_add(read as u64);
    }
    Ok(ArtifactObservation { digest: hasher.finalize(), size_bytes })
}

impl ReleaseManifestV1 {
    /// Refuses a cross-channel splice, a foreign repository, a version or tag that differs from
    /// the offer, and any version that is not newer than the installed one.
    pub fn admit_update(&self, expectation: &UpdateExpectation) -> Result<(), ReleaseVerifyError> {
        if self.channel != expectation.channel {
            return Err(ReleaseVerifyError::ChannelMismatch { expected: expectation.channel, found: self.channel });
        }
        if self.repo != expectation.repository {
            return Err(ReleaseVerifyError::RepositoryMismatch);
        }
        if self.version != expectation.offered || self.release_tag != format!("v{}", self.version.as_str()) {
            return Err(ReleaseVerifyError::VersionMismatch);
        }
        if self.version <= expectation.installed {
            return Err(ReleaseVerifyError::NotNewer);
        }
        Ok(())
    }

    pub fn artifact(&self, filename: &str) -> Option<&ReleaseArtifact> {
        self.artifacts.iter().find(|artifact| artifact.filename == filename)
    }

    /// Checks a downloaded file against the manifest before it is staged: an update payload of
    /// this platform with exactly the signed size and digest.
    pub fn verify_staged_artifact(
        &self,
        filename: &str,
        platform: ArtifactPlatform,
        observed: &ArtifactObservation,
    ) -> Result<&ReleaseArtifact, ReleaseVerifyError> {
        let artifact = self.artifact(filename).ok_or(ReleaseVerifyError::ArtifactUnknown)?;
        if artifact.kind == ArtifactKind::Blockmap || artifact.manual_download_only {
            return Err(ReleaseVerifyError::ArtifactNotStageable);
        }
        if artifact.platform != platform {
            return Err(ReleaseVerifyError::ArtifactPlatformMismatch);
        }
        if artifact.size_bytes != observed.size_bytes {
            return Err(ReleaseVerifyError::ArtifactSizeMismatch);
        }
        if *artifact.digest.digest() != observed.digest {
            return Err(ReleaseVerifyError::ArtifactDigestMismatch);
        }
        Ok(artifact)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::ports::ManualClock;

    use super::*;
    use crate::crypto::encode_base64;

    const TRUST: &str = include_str!("../../../../docs/contracts/desktop-release-manifest.trust.json");
    const VECTOR: &str =
        include_str!("../../../../packages/ui-mac/src/main/testvectors/desktop-release-manifest/manifest.valid.json");
    const VECTOR_KEY_ID: &str = "eeec5ee91daa83cbd33c3d016da2ce72d7c247f5f7fd62831d6ae881e352ff42";
    const FAKE_KEY: &[u8] = b"test-only spki der bytes of the fake ed25519 key";

    /// Deterministic stand-in for ed25519: SHA-256(key || message) || SHA-256(message || key).
    struct FakeEd25519;

    fn fake_sign(key: &[u8], message: &[u8]) -> Vec<u8> {
        let mut forward = key.to_vec();
        forward.extend_from_slice(message);
        let mut backward = message.to_vec();
        backward.extend_from_slice(key);
        let mut out = sha256(&forward).as_bytes().to_vec();
        out.extend_from_slice(sha256(&backward).as_bytes());
        out
    }

    impl ManifestSignatureVerifier for FakeEd25519 {
        fn verify_ed25519(&self, key: &[u8], message: &[u8], signature: &[u8]) -> bool {
            fake_sign(key, message) == signature
        }
    }

    fn key_id() -> String {
        sha256(FAKE_KEY).to_hex()
    }

    fn trust_json(status: &str, not_after: Option<&str>, revoked: &[(&str, &str)]) -> String {
        let not_after = not_after.map_or(String::new(), |at| format!(r#","notAfter":"{at}""#));
        let revoked: Vec<String> = revoked
            .iter()
            .map(|(digest, reason)| {
                format!(r#"{{"sha256":"{digest}","reason":"{reason}","revokedAt":"2026-09-01T00:00:00Z"}}"#)
            })
            .collect();
        format!(
            r#"{{"schema":"codepuppy.release-manifest.trust.v1","sequence":2,"publishedAt":"2026-08-19T05:08:13Z","keys":[{{"keyId":"{}","publicKey":"{}","status":"{status}","notBefore":"2026-08-01T00:00:00Z"{not_after}}}],"revokedManifests":[{}]}}"#,
            key_id(),
            encode_base64(FAKE_KEY),
            revoked.join(",")
        )
    }

    fn trust(status: &str, not_after: Option<&str>) -> ReleaseTrustRootV1 {
        ReleaseTrustRootV1::parse(trust_json(status, not_after, &[]).as_bytes()).unwrap()
    }

    fn manifest_bytes() -> Vec<u8> {
        VECTOR.replace(VECTOR_KEY_ID, &key_id()).into_bytes()
    }

    fn signature(bytes: &[u8]) -> String {
        format!("{}\n", encode_base64(&fake_sign(FAKE_KEY, bytes)))
    }

    fn clock() -> ManualClock {
        ManualClock::starting_at(parse_rfc3339("2026-12-21T00:00:00Z").unwrap())
    }

    fn verify(bytes: &[u8], trust: &ReleaseTrustRootV1) -> Result<ReleaseManifestV1, ReleaseVerifyError> {
        verify_release_manifest(bytes, &signature(bytes), trust, &FakeEd25519, &clock())
    }

    fn version(text: &str) -> ReleaseVersion {
        ReleaseVersion::parse(text).unwrap()
    }

    #[test]
    fn the_vendored_trust_root_parses_and_its_key_id_is_the_spki_digest() {
        let root = ReleaseTrustRootV1::parse(TRUST.as_bytes()).unwrap();
        assert_eq!(root.sequence, 1);
        assert_eq!(root.keys.len(), 1);
        let key = &root.keys[0];
        assert_eq!(key.key_id.as_str(), "a4062792c8fcc960cf1f80e98e63eccc48fb7741cf736da5eb42f169b2e1379c");
        assert_eq!(sha256(&key.public_key_spki_der).to_hex(), key.key_id.as_str());
        assert_eq!(key.public_key_spki_der.len(), 44, "an ed25519 SPKI DER key");
        assert_eq!(key.status, TrustKeyStatus::Active);
        assert_eq!(key.not_before, UtcTimestamp::from_epoch_millis(1_787_116_093_000));
        assert_eq!(key.expires_at, None);
    }

    #[test]
    fn malformed_trust_roots_fail_closed() {
        let good = trust_json("active", None, &[]);
        let cases = [
            good.replace("codepuppy.release-manifest.trust.v1", "codepuppy.release-manifest.trust.v2"),
            good.replace(r#""sequence":2"#, r#""sequence":0"#),
            good.replace(r#""status":"active""#, r#""status":"unknown""#),
            good.replace(&key_id(), &"0".repeat(64)),
            good.replace(r#""notBefore":"2026-08-01T00:00:00Z""#, r#""notBefore":"yesterday""#),
            good.replace(r#""revokedManifests":[]"#, r#""revokedManifests":[],"extra":1"#),
            good.replace(&encode_base64(FAKE_KEY), "!!!"),
        ];
        for case in cases {
            assert!(
                matches!(ReleaseTrustRootV1::parse(case.as_bytes()), Err(ReleaseVerifyError::TrustSchema(_))),
                "{case}"
            );
        }
        let duplicated = good.replace(r#""keys":[{"#, &format!(r#""keys":[{{"keyId":"{}","publicKey":"{}","status":"retiring","notBefore":"2026-08-01T00:00:00Z"}},{{"#, key_id(), encode_base64(FAKE_KEY)));
        assert_eq!(
            ReleaseTrustRootV1::parse(duplicated.as_bytes()),
            Err(ReleaseVerifyError::TrustSchema("keys[].keyId is duplicated"))
        );
    }

    #[test]
    fn a_signed_manifest_verifies_into_typed_facts() {
        let bytes = manifest_bytes();
        let manifest = verify(&bytes, &trust("active", None)).unwrap();
        assert_eq!(manifest.channel, ReleaseChannel::Stable);
        assert_eq!(manifest.version.as_str(), "0.1.4");
        assert_eq!(manifest.release_tag, "v0.1.4");
        assert_eq!(manifest.published_at, UtcTimestamp::from_epoch_millis(1_787_097_600_000));
        assert_eq!(manifest.signing_key_id.as_str(), key_id());
        assert_eq!(manifest.manifest_digest, sha256(&bytes));
        assert_eq!(manifest.artifacts.len(), 3);
        let dmg = manifest.artifact("codepuppy-mac-arm64.dmg").unwrap();
        assert_eq!(
            (dmg.platform, dmg.arch, dmg.kind, dmg.size_bytes),
            (ArtifactPlatform::Darwin, ArtifactArch::Arm64, ArtifactKind::Installer, 111)
        );
        assert_eq!(dmg.digest.digest().to_hex(), "6652eabd1eceba46459c321bb97517f4b13a8c1d5c870274ea8e5b135181c6ec");
        assert_eq!(manifest.feeds[0].version, version("0.1.4"));
        assert_eq!(manifest.sbom.component_count, 42);
        let retiring = verify(&bytes, &trust("retiring", None)).unwrap();
        assert_eq!(retiring, manifest, "a retiring key still verifies");
    }

    #[test]
    fn verification_fails_closed_on_every_trust_and_signature_defect() {
        let bytes = manifest_bytes();
        let good_trust = trust("active", None);
        let digest = sha256(&bytes).to_hex();
        let recalled =
            ReleaseTrustRootV1::parse(trust_json("active", None, &[(&digest, "bad build")]).as_bytes()).unwrap();
        assert_eq!(
            verify(&bytes, &recalled),
            Err(ReleaseVerifyError::ManifestRevoked { reason: String::from("bad build") })
        );
        assert_eq!(verify(&bytes, &trust("revoked", None)), Err(ReleaseVerifyError::SigningKeyRevoked));
        assert_eq!(
            verify(&bytes, &trust("active", Some("2026-11-30T23:59:59Z"))),
            Err(ReleaseVerifyError::SigningKeyExpired)
        );
        let early = ManualClock::starting_at(parse_rfc3339("2026-07-01T00:00:00Z").unwrap());
        assert_eq!(
            verify_release_manifest(&bytes, &signature(&bytes), &good_trust, &FakeEd25519, &early),
            Err(ReleaseVerifyError::SigningKeyNotYetValid)
        );
        let original = VECTOR.as_bytes();
        assert_eq!(verify(original, &good_trust), Err(ReleaseVerifyError::UnknownSigningKey));
        let tampered =
            String::from_utf8(bytes.clone()).unwrap().replace(r#""size": 111"#, r#""size": 112"#).into_bytes();
        assert_eq!(
            verify_release_manifest(&tampered, &signature(&bytes), &good_trust, &FakeEd25519, &clock()),
            Err(ReleaseVerifyError::SignatureInvalid)
        );
        for bad_signature in ["", "not base64!", &encode_base64(&[0u8; 63])] {
            assert_eq!(
                verify_release_manifest(&bytes, bad_signature, &good_trust, &FakeEd25519, &clock()),
                Err(ReleaseVerifyError::MalformedSignature),
                "{bad_signature:?}"
            );
        }
        let future_schema =
            String::from_utf8(bytes.clone()).unwrap().replace(RELEASE_MANIFEST_SCHEMA, "codepuppy.release.manifest.v2");
        assert_eq!(verify(future_schema.as_bytes(), &good_trust), Err(ReleaseVerifyError::UnknownManifestSchema));
        let bad_key = String::from_utf8(bytes.clone()).unwrap().replace(&key_id(), "ABC");
        assert_eq!(verify(bad_key.as_bytes(), &good_trust), Err(ReleaseVerifyError::MalformedKeyId));
        assert_eq!(verify(b"[1,2]", &good_trust), Err(ReleaseVerifyError::ManifestNotJson));
        assert_eq!(verify(b"{", &good_trust), Err(ReleaseVerifyError::ManifestNotJson));
    }

    #[test]
    fn a_signed_manifest_with_an_unknown_or_invalid_field_is_still_refused() {
        let text = String::from_utf8(manifest_bytes()).unwrap();
        let good_trust = trust("active", None);
        let cases = [
            (text.replacen(r#""repo""#, r#""extra": true, "repo""#, 1), "document"),
            (text.replace(r#""channel": "prod""#, r#""channel": "stable""#), "channel"),
            (text.replace(r#""version": "0.1.4""#, r#""version": "0.1""#), "version"),
            (text.replace(r#""kind": "installer""#, r#""kind": "script""#), "artifacts[].kind"),
            (text.replace("codepuppy-mac-arm64.zip", "../escape.zip"), "artifacts[].filename"),
            (text.replace("codepuppy-mac-x64.dmg", "codepuppy-mac-arm64.dmg"), "artifacts[].filename"),
            (text.replace(r#""size": 333"#, r#""size": 0"#), "artifacts[].size"),
        ];
        for (case, field) in cases {
            assert_eq!(verify(case.as_bytes(), &good_trust), Err(ReleaseVerifyError::ManifestShape(field)), "{field}");
        }
    }

    #[test]
    fn update_admission_refuses_cross_channel_foreign_repo_mismatch_and_downgrade() {
        let manifest = verify(&manifest_bytes(), &trust("active", None)).unwrap();
        let expectation = UpdateExpectation {
            channel: release_channel_of(BuildChannel::Prod),
            repository: String::from("jinjunnn/alpha-code"),
            installed: version("0.1.3"),
            offered: version("0.1.4"),
        };
        manifest.admit_update(&expectation).unwrap();
        assert_eq!(
            manifest.admit_update(&UpdateExpectation {
                channel: release_channel_of(BuildChannel::Beta),
                ..expectation.clone()
            }),
            Err(ReleaseVerifyError::ChannelMismatch {
                expected: ReleaseChannel::Preview,
                found: ReleaseChannel::Stable
            })
        );
        assert_eq!(
            manifest
                .admit_update(&UpdateExpectation { repository: String::from("someone/else"), ..expectation.clone() }),
            Err(ReleaseVerifyError::RepositoryMismatch)
        );
        assert_eq!(
            manifest.admit_update(&UpdateExpectation { offered: version("0.1.5"), ..expectation.clone() }),
            Err(ReleaseVerifyError::VersionMismatch)
        );
        for installed in ["0.1.4", "0.1.10", "1.0.0-beta.1"] {
            assert_eq!(
                manifest.admit_update(&UpdateExpectation { installed: version(installed), ..expectation.clone() }),
                Err(ReleaseVerifyError::NotNewer),
                "{installed}"
            );
        }
        assert_eq!(wire_channel(ReleaseChannel::Preview), "beta");
    }

    #[test]
    fn staging_checks_platform_kind_exact_size_and_digest() {
        let artifact_bytes = b"0123456789";
        let digest = sha256(artifact_bytes).to_hex();
        let text = String::from_utf8(manifest_bytes())
            .unwrap()
            .replace(r#""size": 222"#, r#""size": 10"#)
            .replace("4b9a4ac59f3c3aa32273260df6cf4bf358d1c46f8415126aa35b6380d0abb8f7", &digest)
            .replacen(r#""kind": "installer""#, r#""kind": "blockmap""#, 1);
        let manifest = verify(text.as_bytes(), &trust("active", None)).unwrap();

        let dir = std::env::temp_dir().join(format!("cp-release-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("codepuppy-mac-arm64.zip");
        std::fs::write(&path, artifact_bytes).unwrap();
        let observed = observe_file(&path).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(observed, ArtifactObservation { digest: sha256(artifact_bytes), size_bytes: 10 });

        let staged =
            manifest.verify_staged_artifact("codepuppy-mac-arm64.zip", ArtifactPlatform::Darwin, &observed).unwrap();
        assert_eq!(staged.kind, ArtifactKind::UpdaterArchive);
        let checks = [
            (
                "codepuppy-mac-arm64.zip",
                ArtifactPlatform::Win32,
                observed,
                ReleaseVerifyError::ArtifactPlatformMismatch,
            ),
            (
                "codepuppy-mac-arm64.zip",
                ArtifactPlatform::Darwin,
                ArtifactObservation { size_bytes: 11, ..observed },
                ReleaseVerifyError::ArtifactSizeMismatch,
            ),
            (
                "codepuppy-mac-arm64.zip",
                ArtifactPlatform::Darwin,
                ArtifactObservation { digest: sha256(b"other"), ..observed },
                ReleaseVerifyError::ArtifactDigestMismatch,
            ),
            ("codepuppy-mac-arm64.dmg", ArtifactPlatform::Darwin, observed, ReleaseVerifyError::ArtifactNotStageable),
            ("missing.zip", ArtifactPlatform::Darwin, observed, ReleaseVerifyError::ArtifactUnknown),
        ];
        for (filename, platform, observation, expected) in checks {
            assert_eq!(manifest.verify_staged_artifact(filename, platform, &observation), Err(expected), "{filename}");
        }
    }

    #[test]
    fn versions_follow_semver_precedence() {
        let ordered = [
            "0.1.4",
            "0.1.10",
            "0.2.0",
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
        ];
        for pair in ordered.windows(2) {
            assert!(version(pair[0]) < version(pair[1]), "{} < {}", pair[0], pair[1]);
        }
        for bad in ["1.0", "1.0.0.0", "01.0.0", "1.0.0-", "1.0.0-01", "1.0.0+build", "v1.0.0", "1.0.0-a..b"] {
            assert_eq!(ReleaseVersion::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn rfc3339_timestamps_parse_to_utc_milliseconds() {
        let cases = [
            ("2026-08-19T05:08:13Z", 1_787_116_093_000),
            ("2026-08-19T00:00:00.000Z", 1_787_097_600_000),
            ("2026-08-19T13:08:13+08:00", 1_787_116_093_000),
            ("2024-02-29T23:59:59.1234Z", 1_709_251_199_123),
            ("1969-12-31T23:59:59Z", -1_000),
        ];
        for (text, millis) in cases {
            assert_eq!(parse_rfc3339(text), Some(UtcTimestamp::from_epoch_millis(millis)), "{text}");
        }
        for bad in [
            "2026-02-30T00:00:00Z",
            "2025-02-29T00:00:00Z",
            "2026-08-19 05:08:13Z",
            "2026-08-19T24:00:00Z",
            "2026-08-19T05:08:13",
            "2026-08-19T05:08:13.Z",
            "2026-8-19T05:08:13Z",
        ] {
            assert_eq!(parse_rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn build_channels_map_onto_distinct_release_channels() {
        let channels: BTreeSet<&str> =
            BuildChannel::ALL.iter().map(|channel| wire_channel(release_channel_of(*channel))).collect();
        assert_eq!(channels.len(), 3);
        assert_eq!(release_channel_of(BuildChannel::Prod), ReleaseChannel::Stable);
        assert_eq!(channel_of_wire("prod"), Some(ReleaseChannel::Stable));
        assert!(host_artifact_platform().is_some() || !cfg!(any(target_os = "macos", target_os = "windows")));
    }
}
