//! The account domain's needs from the outside world for the browser sign-in (PKCE, ADR-017):
//! a gateway that opens the authorize page, exchanges the code and renews what it was given, and
//! the encoding the challenge and nonce use. `codepuppy-platform` implements the gateway; the composition root
//! injects it. The domain defines its purpose and its errors.

use codepuppy_contracts::primitives::{Redacted, Sha256Digest, UtcTimestamp};

use crate::environments::Edition;
use crate::service::{PkceExchange, RenewalOutcome, SignInGrant};

/// Length of the random PKCE verifier before encoding (43 base64url characters).
pub const VERIFIER_BYTES: usize = 32;
/// Length of the random `state` nonce before encoding.
pub const NONCE_BYTES: usize = 16;

/// Why the sign-in network seam refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum GatewayError {
    #[error("this build has no sign-in network connection")]
    Unavailable,
    #[error("the browser could not be opened")]
    BrowserFailed,
    #[error("the issuer refused the code")]
    Refused,
    #[error("the issuer could not be reached")]
    Unreachable,
}

/// The website session the wallet page is opened with: the `alpha_session` cookie of
/// `POST /api/auth/desktop-session`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalletSession {
    pub ticket: Redacted<String>,
    pub expires_at: UtcTimestamp,
}

/// The network half of the account: open the authorize page, exchange the code, renew later.
pub trait AccountGateway: Send + Sync {
    /// Opens the authorize page of `edition` for the pending sign-in.
    fn open_authorize(&self, edition: Edition, state_nonce: &str, code_challenge: &str) -> Result<(), GatewayError>;
    /// Exchanges a consumed callback for the account's credentials.
    fn exchange(&self, exchange: &PkceExchange) -> Result<SignInGrant, GatewayError>;
    /// Asks the issuer once for new credentials. `Err` means it was not asked. Called by
    /// [`crate::AccountService::renew`] alone, which makes sure that one refresh credential is
    /// never spent twice at the same time.
    fn refresh(&self, _refresh_token: &Redacted<String>) -> Result<RenewalOutcome, GatewayError> {
        Err(GatewayError::Unavailable)
    }
    /// Exchanges the sign-in for a website session of the same account.
    fn wallet_session(&self, _refresh_token: &Redacted<String>) -> Result<WalletSession, GatewayError> {
        Err(GatewayError::Unavailable)
    }
}

/// A build without the sign-in network connection: every sign-in is refused by name.
#[derive(Clone, Copy, Debug, Default)]
pub struct UnavailableAccountGateway;

impl AccountGateway for UnavailableAccountGateway {
    fn open_authorize(&self, _edition: Edition, _state_nonce: &str, _code_challenge: &str) -> Result<(), GatewayError> {
        Err(GatewayError::Unavailable)
    }

    fn exchange(&self, _exchange: &PkceExchange) -> Result<SignInGrant, GatewayError> {
        Err(GatewayError::Unavailable)
    }
}

const BASE64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Unpadded base64url (RFC 4648 §5), the alphabet PKCE uses.
pub fn base64url(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk.first().copied().unwrap_or(0);
        let second = chunk.get(1).copied().unwrap_or(0);
        let third = chunk.get(2).copied().unwrap_or(0);
        let word = (u32::from(first) << 16) | (u32::from(second) << 8) | u32::from(third);
        for index in 0..=chunk.len() {
            let shift = 18 - 6 * index;
            let sextet = usize::try_from((word >> shift) & 63).unwrap_or(0);
            if let Some(symbol) = BASE64URL.get(sextet) {
                out.push(char::from(*symbol));
            }
        }
    }
    out
}

/// The S256 code challenge of `verifier` (RFC 7636 §4.2).
pub fn code_challenge(verifier: &str) -> String {
    base64url(Sha256Digest::hash_bytes(verifier.as_bytes()).as_bytes())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_the_rfc_7636_example() {
        // RFC 7636 appendix B.
        assert_eq!(
            code_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(base64url(b"f"), "Zg");
        assert_eq!(base64url(b"fo"), "Zm8");
        assert_eq!(base64url(b"foo"), "Zm9v");
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
        assert_eq!(base64url(&[0u8; VERIFIER_BYTES]).len(), 43, "a verifier encodes to 43 characters");
    }

    #[test]
    fn a_build_without_the_network_seam_refuses_every_sign_in_by_name() {
        let gateway = UnavailableAccountGateway;
        assert_eq!(gateway.open_authorize(Edition::Intl, "nonce", "challenge"), Err(GatewayError::Unavailable));
    }
}
