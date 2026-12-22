//! One ed25519 primitive for both trust chains. The release manifest names keys by SPKI DER
//! ([`ManifestSignatureVerifier`]); the extension catalog names them by their raw 32-byte key in
//! lowercase hex ([`SignatureVerifierPort`]). [`CatalogSignatureVerifier`] adapts the catalog's
//! encoding to the injected primitive, so the composition root supplies the primitive once.

use std::fmt;
use std::sync::Arc;

use codepuppy_extensions::catalog_trust::SignatureVerifierPort;

use crate::crypto::decode_hex;
use crate::release_manifest::ManifestSignatureVerifier;

/// Bytes of a raw ed25519 public key.
pub const ED25519_PUBLIC_KEY_BYTES: usize = 32;
/// Bytes of an ed25519 signature.
pub const ED25519_SIGNATURE_BYTES: usize = 64;
/// The DER prefix of an ed25519 `SubjectPublicKeyInfo` (RFC 8410 §4): the algorithm identifier
/// `1.3.101.112` and the bit-string header of the 32-byte key.
const ED25519_SPKI_PREFIX: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

/// The SPKI DER encoding of a raw ed25519 public key.
pub fn ed25519_spki_der(raw: &[u8; ED25519_PUBLIC_KEY_BYTES]) -> Vec<u8> {
    let mut der = Vec::with_capacity(ED25519_SPKI_PREFIX.len() + raw.len());
    der.extend_from_slice(&ED25519_SPKI_PREFIX);
    der.extend_from_slice(raw);
    der
}

/// The key an SPKI DER encoding holds; `None` for one of another algorithm or shape.
pub(crate) fn raw_ed25519_key(spki_der: &[u8]) -> Option<[u8; ED25519_PUBLIC_KEY_BYTES]> {
    spki_der.strip_prefix(&ED25519_SPKI_PREFIX)?.try_into().ok()
}

/// The extension catalog's verifier over the release manifest's ed25519 primitive.
pub struct CatalogSignatureVerifier {
    primitive: Arc<dyn ManifestSignatureVerifier>,
}

impl fmt::Debug for CatalogSignatureVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogSignatureVerifier").finish_non_exhaustive()
    }
}

impl CatalogSignatureVerifier {
    pub fn new(primitive: Arc<dyn ManifestSignatureVerifier>) -> Self {
        Self { primitive }
    }
}

impl SignatureVerifierPort for CatalogSignatureVerifier {
    /// False for anything but a 64-character lowercase hex key and a 128-character lowercase hex
    /// signature; the primitive decides the rest.
    fn verify_ed25519(&self, public_key_hex: &str, message: &[u8], signature_hex: &str) -> bool {
        let lowercase = |text: &str| !text.bytes().any(|byte| byte.is_ascii_uppercase());
        if !lowercase(public_key_hex) || !lowercase(signature_hex) {
            return false;
        }
        let Some(key) =
            decode_hex(public_key_hex).and_then(|bytes| <[u8; ED25519_PUBLIC_KEY_BYTES]>::try_from(bytes).ok())
        else {
            return false;
        };
        let Some(signature) = decode_hex(signature_hex).filter(|bytes| bytes.len() == ED25519_SIGNATURE_BYTES) else {
            return false;
        };
        self.primitive.verify_ed25519(&ed25519_spki_der(&key), message, &signature)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::crypto::encode_hex;

    /// One question to the primitive: SPKI key, message, signature.
    type Call = (Vec<u8>, Vec<u8>, Vec<u8>);

    /// Records what the primitive was asked and accepts one exact message.
    #[derive(Default)]
    struct Primitive {
        calls: Mutex<Vec<Call>>,
    }

    impl ManifestSignatureVerifier for Primitive {
        fn verify_ed25519(&self, public_key_spki_der: &[u8], message: &[u8], signature: &[u8]) -> bool {
            self.calls.lock().unwrap().push((public_key_spki_der.to_vec(), message.to_vec(), signature.to_vec()));
            message == b"catalog"
        }
    }

    #[test]
    fn the_catalog_key_reaches_the_primitive_as_rfc_8410_spki() {
        let primitive = Arc::new(Primitive::default());
        let verifier = CatalogSignatureVerifier::new(primitive.clone());
        let key = [7u8; 32];
        let signature = [9u8; 64];
        assert!(verifier.verify_ed25519(&encode_hex(&key), b"catalog", &encode_hex(&signature)));
        assert!(!verifier.verify_ed25519(&encode_hex(&key), b"tampered", &encode_hex(&signature)));
        let calls = primitive.calls.lock().unwrap();
        let (spki, message, sent_signature) = &calls[0];
        assert_eq!(spki.len(), 44, "the 44-byte ed25519 SPKI");
        assert_eq!(&spki[..12], &ED25519_SPKI_PREFIX);
        assert_eq!(&spki[12..], &key);
        assert_eq!((message.as_slice(), sent_signature.as_slice()), (&b"catalog"[..], &signature[..]));
    }

    #[test]
    fn malformed_keys_and_signatures_never_reach_the_primitive() {
        let primitive = Arc::new(Primitive::default());
        let verifier = CatalogSignatureVerifier::new(primitive.clone());
        // Letters in both, so the uppercase case differs from the accepted one.
        let key = encode_hex(&[0xab; 32]);
        let signature = encode_hex(&[0xcd; 64]);
        for (key, signature) in [
            (&key[..62], signature.as_str()),
            (key.as_str(), &signature[..126]),
            (&key.to_uppercase(), signature.as_str()),
            (key.as_str(), &signature.to_uppercase()),
            ("zz", signature.as_str()),
            (key.as_str(), "not hex"),
        ] {
            assert!(!verifier.verify_ed25519(key, b"catalog", signature));
        }
        assert!(primitive.calls.lock().unwrap().is_empty());
    }
}
