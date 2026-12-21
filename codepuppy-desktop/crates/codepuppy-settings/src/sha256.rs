//! Opaque settings revision tokens over the shared contract SHA-256.

use codepuppy_contracts::primitives::RevisionToken;

/// Opaque `s1:` revision token over `bytes`.
pub fn revision_of(bytes: &[u8]) -> RevisionToken {
    RevisionToken::of_bytes(bytes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn revision_tokens_use_the_s1_form() {
        assert_eq!(revision_of(b"abc").encode(), "s1:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
