//! Byte-level primitives the platform adapters share: SHA-256 (from the contracts), constant-time
//! comparison, RFC 4648 base64 decoding and the operating system's secret source.
//! No product rule lives here.

use std::io;

use codepuppy_contracts::primitives::{Redacted, Sha256Digest};

/// Incremental SHA-256 for streamed artifacts (the shared contract routine).
pub use codepuppy_contracts::primitives::Sha256Hasher as Sha256;

/// SHA-256 of `message`.
pub fn sha256(message: &[u8]) -> Sha256Digest {
    Sha256Digest::hash_bytes(message)
}

/// Compares two byte strings without an early exit on the first differing byte. Only the
/// lengths, which are public for fixed-size tokens, influence the running time.
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut difference = u8::from(left.len() != right.len());
    let length = left.len().max(right.len());
    for index in 0..length {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        difference |= a ^ b;
    }
    difference == 0
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// Decodes canonical, padded RFC 4648 base64 (standard alphabet). Anything else is `None`.
pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let raw = text.as_bytes();
    if raw.is_empty() || !raw.len().is_multiple_of(4) {
        return None;
    }
    let padding = raw.iter().rev().take_while(|byte| **byte == b'=').count();
    if padding > 2 {
        return None;
    }
    let body = raw.get(..raw.len() - padding)?;
    let mut out = Vec::with_capacity(raw.len() / 4 * 3);
    let mut accumulator: u32 = 0;
    let mut bits = 0u32;
    for byte in body {
        accumulator = (accumulator << 6) | u32::from(base64_value(*byte)?);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(u8::try_from((accumulator >> bits) & 0xff).ok()?);
        }
    }
    // Canonical form: the unused low bits of the last character are zero.
    if accumulator & ((1 << bits) - 1) != 0 {
        return None;
    }
    Some(out)
}

/// Source of unpredictable bytes for bearer tokens. Injected so tests stay deterministic.
pub trait SecretSource: Send + Sync {
    fn fill(&self, out: &mut [u8]) -> io::Result<()>;
}

/// The operating system's random source: `/dev/urandom` on Unix; elsewhere SipHash keyed by
/// the standard library's per-process OS-random hash keys over a counter.
#[derive(Debug, Default)]
pub struct OsSecretSource;

impl SecretSource for OsSecretSource {
    fn fill(&self, out: &mut [u8]) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::io::Read;
            std::fs::File::open("/dev/urandom")?.read_exact(out)
        }
        #[cfg(not(unix))]
        {
            use std::hash::{BuildHasher, Hasher};
            use std::sync::atomic::{AtomicU64, Ordering};
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            for chunk in out.chunks_mut(8) {
                let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
                hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
                hasher.write_u128(
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |elapsed| elapsed.as_nanos()),
                );
                let word = hasher.finish().to_le_bytes();
                for (slot, byte) in chunk.iter_mut().zip(word) {
                    *slot = byte;
                }
            }
            Ok(())
        }
    }
}

/// A fresh 32-byte token as 64 lowercase hex characters.
pub fn mint_token(source: &dyn SecretSource) -> io::Result<Redacted<String>> {
    let mut bytes = [0u8; 32];
    source.fill(&mut bytes)?;
    Ok(Redacted::new(Sha256Digest::from_bytes(bytes).to_hex()))
}

#[cfg(test)]
pub(crate) fn encode_base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk.first().copied().unwrap_or(0),
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for (index, shift) in [18u32, 12, 6, 0].into_iter().enumerate() {
            if index <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_the_nist_vectors_in_one_shot_and_streamed() {
        let cases: [(&[u8], &str); 3] = [
            (b"abc", "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"),
            (b"", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"),
            (
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
            ),
        ];
        for (message, expected) in cases {
            assert_eq!(sha256(message).to_hex(), expected);
        }
        let million = vec![b'a'; 1_000_000];
        let mut streamed = Sha256::new();
        for piece in million.chunks(997) {
            streamed.update(piece);
        }
        assert_eq!(streamed.finalize().to_hex(), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
        for split in [0, 1, 55, 56, 63, 64, 65, 127] {
            let message = vec![b'q'; 130];
            let mut hasher = Sha256::new();
            hasher.update(&message[..split]);
            hasher.update(&message[split..]);
            assert_eq!(hasher.finalize(), sha256(&message), "split at {split}");
        }
    }

    #[test]
    fn constant_time_eq_compares_every_byte_and_the_length() {
        assert!(constant_time_eq(b"abcd", b"abcd"));
        assert!(!constant_time_eq(b"abcd", b"abce"));
        assert!(!constant_time_eq(b"abcd", b"abc"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn base64_round_trips_and_rejects_non_canonical_input() {
        for sample in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar", &[0xff, 0x00, 0x7f]] {
            let text = encode_base64(sample);
            if sample.is_empty() {
                assert_eq!(decode_base64(&text), None);
            } else {
                assert_eq!(decode_base64(&text).unwrap(), sample);
            }
        }
        assert_eq!(decode_base64("Zm9vYmFy").unwrap(), b"foobar");
        assert_eq!(decode_base64("Zm9vYg==").unwrap(), b"foob");
        assert_eq!(decode_base64("Zm9vYh=="), None, "non-zero trailing bits");
        assert_eq!(decode_base64("Zm9vY"), None);
        assert_eq!(decode_base64("Zm9v===="), None);
        assert_eq!(decode_base64("Zm9-YmFy"), None);
    }

    #[test]
    fn minted_tokens_are_64_hex_characters_and_differ() {
        let first = mint_token(&OsSecretSource).unwrap();
        let second = mint_token(&OsSecretSource).unwrap();
        assert_eq!(first.expose_secret().len(), 64);
        assert!(first.expose_secret().bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(first.expose_secret(), second.expose_secret());
        assert_eq!(format!("{first:?}"), "[REDACTED]");
    }
}
