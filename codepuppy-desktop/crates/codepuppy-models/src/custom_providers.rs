//! Custom provider endpoints (writer `custom-providers`): endpoints the user adds by URL,
//! request protocol and key (`custom-provider-truth.ts`, `ext-config.ts validateProviderInput`).
//!
//! The key is never part of this state: an entry only records whether the BYOK key table holds a
//! key for it (`has_credential`). An entry is usable when it is enabled and has a key.
//!
//! Every change that alters what the engine would be given changes the
//! [`EngineProjectionTrigger`], so the engine adapter re-projects the effective provider config
//! exactly when it must.
//!
//! Base URL admission follows the egress fence (`classifyBaseUrl`): `https` only, never this
//! machine, a DNS name or dotted IPv4 host and a valid port. A URL that embeds a user name or
//! password is refused too, so no credential reaches this state in plain text.

use std::collections::BTreeSet;

use codepuppy_contracts::models::{EngineModelRef, ModelId, ProviderId};
use codepuppy_contracts::primitives::{Sha256Digest, Sha256Hasher};

use crate::catalog_wire::{BYOK_ADAPTERS, ProviderProtocol};

mod change;

pub use change::{EndpointClash, EndpointDraft, EndpointField, EndpointPart, EndpointRevisions};

/// The request protocol a custom endpoint speaks.
pub type CustomProviderProtocol = ProviderProtocol;

/// The platform gateway's provider id; no custom endpoint may take it.
pub const PLATFORM_PROVIDER_ID: &str = "codepuppy";

const BYOK_ENGINE_SUFFIX: &str = "-byok";
const MAX_PROVIDER_ID_CHARS: usize = 64;
/// How long an id made from a name is, without the number that may follow it.
const MAX_NAMED_ID_CHARS: usize = 60;
/// The id of an endpoint whose name has nothing an id can have.
const UNNAMED_ID: &str = "custom";
const DEFAULT_HTTPS_PORT: u32 = 443;
const DIGEST_DOMAIN: &[u8] = b"codepuppy.custom-providers.v1";

/// One model an endpoint serves.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CustomModelEntryV1 {
    pub id: ModelId,
    /// The user declared that this model accepts images; absent means text only.
    pub image_input: bool,
}

/// One custom endpoint.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CustomProviderEntryV1 {
    /// Also its engine provider id.
    pub provider_id: ProviderId,
    pub display_name: String,
    pub protocol: CustomProviderProtocol,
    pub base_url: String,
    pub models: Vec<CustomModelEntryV1>,
    pub enabled: bool,
    /// The BYOK key table holds a key for this endpoint. The key itself is never stored here.
    pub has_credential: bool,
}

impl CustomProviderEntryV1 {
    /// Enabled and keyed: the engine can be given this endpoint.
    pub const fn usable(&self) -> bool {
        self.enabled && self.has_credential
    }

    /// The host it is on, with its port when that is not the usual one.
    pub fn host(&self) -> &str {
        let rest = self.base_url.split_once("://").map_or(self.base_url.as_str(), |(_, rest)| rest);
        rest.split(['/', '?', '#']).next().unwrap_or(rest)
    }

    pub fn serves(&self, model_id: &ModelId) -> bool {
        self.models.iter().any(|model| &model.id == model_id)
    }

    pub fn model(&self, model_id: &ModelId) -> Option<&CustomModelEntryV1> {
        self.models.iter().find(|model| &model.id == model_id)
    }

    /// The model a test of the endpoint asks.
    pub fn tested(&self) -> Option<&ModelId> {
        self.models.first().map(|model| &model.id)
    }

    /// The engine references of this endpoint's models.
    pub fn engine_refs(&self) -> impl Iterator<Item = EngineModelRef> + '_ {
        self.models
            .iter()
            .map(|model| EngineModelRef { provider_id: self.provider_id.clone(), model_id: model.id.clone() })
    }

    /// Canonical digest of this endpoint's connection and model contract (`id`, `protocol`, `base_url`, `models`),
    /// binding a staged service credential to the exact persisted endpoint configuration.
    pub fn pair_digest(&self) -> Sha256Digest {
        let mut hasher = Sha256Hasher::new();
        let mut field = |bytes: &[u8]| {
            hasher.update(&(bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        };
        field(DIGEST_DOMAIN);
        field(self.provider_id.as_str().as_bytes());
        field(self.protocol.as_str().as_bytes());
        field(self.base_url.as_bytes());
        field(&(self.models.len() as u64).to_le_bytes());
        for model in &self.models {
            field(model.id.as_str().as_bytes());
            field(&[u8::from(model.image_input)]);
        }
        hasher.finalize()
    }
}

/// Why a base URL is not admitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BaseUrlRejection {
    InvalidUrl,
    NotHttps,
    Loopback,
    EmbeddedCredentials,
    HostShape,
    Port,
}

/// Why a custom provider change is refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CustomProviderError {
    #[error("the provider id is not 1 to 64 letters, digits, `.`, `_` or `-` starting with a letter or digit")]
    InvalidId,
    #[error("the provider id `{0}` is reserved by the platform or a built-in direct provider")]
    ReservedId(String),
    #[error("the provider needs a name")]
    MissingName,
    #[error("the base URL is not admitted: {0:?}")]
    BaseUrl(BaseUrlRejection),
    #[error("the provider needs at least one model")]
    NoModels,
    #[error("model `{0}` is listed twice")]
    DuplicateModel(String),
    #[error("provider `{0}` already exists")]
    DuplicateProvider(String),
    #[error("provider `{0}` does not exist")]
    UnknownProvider(String),
    #[error("custom providers are not loaded yet")]
    NotLoaded,
    #[error("the stored custom providers cannot be read now")]
    Unreadable,
    /// Reading them again changes nothing; they have to be set aside first.
    #[error("the stored custom providers are damaged")]
    Damaged,
    #[error("the provider was changed in the same parts since it was read")]
    Changed(Box<EndpointClash>),
}

/// The digest of everything the engine projection reads from custom providers. Equal digests mean
/// the engine already has the right provider config.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EngineProjectionTrigger {
    pub digest: Sha256Digest,
}

/// A change to the custom provider list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CustomProviderEdit {
    Add(CustomProviderEntryV1),
    /// Replaces the entry with the same provider id.
    Replace(CustomProviderEntryV1),
    Remove(ProviderId),
    SetEnabled {
        provider_id: ProviderId,
        enabled: bool,
    },
    SetCredential {
        provider_id: ProviderId,
        has_credential: bool,
    },
}

/// The validated custom provider list, in the user's order.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CustomProvidersV1 {
    entries: Vec<CustomProviderEntryV1>,
}

impl CustomProvidersV1 {
    /// Validates every entry and that provider ids are unique.
    pub fn new(entries: Vec<CustomProviderEntryV1>) -> Result<Self, CustomProviderError> {
        for (index, entry) in entries.iter().enumerate() {
            validate_entry(entry)?;
            if entries[..index].iter().any(|earlier| earlier.provider_id == entry.provider_id) {
                return Err(CustomProviderError::DuplicateProvider(entry.provider_id.as_str().to_owned()));
            }
        }
        Ok(Self { entries })
    }

    pub fn entries(&self) -> &[CustomProviderEntryV1] {
        &self.entries
    }

    pub fn get(&self, provider_id: &ProviderId) -> Option<&CustomProviderEntryV1> {
        self.entries.iter().find(|entry| &entry.provider_id == provider_id)
    }

    /// Whether `provider_id` names one of these endpoints, usable or not.
    pub fn contains(&self, provider_id: &ProviderId) -> bool {
        self.get(provider_id).is_some()
    }

    /// The id of a new endpoint called `name`: what the name has of small letters, digits, `.`, `_` and `-`,
    /// and a number after it while that is the id of something else (`newProviderId`), or of one of `taken`.
    pub fn new_id(&self, name: &str, taken: &BTreeSet<ProviderId>) -> String {
        let mut id = String::new();
        for letter in name.chars().flat_map(char::to_lowercase) {
            if letter.is_ascii_lowercase() || letter.is_ascii_digit() || matches!(letter, '.' | '_') {
                id.push(letter);
            } else if !id.ends_with('-') {
                id.push('-');
            }
        }
        let id = id.trim_start_matches(['-', '.', '_']);
        let id: String = id.trim_end_matches('-').chars().take(MAX_NAMED_ID_CHARS).collect();
        let base = if id.is_empty() { UNNAMED_ID.to_owned() } else { id };
        let is_free = |id: &String| {
            let mut others = self.entries.iter().map(|entry| &entry.provider_id).chain(taken);
            !is_reserved_provider_id(id) && !others.any(|other| other.as_str() == id)
        };
        let numbered = (2_u32..).map(|number| format!("{base}-{number}"));
        std::iter::once(base.clone()).chain(numbered).find(is_free).unwrap_or(base)
    }

    /// These endpoints with those of `off` switched off, and all others on.
    #[must_use]
    pub fn switched(mut self, off: &BTreeSet<ProviderId>) -> Self {
        for entry in &mut self.entries {
            entry.enabled = !off.contains(&entry.provider_id);
        }
        self
    }

    /// The entries the engine can be given, in order.
    pub fn usable(&self) -> impl Iterator<Item = &CustomProviderEntryV1> {
        self.entries.iter().filter(|entry| entry.usable())
    }

    /// Whether `reference` is a model of a usable endpoint.
    pub fn allows(&self, reference: &EngineModelRef) -> bool {
        self.get(&reference.provider_id).is_some_and(|entry| entry.usable() && entry.serves(&reference.model_id))
    }

    /// The list after `edit`, validated as a whole.
    pub fn apply(&self, edit: CustomProviderEdit) -> Result<Self, CustomProviderError> {
        let mut entries = self.entries.clone();
        let position = |entries: &[CustomProviderEntryV1], id: &ProviderId| {
            entries
                .iter()
                .position(|entry| &entry.provider_id == id)
                .ok_or_else(|| CustomProviderError::UnknownProvider(id.as_str().to_owned()))
        };
        match edit {
            CustomProviderEdit::Add(entry) => {
                if self.contains(&entry.provider_id) {
                    return Err(CustomProviderError::DuplicateProvider(entry.provider_id.as_str().to_owned()));
                }
                entries.push(entry);
            }
            CustomProviderEdit::Replace(entry) => {
                let index = position(&entries, &entry.provider_id)?;
                if let Some(slot) = entries.get_mut(index) {
                    *slot = entry;
                }
            }
            CustomProviderEdit::Remove(provider_id) => {
                let index = position(&entries, &provider_id)?;
                entries.remove(index);
            }
            CustomProviderEdit::SetEnabled { provider_id, enabled } => {
                let index = position(&entries, &provider_id)?;
                if let Some(entry) = entries.get_mut(index) {
                    entry.enabled = enabled;
                }
            }
            CustomProviderEdit::SetCredential { provider_id, has_credential } => {
                let index = position(&entries, &provider_id)?;
                if let Some(entry) = entries.get_mut(index) {
                    entry.has_credential = has_credential;
                }
            }
        }
        Self::new(entries)
    }

    /// The projection digest: entries in provider id order, every field length-prefixed.
    pub fn projection_trigger(&self) -> EngineProjectionTrigger {
        let mut ordered: Vec<&CustomProviderEntryV1> = self.entries.iter().collect();
        ordered.sort_by(|a, b| a.provider_id.cmp(&b.provider_id));
        let mut hasher = Sha256Hasher::new();
        let mut field = |bytes: &[u8]| {
            hasher.update(&(bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        };
        field(DIGEST_DOMAIN);
        field(&(ordered.len() as u64).to_le_bytes());
        for entry in ordered {
            field(entry.provider_id.as_str().as_bytes());
            field(entry.display_name.as_bytes());
            field(entry.protocol.as_str().as_bytes());
            field(entry.base_url.as_bytes());
            field(&[u8::from(entry.enabled), u8::from(entry.has_credential)]);
            field(&(entry.models.len() as u64).to_le_bytes());
            for model in &entry.models {
                field(model.id.as_str().as_bytes());
                field(&[u8::from(model.image_input)]);
            }
        }
        EngineProjectionTrigger { digest: hasher.finalize() }
    }
}

/// Is `id` taken by the platform, a built-in direct provider or its engine id?
pub fn is_reserved_provider_id(id: &str) -> bool {
    id == PLATFORM_PROVIDER_ID
        || BYOK_ADAPTERS.iter().any(|adapter| {
            id == adapter.id || id.strip_suffix(BYOK_ENGINE_SUFFIX).is_some_and(|display| display == adapter.id)
        })
}

/// `^[a-zA-Z0-9][a-zA-Z0-9._-]{0,63}$` (`isExtensionName`).
fn is_provider_id_shape(id: &str) -> bool {
    let mut chars = id.chars();
    let lead = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    lead && id.chars().count() <= MAX_PROVIDER_ID_CHARS
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Checks one entry on its own.
pub fn validate_entry(entry: &CustomProviderEntryV1) -> Result<(), CustomProviderError> {
    let id = entry.provider_id.as_str();
    if !is_provider_id_shape(id) {
        return Err(CustomProviderError::InvalidId);
    }
    if is_reserved_provider_id(id) {
        return Err(CustomProviderError::ReservedId(id.to_owned()));
    }
    if entry.display_name.is_empty() {
        return Err(CustomProviderError::MissingName);
    }
    classify_base_url(&entry.base_url).map_err(CustomProviderError::BaseUrl)?;
    if entry.models.is_empty() {
        return Err(CustomProviderError::NoModels);
    }
    for (index, model) in entry.models.iter().enumerate() {
        if entry.models[..index].iter().any(|earlier| earlier.id == model.id) {
            return Err(CustomProviderError::DuplicateModel(model.id.as_str().to_owned()));
        }
    }
    Ok(())
}

/// `127.d.d.d` (`LOOPBACK_V4`).
fn is_v4_loopback(host: &str) -> bool {
    let octets: Vec<&str> = host.split('.').collect();
    octets.len() == 4
        && octets.first() == Some(&"127")
        && octets.iter().all(|octet| (1..=3).contains(&octet.len()) && octet.bytes().all(|b| b.is_ascii_digit()))
}

fn is_loopback_host(host: &str) -> bool {
    matches!(host, "localhost" | "localhost." | "0.0.0.0" | "::1" | "[::1]" | "::" | "[::]")
        || host.ends_with(".localhost")
        || is_v4_loopback(host)
}

/// A lowercase DNS name: labels of letters, digits and inner hyphens, no trailing dot.
fn is_dns_name(host: &str) -> bool {
    !host.is_empty()
        && host.split('.').all(|label| {
            let bytes = label.as_bytes();
            !bytes.is_empty()
                && bytes.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
                && bytes.first() != Some(&b'-')
                && bytes.last() != Some(&b'-')
        })
}

/// A host whose last label is numeric is an IPv4 address to URL parsers (which also read `127.1`,
/// `0x7f.0.0.1` or `017700000001` as `127.0.0.1`). Only the canonical dotted quad is admitted.
fn ipv4_host(host: &str) -> Option<Result<(), BaseUrlRejection>> {
    let last = host.rsplit('.').next().unwrap_or(host);
    let hex = last.strip_prefix("0x").or_else(|| last.strip_prefix("0X"));
    let numeric = match hex {
        Some(digits) => digits.bytes().all(|b| b.is_ascii_hexdigit()),
        None => !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()),
    };
    if !numeric {
        return None;
    }
    let octets: Vec<&str> = host.split('.').collect();
    let canonical = octets.len() == 4
        && octets.iter().all(|octet| {
            (1..=3).contains(&octet.len())
                && octet.bytes().all(|b| b.is_ascii_digit())
                && !(octet.len() > 1 && octet.starts_with('0'))
                && octet.parse::<u16>().is_ok_and(|value| value <= 255)
        });
    Some(if canonical { Ok(()) } else { Err(BaseUrlRejection::HostShape) })
}

/// Admission of an endpoint base URL (see the module documentation).
pub fn classify_base_url(raw: &str) -> Result<(), BaseUrlRejection> {
    if raw.is_empty() || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(BaseUrlRejection::InvalidUrl);
    }
    let (scheme, rest) = raw.split_once("://").ok_or(BaseUrlRejection::InvalidUrl)?;
    let scheme_ok = scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !scheme_ok {
        return Err(BaseUrlRejection::InvalidUrl);
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = rest.get(..authority_end).unwrap_or_default();
    if authority.contains('@') {
        return Err(BaseUrlRejection::EmbeddedCredentials);
    }
    let (host, port) = if let Some(bracketed) = authority.strip_prefix('[') {
        let (inner, after) = bracketed.split_once(']').ok_or(BaseUrlRejection::InvalidUrl)?;
        (format!("[{inner}]"), after.strip_prefix(':'))
    } else {
        match authority.rsplit_once(':') {
            Some((host, port)) => (host.to_owned(), Some(port)),
            None => (authority.to_owned(), None),
        }
    };
    let host = host.to_ascii_lowercase();
    if host.is_empty() {
        return Err(BaseUrlRejection::InvalidUrl);
    }
    // Loopback first: the trouble with `http://localhost:11434` is the machine, not the scheme.
    if is_loopback_host(&host) {
        return Err(BaseUrlRejection::Loopback);
    }
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(BaseUrlRejection::NotHttps);
    }
    match ipv4_host(&host) {
        Some(verdict) => verdict?,
        None if is_dns_name(&host) => {}
        None => return Err(BaseUrlRejection::HostShape),
    }
    let port = match port {
        None | Some("") => DEFAULT_HTTPS_PORT,
        Some(digits) if digits.bytes().all(|b| b.is_ascii_digit()) && digits.len() <= 5 => {
            digits.parse().map_err(|_| BaseUrlRejection::Port)?
        }
        Some(_) => return Err(BaseUrlRejection::Port),
    };
    if !(1..=65_535).contains(&port) {
        return Err(BaseUrlRejection::Port);
    }
    Ok(())
}
