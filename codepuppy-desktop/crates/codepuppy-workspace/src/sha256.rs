//! Project identities and memory revisions over the shared contract SHA-256.

use codepuppy_contracts::primitives::{RevisionToken, Sha256Digest};

/// SHA-256 of `message`.
pub fn sha256(message: &[u8]) -> Sha256Digest {
    Sha256Digest::hash_bytes(message)
}

/// Opaque `s1:` revision token over `bytes`.
pub fn revision_of(bytes: &[u8]) -> RevisionToken {
    RevisionToken::of_bytes(bytes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn identities_and_revisions_use_the_shared_digest() {
        assert_eq!(sha256(b"abc").to_hex(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(revision_of(b"abc").encode(), "s1:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
