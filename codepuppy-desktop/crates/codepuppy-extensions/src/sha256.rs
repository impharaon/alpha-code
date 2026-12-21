//! Package content digests and catalog pin checks over the shared contract SHA-256, plus the
//! strict lowercase hex decoding catalog pins use.

use codepuppy_contracts::primitives::Sha256Digest;

/// SHA-256 of `message`.
pub fn sha256(message: &[u8]) -> Sha256Digest {
    Sha256Digest::hash_bytes(message)
}

/// Decodes lowercase hexadecimal; `None` for odd length or any other character.
pub fn decode_lower_hex(text: &str) -> Option<Vec<u8>> {
    fn nibble(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        }
    }
    let (pairs, rest) = text.as_bytes().as_chunks::<2>();
    if !rest.is_empty() {
        return None;
    }
    pairs.iter().map(|[high, low]| Some((nibble(*high)? << 4) | nibble(*low)?)).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_nist_vectors() {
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
        let a64 = "a".repeat(64);
        assert_eq!(sha256(a64.as_bytes()).to_hex(), "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb");
    }

    #[test]
    fn hex_decoding_is_strict_lowercase() {
        assert_eq!(decode_lower_hex("00ff10"), Some(vec![0x00, 0xff, 0x10]));
        assert_eq!(decode_lower_hex(""), Some(vec![]));
        assert_eq!(decode_lower_hex("0"), None);
        assert_eq!(decode_lower_hex("FF"), None);
        assert_eq!(decode_lower_hex("zz"), None);
    }
}
