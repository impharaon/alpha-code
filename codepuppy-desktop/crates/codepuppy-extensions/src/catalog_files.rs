//! What is fetched of the published catalog and of a package in it: which files, in which order, how large each may be
//! and how long it may take (`packages/ui-mac/src/main/catalog-channels.ts`, `package-asset-fetch`). Whoever has the
//! network fetches them one by one as they are asked for here, and what is not what was published goes no further.

use std::time::Duration;

use codepuppy_contracts::entities::ReleaseChannel;
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::Sha256Digest;

use crate::archive::{ArchiveRefusal, read_package_archive};
use crate::catalog::CatalogPackage;
use crate::catalog_trust::{
    CatalogCandidate, CatalogTrustError, CatalogTrustState, SignatureVerifierPort, SignedDocument,
};
use crate::to_install::Files;

/// How long one signed document may take, and how large each kind of them may be.
const DOCUMENT_TIMEOUT: Duration = Duration::from_secs(8);
const DOCUMENT_CAP: usize = 512 * 1024;
const SIGNATURE_CAP: usize = 8 * 1024;
const CATALOG_CAP: usize = 2 * 1024 * 1024;

/// Fetches what is at an address, which may take so long and have so many bytes.
pub type Download<'a, E> = dyn Fn(&str, Duration, usize) -> Result<Vec<u8>, E> + 'a;

/// Why what came is not what was published.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotPublished {
    WrongSize,
    WrongContent,
    Untrusted(CatalogTrustError),
    Archive(ArchiveRefusal),
}

fn document<E: From<NotPublished>>(
    [url, signature]: [&str; 2],
    cap: usize,
    download: &Download<'_, E>,
) -> Result<SignedDocument, E> {
    let body = download(url, DOCUMENT_TIMEOUT, cap)?;
    let signature = String::from_utf8(download(signature, DOCUMENT_TIMEOUT, SIGNATURE_CAP)?).unwrap_or_default();
    // A signature that is not one can never verify: name it as what it is.
    SignedDocument::published(body, &signature).ok_or_else(|| NotPublished::WrongContent.into())
}

impl CatalogTrustState {
    /// Fetches one coherent publication of the catalog below `base`. The payload is asked for only at the address the
    /// verified channel document names.
    pub fn publication<E: From<NotPublished>>(
        &self,
        base: &str,
        clock: &dyn ClockPort,
        verifier: &dyn SignatureVerifierPort,
        download: &Download<'_, E>,
    ) -> Result<CatalogCandidate, E> {
        let channel = |name: &str| {
            let url = format!("{base}/channels/{name}.json");
            document([&url, &format!("{url}.sig")], DOCUMENT_CAP, download)
        };
        let mut candidate = CatalogCandidate {
            channel: ReleaseChannel::Stable,
            trust: Some(channel("trust")?),
            snapshot: channel("snapshot")?,
            advisories: channel("advisories")?,
            metadata: channel("stable")?,
            payload: SignedDocument { body: Vec::new(), signature_hex: String::new() },
        };
        let target = self.target(&candidate, clock, verifier).map_err(NotPublished::Untrusted)?;
        candidate.payload = document([&target.url, &target.sig_url], CATALOG_CAP, download)?;
        Ok(candidate)
    }
}

impl CatalogPackage {
    /// Fetches the ZIP the signed catalog names and reads exactly the files its definition lists.
    pub fn files<E: From<NotPublished>>(&self, download: &Download<'_, E>) -> Result<Files, E> {
        let Some(payload) = &self.payload else { return Ok(Files::new()) };
        // 64 KiB a second, between half a minute and five.
        let timeout = Duration::from_secs((payload.bytes / (64 * 1024)).clamp(30, 300));
        let size = usize::try_from(payload.bytes).map_err(|_| NotPublished::WrongSize)?;
        let zip = download(&payload.url, timeout, size)?;
        if zip.len() != size {
            return Err(NotPublished::WrongSize.into());
        }
        if Sha256Digest::hash_bytes(&zip) != payload.sha256 {
            return Err(NotPublished::WrongContent.into());
        }
        Ok(read_package_archive(&zip, &self.definition.tree).map_err(NotPublished::Archive)?)
    }
}
