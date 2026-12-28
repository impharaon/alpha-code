//! What the platform offered an account, as the data root keeps it for the next start.

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::catalog_wire::{PlatformCatalogV4, decode_model_catalog_v4};

/// The file: the catalog as the platform sent it, and whose it is. `catalog` is `null` while none came for `account`.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeptOfferV1<'a> {
    account: Option<String>,
    #[serde(borrow)]
    catalog: Option<&'a RawValue>,
}

/// A list of the platform and the account it was sent for, by [`crate::AccountFacts::account`]. Who else may see it is
/// decided here and in [`crate::ModelsService`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptOffer {
    pub(crate) account: Option<String>,
    pub(crate) catalog: PlatformCatalogV4,
}

impl KeptOffer {
    /// The file that keeps `catalog`, as it was sent, for `account`; `None` when that is no JSON.
    pub fn file(account: Option<&str>, catalog: Option<&[u8]>) -> Option<Vec<u8>> {
        let catalog = catalog.map(serde_json::from_slice).transpose().ok()?;
        serde_json::to_vec(&KeptOfferV1 { account: account.map(str::to_owned), catalog }).ok()
    }

    /// Reads such a file. `None` for any other, for one without a catalog and for a catalog this build does not read.
    pub fn read(file: &[u8]) -> Option<Self> {
        let KeptOfferV1 { account, catalog } = serde_json::from_slice(file).ok()?;
        Some(Self { account, catalog: decode_model_catalog_v4(catalog?.get()).ok()? })
    }

    /// What of it `account` works with: its own list and no other. While nobody is signed in it is the last one.
    pub fn seen_by(self, account: Option<&str>) -> Option<PlatformCatalogV4> {
        (account.is_none() || account == self.account.as_deref()).then_some(self.catalog)
    }
}
