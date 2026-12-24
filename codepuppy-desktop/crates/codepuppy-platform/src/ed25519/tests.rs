use std::sync::Arc;

use codepuppy_extensions::catalog_trust::{BUILTIN_CATALOG_KEY, SignatureVerifierPort};
use serde_json::Value;

use super::*;
use crate::crypto::{decode_base64, decode_hex, encode_hex};
use crate::signature::{CatalogSignatureVerifier, ed25519_spki_der};

/// RFC 8032 §7.1, TEST 1 to TEST 3: public key, message, signature.
const RFC_8032: [(&str, &str, &str); 3] = [
    (
        "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
        "",
        "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
    ),
    (
        "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
        "72",
        "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
    ),
    (
        "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
        "af82",
        "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
    ),
];

/// The key whose secret scalar is one, in its SPKI encoding, and its signature of `message`: what a test
/// signs itself. The commitment is the base point as well, so the response is the challenge and one more.
pub(crate) fn signed_by_the_key_of_one(message: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let point = BASE.encode();
    let mut response = Scalar::reduce(&sha512(&[&point, &point, message]));
    let mut carry = true;
    for word in &mut response.0 {
        (*word, carry) = word.overflowing_add(u64::from(carry));
    }
    let response = response.0.iter().flat_map(|word| word.to_le_bytes());
    (ed25519_spki_der(&point), point.iter().copied().chain(response).collect())
}

fn verify(key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    Ed25519Verifier.verify_ed25519(&ed25519_spki_der(key.try_into().unwrap()), message, signature)
}

#[test]
fn the_digest_is_sha_512() {
    // FIPS 180-4 examples of one block and of two.
    let digest = |message: &[u8]| encode_hex(&sha512(&[message]));
    assert_eq!(
        digest(b"abc"),
        "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
    );
    let two_blocks = b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
    assert_eq!(
        digest(two_blocks),
        "8e959b75dae313da8cf4f72814fc143f8f7779c6eb9f7fa17299aeadb6889018501d289e4900f7e4331b99dec4b5433ac7d329eeb6dd26545e96e55b874be909"
    );
    assert_eq!(sha512(&[b"ab", b"", b"c"]), sha512(&[b"abc"]));
}

#[test]
fn the_vectors_of_the_rfc_verify_and_every_changed_bit_is_refused() {
    for (key, message, signature) in RFC_8032 {
        let [key, message, signature] = [key, message, signature].map(|text| decode_hex(text).unwrap());
        assert!(verify(&key, &message, &signature));
        assert!(!verify(&key, &[message.as_slice(), b"x"].concat(), &signature));
        for bit in (0..512).step_by(37) {
            let mut changed = signature.clone();
            changed[bit / 8] ^= 1 << (bit % 8);
            assert!(!verify(&key, &message, &changed), "signature bit {bit}");
        }
        for bit in (0..256).step_by(29) {
            let mut changed = key.clone();
            changed[bit / 8] ^= 1 << (bit % 8);
            assert!(!verify(&changed, &message, &signature), "key bit {bit}");
        }
        assert!(!verify(&key, &message, &signature[..63]));
        let spki = ed25519_spki_der(key.as_slice().try_into().unwrap());
        assert!(!Ed25519Verifier.verify_ed25519(&key, &message, &signature), "a key without its algorithm");
        assert!(!Ed25519Verifier.verify_ed25519(&spki[..43], &message, &signature));
    }
}

/// The same signature with the order added to its scalar, and the keys and points that have a second
/// or no encoding (RFC 8032 §5.1.3 and §5.1.7).
#[test]
fn a_second_encoding_of_the_same_signature_or_key_is_refused() {
    let [key, message, signature] = [RFC_8032[1].0, RFC_8032[1].1, RFC_8032[1].2].map(|text| decode_hex(text).unwrap());
    let mut malleable = signature.clone();
    let mut carry = 0;
    let order = ORDER.0.iter().flat_map(|word| word.to_le_bytes());
    for (byte, added) in malleable[32..].iter_mut().zip(order) {
        carry += u16::from(*byte) + u16::from(added);
        (*byte, carry) = (carry.to_le_bytes()[0], carry >> 8);
    }
    assert_eq!(carry, 0, "it still fits its 32 bytes");
    assert!(!verify(&key, &message, &malleable));

    let encoded = |first: u8, middle: u8, last: u8| {
        let mut bytes = [middle; 32];
        (bytes[0], bytes[31]) = (first, last);
        bytes
    };
    assert!(Point::decode(&encoded(1, 0, 0)).is_some(), "the identity, y = 1");
    assert!(Point::decode(&encoded(1, 0, 0x80)).is_none(), "zero has no odd root");
    assert!(Point::decode(&encoded(0xee, 0xff, 0x7f)).is_none(), "y = p + 1 is 1 written twice");
    assert!(Point::decode(&encoded(2, 0, 0)).is_none(), "no point has y = 2");
}

/// What alpha-web published for the readers of its catalog, signed with node's own ed25519
/// (`SOURCE.md` beside the files), and what the desktop ships, signed by the production key.
#[test]
fn the_published_catalog_documents_verify_under_their_keys() {
    macro_rules! published {
        ($($name:literal),+ $(,)?) => {
            [$((
                $name,
                include_str!(concat!("../../../../../packages/ui-mac/src/main/testvectors/catalog-channels/", $name)),
                include_str!(concat!("../../../../../packages/ui-mac/src/main/testvectors/catalog-channels/", $name, ".sig")),
            )),+]
        };
    }
    let vectors = published![
        "advisories.json",
        "payload.catalog.json",
        "snapshot.json",
        "stable.expired.json",
        "stable.json",
        "stable.tampered.json",
        "trust.json",
    ];
    let catalog = CatalogSignatureVerifier::new(Arc::new(Ed25519Verifier));
    let raw = |spki: &str| encode_hex(&raw_ed25519_key(&decode_base64(spki.trim()).unwrap()).unwrap());
    let signed = |key: &str, body: &str, signature: &str| {
        let signature = encode_hex(&decode_base64(signature.trim()).unwrap());
        catalog.verify_ed25519(key, body.as_bytes(), &signature)
    };
    let key =
        raw(include_str!("../../../../../packages/ui-mac/src/main/testvectors/catalog-channels/signing-key.pub.b64"));
    for (name, body, signature) in vectors {
        assert_eq!(signed(&key, body, signature), name != "stable.tampered.json", "{name}");
    }

    let bundle: Value =
        serde_json::from_str(include_str!("../../../../../packages/ui-mac/resources/catalog-v2/snapshot.json"))
            .unwrap();
    let stable = &bundle["channels"]["stable"];
    let documents = [&bundle["trust"], &bundle["advisories"], &stable["snapshot"], &stable["doc"], &stable["payload"]];
    let production = raw(BUILTIN_CATALOG_KEY);
    for document in documents {
        let (body, signature) = (document["body"].as_str().unwrap(), document["sig"].as_str().unwrap());
        assert!(signed(&production, body, signature));
        assert!(!signed(&key, body, signature), "another key vouches for nothing");
    }
}
