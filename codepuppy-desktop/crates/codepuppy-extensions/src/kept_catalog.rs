//! The publication that is there without the network: the one the app came with, and the one it kept of its last
//! refresh. Both are one JSON document with every signed document as it was published, so both are verified
//! again whenever they are taken up ([`CatalogTrustState::restore`](crate::catalog_trust::CatalogTrustState::restore)).

use codepuppy_contracts::entities::ReleaseChannel;
use serde::{Deserialize, Serialize};

use crate::catalog_trust::{CatalogCandidate, SignedDocument};
use crate::encoding::encode_base64;
use crate::sha256::decode_lower_hex;

/// The form of the file. One of another form is not read.
const STATE_VERSION: u32 = 2;

/// A document with its published signature, base64.
#[derive(Deserialize, Serialize)]
struct SignedWire {
    body: String,
    sig: String,
}

#[derive(Deserialize, Serialize)]
struct ChannelWire {
    doc: SignedWire,
    payload: SignedWire,
    snapshot: SignedWire,
}

#[derive(Deserialize, Serialize)]
struct ChannelsWire {
    stable: ChannelWire,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct KeptWire {
    state_version: u32,
    trust: SignedWire,
    #[serde(skip_serializing_if = "Option::is_none")]
    trust_anchor: Option<SignedWire>,
    advisories: SignedWire,
    channels: ChannelsWire,
}

impl SignedWire {
    fn signed(self) -> Option<SignedDocument> {
        SignedDocument::published(self.body.into_bytes(), &self.sig)
    }

    fn of(signed: &SignedDocument) -> Option<Self> {
        let sig = encode_base64(&decode_lower_hex(&signed.signature_hex)?);
        Some(Self { body: String::from_utf8(signed.body.clone()).ok()?, sig })
    }
}

/// A publication that was kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptCatalog {
    pub publication: CatalogCandidate,
    /// The last trust document the app's own key signed: it names the key that signed a later one.
    pub anchor: Option<SignedDocument>,
}

/// Reads a kept publication. `None` for a file that is none; whether it holds is for its signatures to say.
pub fn read(file: &[u8]) -> Option<KeptCatalog> {
    let KeptWire { state_version, trust, trust_anchor, advisories, channels } = serde_json::from_slice(file).ok()?;
    let ChannelWire { doc, payload, snapshot } = channels.stable;
    if state_version != STATE_VERSION {
        return None;
    }
    let publication = CatalogCandidate {
        channel: ReleaseChannel::Stable,
        trust: Some(trust.signed()?),
        snapshot: snapshot.signed()?,
        advisories: advisories.signed()?,
        metadata: doc.signed()?,
        payload: payload.signed()?,
    };
    Some(KeptCatalog { publication, anchor: trust_anchor.and_then(SignedWire::signed) })
}

/// The file that keeps `publication` with the `anchor` its trust hangs on; `None` for one without the trust
/// document it was verified against.
pub fn write(publication: &CatalogCandidate, anchor: Option<&SignedDocument>) -> Option<Vec<u8>> {
    let kept = KeptWire {
        state_version: STATE_VERSION,
        trust: SignedWire::of(publication.trust.as_ref()?)?,
        trust_anchor: anchor.and_then(SignedWire::of),
        advisories: SignedWire::of(&publication.advisories)?,
        channels: ChannelsWire {
            stable: ChannelWire {
                doc: SignedWire::of(&publication.metadata)?,
                payload: SignedWire::of(&publication.payload)?,
                snapshot: SignedWire::of(&publication.snapshot)?,
            },
        },
    };
    serde_json::to_vec(&kept).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The publication the released client ships.
    const SHIPPED: &[u8] = include_bytes!("../../../tests/samples/catalog-v2/snapshot.json");

    #[test]
    fn a_publication_is_kept_byte_for_byte() {
        let mut shipped = read(SHIPPED).unwrap();
        for anchor in [None, shipped.publication.trust.clone()] {
            shipped.anchor = anchor;
            let file = write(&shipped.publication, shipped.anchor.as_ref()).unwrap();
            assert_eq!(read(&file).as_ref(), Some(&shipped));
        }
    }

    #[test]
    fn what_is_no_kept_publication_is_not_read() {
        let mut other: serde_json::Value = serde_json::from_slice(SHIPPED).unwrap();
        other["stateVersion"] = 3.into();
        for file in [b"".as_slice(), b"{}", other.to_string().as_bytes()] {
            assert_eq!(read(file), None);
        }
    }
}
