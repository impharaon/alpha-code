//! The eight foundational value primitives (design §4.8 S3, E3, R3, S2, R5).

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::entities::{AccountEpoch, EngineGeneration, WorkspaceId};

/// Validation failure for a primitive value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PrimitiveError {
    #[error("expected exactly 64 lowercase hexadecimal characters")]
    InvalidSha256,
    #[error("expected the `sha256:` prefix followed by 64 lowercase hexadecimal characters")]
    InvalidPrefixedSha256,
    #[error("expected an opaque revision token")]
    InvalidRevision,
    #[error("expected a three-letter uppercase ISO 4217 currency code")]
    InvalidCurrency,
    #[error("amounts with different currencies cannot be combined")]
    CurrencyMismatch,
    #[error("the amount overflowed the minor-unit range")]
    AmountOverflow,
}

const HEX: &[u8; 16] = b"0123456789abcdef";

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// A full SHA-256 digest. Text forms are always the complete 64 lowercase hex characters;
/// there is no truncating accessor.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Sha256Digest([u8; 32]);

impl Sha256Digest {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// Parses exactly 64 lowercase hex characters.
    pub fn parse_hex(text: &str) -> Result<Self, PrimitiveError> {
        let raw = text.as_bytes();
        if raw.len() != 64 {
            return Err(PrimitiveError::InvalidSha256);
        }
        let mut out = [0u8; 32];
        let (pairs, _) = raw.as_chunks::<2>();
        for (slot, [high, low]) in out.iter_mut().zip(pairs) {
            let (Some(high), Some(low)) = (hex_value(*high), hex_value(*low)) else {
                return Err(PrimitiveError::InvalidSha256);
            };
            *slot = (high << 4) | low;
        }
        Ok(Self(out))
    }

    /// Parses the `sha256:<64 hex>` form used by authority evidence and receipts.
    pub fn parse_prefixed(text: &str) -> Result<Self, PrimitiveError> {
        text.strip_prefix("sha256:")
            .ok_or(PrimitiveError::InvalidPrefixedSha256)
            .and_then(|hex| Self::parse_hex(hex).map_err(|_| PrimitiveError::InvalidPrefixedSha256))
    }

    pub fn to_hex(&self) -> String {
        let mut out = String::with_capacity(64);
        for byte in self.0 {
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
        out
    }

    pub fn to_prefixed(&self) -> String {
        format!("sha256:{}", self.to_hex())
    }
}

impl fmt::Debug for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Sha256Digest({})", self.to_hex())
    }
}

impl fmt::Display for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for Sha256Digest {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Sha256Digest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse_hex(&text).map_err(serde::de::Error::custom)
    }
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98,
    0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
    0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8,
    0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
    0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819,
    0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
    0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
    0xc67178f2,
];

const SHA256_H0: [u32; 8] =
    [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];

fn sha256_compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (slot, word) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *slot = u32::from_be_bytes(*word);
    }
    for t in 16..64 {
        let s0 = w[t - 15].rotate_right(7) ^ w[t - 15].rotate_right(18) ^ (w[t - 15] >> 3);
        let s1 = w[t - 2].rotate_right(17) ^ w[t - 2].rotate_right(19) ^ (w[t - 2] >> 10);
        w[t] = w[t - 16].wrapping_add(s0).wrapping_add(w[t - 7]).wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (k, word) in SHA256_K.iter().zip(w) {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let choice = (e & f) ^ (!e & g);
        let t1 = h.wrapping_add(s1).wrapping_add(choice).wrapping_add(*k).wrapping_add(word);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(majority);
        (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
    }
    for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *slot = slot.wrapping_add(value);
    }
}

/// Incremental FIPS 180-4 SHA-256: the one hash routine every native crate shares. Pure
/// computation over caller-supplied bytes; it reads nothing and keeps no global state.
#[derive(Clone, Debug)]
pub struct Sha256Hasher {
    state: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    length: u64,
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256Hasher {
    pub const fn new() -> Self {
        Self { state: SHA256_H0, buffer: [0; 64], buffered: 0, length: 0 }
    }

    pub fn update(&mut self, mut bytes: &[u8]) {
        self.length = self.length.wrapping_add(bytes.len() as u64);
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(bytes.len());
            let (head, rest) = bytes.split_at(take);
            if let Some(slot) = self.buffer.get_mut(self.buffered..self.buffered + take) {
                slot.copy_from_slice(head);
            }
            self.buffered += take;
            bytes = rest;
            if self.buffered < 64 {
                return;
            }
            let block = self.buffer;
            sha256_compress(&mut self.state, &block);
            self.buffered = 0;
        }
        let (blocks, tail) = bytes.as_chunks::<64>();
        for block in blocks {
            sha256_compress(&mut self.state, block);
        }
        if let Some(slot) = self.buffer.get_mut(..tail.len()) {
            slot.copy_from_slice(tail);
        }
        self.buffered = tail.len();
    }

    pub fn finalize(mut self) -> Sha256Digest {
        // Padding: 0x80, zeros, then the message length in bits as a big-endian u64.
        let bit_length = self.length.wrapping_mul(8);
        let mut last = [0u8; 128];
        let tail = self.buffer.get(..self.buffered).unwrap_or_default();
        if let Some(slot) = last.get_mut(..tail.len()) {
            slot.copy_from_slice(tail);
        }
        last[self.buffered] = 0x80;
        let end = if self.buffered < 56 { 64 } else { 128 };
        last[end - 8..end].copy_from_slice(&bit_length.to_be_bytes());
        for block in last[..end].as_chunks::<64>().0 {
            sha256_compress(&mut self.state, block);
        }
        let mut out = [0u8; 32];
        for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.state) {
            *bytes = word.to_be_bytes();
        }
        Sha256Digest(out)
    }
}

impl Sha256Digest {
    /// SHA-256 of `bytes`.
    pub fn hash_bytes(bytes: &[u8]) -> Self {
        let mut hasher = Sha256Hasher::new();
        hasher.update(bytes);
        hasher.finalize()
    }
}

/// `#[serde(with = "...")]` codec for fields stored in the `sha256:<hex>` form.
pub mod sha256_prefixed {
    use serde::{Deserialize, Deserializer, Serializer};

    use super::Sha256Digest;

    pub fn serialize<S: Serializer>(digest: &Sha256Digest, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&digest.to_prefixed())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Sha256Digest, D::Error> {
        let text = String::deserialize(deserializer)?;
        Sha256Digest::parse_prefixed(&text).map_err(serde::de::Error::custom)
    }
}

/// A UTC instant in epoch milliseconds. There is no local-time variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UtcTimestamp(i64);

impl UtcTimestamp {
    pub const UNIX_EPOCH: Self = Self(0);

    pub const fn from_epoch_millis(millis: i64) -> Self {
        Self(millis)
    }

    pub const fn epoch_millis(&self) -> i64 {
        self.0
    }

    pub fn checked_add_millis(self, millis: i64) -> Option<Self> {
        self.0.checked_add(millis).map(Self)
    }
}

/// ISO 4217 currency code (three uppercase ASCII letters).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CurrencyCode([u8; 3]);

impl CurrencyCode {
    pub fn parse(text: &str) -> Result<Self, PrimitiveError> {
        match text.as_bytes() {
            [a, b, c] if [a, b, c].iter().all(|byte| byte.is_ascii_uppercase()) => Ok(Self([*a, *b, *c])),
            _ => Err(PrimitiveError::InvalidCurrency),
        }
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default()
    }
}

impl Serialize for CurrencyCode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for CurrencyCode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// A money amount in integer minor units with its currency. Never a float.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoneyMinor {
    pub amount_minor: i64,
    pub currency: CurrencyCode,
}

impl MoneyMinor {
    pub const fn new(amount_minor: i64, currency: CurrencyCode) -> Self {
        Self { amount_minor, currency }
    }

    pub fn checked_add(self, other: Self) -> Result<Self, PrimitiveError> {
        if self.currency != other.currency {
            return Err(PrimitiveError::CurrencyMismatch);
        }
        self.amount_minor
            .checked_add(other.amount_minor)
            .map(|amount_minor| Self { amount_minor, currency: self.currency })
            .ok_or(PrimitiveError::AmountOverflow)
    }
}

/// Opaque compare-and-set token (`s1:<64 hex>`). Callers compare tokens for equality only.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct RevisionToken(Sha256Digest);

impl RevisionToken {
    pub const fn from_digest(digest: Sha256Digest) -> Self {
        Self(digest)
    }

    /// The token of exactly `bytes` (the revision of a stored document).
    pub fn of_bytes(bytes: &[u8]) -> Self {
        Self(Sha256Digest::hash_bytes(bytes))
    }

    pub fn parse(text: &str) -> Result<Self, PrimitiveError> {
        text.strip_prefix("s1:")
            .ok_or(PrimitiveError::InvalidRevision)
            .and_then(|hex| Sha256Digest::parse_hex(hex).map_err(|_| PrimitiveError::InvalidRevision))
            .map(Self)
    }

    pub fn encode(&self) -> String {
        format!("s1:{}", self.0.to_hex())
    }
}

impl fmt::Debug for RevisionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RevisionToken({})", self.encode())
    }
}

impl Serialize for RevisionToken {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.encode())
    }
}

impl<'de> Deserialize<'de> for RevisionToken {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// Secret carrier. `Debug` and `Display` never reveal the value; reading it requires the
/// explicit [`Redacted::expose_secret`] call at the adapter that actually sends it.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Redacted<T>(T);

impl<T> Redacted<T> {
    pub const fn new(value: T) -> Self {
        Self(value)
    }

    pub const fn expose_secret(&self) -> &T {
        &self.0
    }

    pub fn into_secret(self) -> T {
        self.0
    }
}

impl<T> fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl<T> fmt::Display for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Identity fence carried by every asynchronous receipt. A receipt commits only when its
/// fence equals the owner's current fence (R3).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpochFence {
    pub account_epoch: AccountEpoch,
    pub engine_generation: EngineGeneration,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<WorkspaceId>,
}

impl EpochFence {
    /// True when a receipt issued under `self` may still commit against `current`.
    pub fn admits(&self, current: &EpochFence) -> bool {
        self == current
    }
}

/// Cause of an outcome whose effect is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AmbiguousCause {
    Transport,
    Timeout,
    ServerError,
    /// The local write may have been applied but its durability was not confirmed.
    DurabilityUnconfirmed,
}

/// Failure of an operation with side effects (S2). `Definite` means the effect did not take
/// place; `Ambiguous` means it may have and must be reconciled read-only, never retried blindly.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum MutationFailure<E> {
    Definite {
        error: E,
    },
    Ambiguous {
        #[serde(rename = "correlationId")]
        correlation_id: String,
        cause: AmbiguousCause,
    },
}

impl<E> MutationFailure<E> {
    pub const fn definite(error: E) -> Self {
        Self::Definite { error }
    }

    pub const fn is_ambiguous(&self) -> bool {
        matches!(self, Self::Ambiguous { .. })
    }
}

/// Identifier of a resource lease (engine process, PTY, driver, container stream).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LeaseId(u64);

impl LeaseId {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(&self) -> u64 {
        self.0
    }
}

/// Monotonic generation of the holder of a lease; a stale generation cannot release.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LeaseGeneration(u64);

impl LeaseGeneration {
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    pub const fn get(&self) -> u64 {
        self.0
    }
}

/// Lifetime scope that owns a lease and releases it deterministically.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum LeaseOwner {
    Application,
    Window { id: crate::entities::WindowId },
    Workspace { id: WorkspaceId },
    Session { id: crate::entities::SessionId },
}

/// A typed lease on a resource with deterministic release (R5).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResourceLease {
    pub lease_id: LeaseId,
    pub owner: LeaseOwner,
    pub generation: LeaseGeneration,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const HEX64: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    #[test]
    fn sha256_round_trips_the_full_digest_and_rejects_malformed_input() {
        let digest = Sha256Digest::parse_hex(HEX64).unwrap();
        assert_eq!(digest.to_hex(), HEX64);
        assert_eq!(digest.to_prefixed(), format!("sha256:{HEX64}"));
        assert_eq!(Sha256Digest::parse_prefixed(&format!("sha256:{HEX64}")).unwrap(), digest);
        assert_eq!(Sha256Digest::parse_hex(&HEX64[..56]), Err(PrimitiveError::InvalidSha256));
        assert_eq!(Sha256Digest::parse_hex(&HEX64.to_uppercase()), Err(PrimitiveError::InvalidSha256));
        assert_eq!(Sha256Digest::parse_prefixed(HEX64), Err(PrimitiveError::InvalidPrefixedSha256));
        let json = serde_json::to_string(&digest).unwrap();
        assert_eq!(json, format!("\"{HEX64}\""));
        assert!(serde_json::from_str::<Sha256Digest>("\"abc\"").is_err());
    }

    #[test]
    fn sha256_matches_the_nist_vectors_in_one_shot_and_streamed() {
        let cases: [(&[u8], &str); 4] = [
            (b"abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            (b"", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
            (
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu",
                "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
            ),
        ];
        for (message, expected) in cases {
            assert_eq!(Sha256Digest::hash_bytes(message).to_hex(), expected);
        }
        // 55, 56 and 64 bytes exercise the one- and two-block padding paths.
        let a64 = "a".repeat(64);
        assert_eq!(
            Sha256Digest::hash_bytes(a64.as_bytes()).to_hex(),
            "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb"
        );
        assert_ne!(Sha256Digest::hash_bytes(&[b'a'; 55]), Sha256Digest::hash_bytes(&[b'a'; 56]));
        let million = vec![b'a'; 1_000_000];
        assert_eq!(
            Sha256Digest::hash_bytes(&million).to_hex(),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
        let mut streamed = Sha256Hasher::new();
        for piece in million.chunks(997) {
            streamed.update(piece);
        }
        assert_eq!(streamed.finalize(), Sha256Digest::hash_bytes(&million));
        for split in [0, 1, 55, 56, 63, 64, 65, 127] {
            let message = vec![b'q'; 130];
            let mut hasher = Sha256Hasher::new();
            hasher.update(&message[..split]);
            hasher.update(&message[split..]);
            assert_eq!(hasher.finalize(), Sha256Digest::hash_bytes(&message), "split at {split}");
        }
        assert_eq!(
            RevisionToken::of_bytes(b"abc").encode(),
            "s1:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn revision_token_is_opaque_s1_form() {
        let token = RevisionToken::parse(&format!("s1:{HEX64}")).unwrap();
        assert_eq!(token.encode(), format!("s1:{HEX64}"));
        assert!(RevisionToken::parse(HEX64).is_err());
        assert!(RevisionToken::parse("s2:abc").is_err());
        let back: RevisionToken = serde_json::from_str(&serde_json::to_string(&token).unwrap()).unwrap();
        assert_eq!(back, token);
    }

    #[test]
    fn redacted_never_prints_its_value() {
        let secret = Redacted::new(String::from("sk-live-very-secret"));
        assert_eq!(format!("{secret:?}"), "[REDACTED]");
        assert_eq!(format!("{secret}"), "[REDACTED]");
        assert_eq!(secret.expose_secret(), "sk-live-very-secret");
        #[derive(Debug)]
        struct Holder {
            #[allow(dead_code)]
            api_key: Redacted<String>,
        }
        let shown = format!("{:?}", Holder { api_key: secret.clone() });
        assert!(!shown.contains("sk-live"), "{shown}");
        assert_eq!(serde_json::to_string(&secret).unwrap(), "\"sk-live-very-secret\"");
    }

    #[test]
    fn money_uses_integer_minor_units_and_refuses_mixed_currency() {
        let usd = CurrencyCode::parse("USD").unwrap();
        let cny = CurrencyCode::parse("CNY").unwrap();
        assert!(CurrencyCode::parse("usd").is_err());
        let total = MoneyMinor::new(150, usd).checked_add(MoneyMinor::new(25, usd)).unwrap();
        assert_eq!(total.amount_minor, 175);
        assert_eq!(MoneyMinor::new(1, usd).checked_add(MoneyMinor::new(1, cny)), Err(PrimitiveError::CurrencyMismatch));
        assert_eq!(
            MoneyMinor::new(i64::MAX, usd).checked_add(MoneyMinor::new(1, usd)),
            Err(PrimitiveError::AmountOverflow)
        );
        assert_eq!(serde_json::to_string(&total).unwrap(), r#"{"amountMinor":175,"currency":"USD"}"#);
    }

    #[test]
    fn epoch_fence_admits_only_the_same_identity() {
        let current = EpochFence {
            account_epoch: AccountEpoch::new(2),
            engine_generation: EngineGeneration::new(5),
            workspace_id: None,
        };
        let stale = EpochFence { account_epoch: AccountEpoch::new(1), ..current.clone() };
        assert!(current.admits(&current));
        assert!(!stale.admits(&current));
    }

    #[test]
    fn mutation_failure_keeps_definite_and_ambiguous_apart() {
        let definite: MutationFailure<&str> = MutationFailure::definite("conflict");
        let ambiguous: MutationFailure<&str> =
            MutationFailure::Ambiguous { correlation_id: String::from("msg_1"), cause: AmbiguousCause::Timeout };
        assert!(!definite.is_ambiguous());
        assert!(ambiguous.is_ambiguous());
        assert_eq!(
            serde_json::to_string(&ambiguous).unwrap(),
            r#"{"kind":"ambiguous","correlationId":"msg_1","cause":"timeout"}"#
        );
    }
}
