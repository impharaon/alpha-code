//! Account binding: projects the account domain's snapshot into the account page and the models
//! domain's facts, and carries the browser sign-in through its network seam. It decides nothing:
//! the epoch fence, the PKCE checks and the renewal coalescing belong to the account domain.

use codepuppy_account::{
    AuthState, Edition, EndpointKey, MembershipState, PkceExchange, ProcessEndpointOverrides, RouteMode, SignInGrant,
    Snapshot as AccountSnapshot,
};
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_contracts::settings::EndpointOverridesV1;
use codepuppy_models::AccountFacts;
use feature_account::{
    AccountEditionChoice, AccountMembershipBadge, AccountRouteChoice, AccountViewState, ViewProps as AccountProps,
};

/// Length of the random PKCE verifier before encoding (43 base64url characters).
pub const VERIFIER_BYTES: usize = 32;
/// Length of the random `state` nonce before encoding.
pub const NONCE_BYTES: usize = 16;
/// Characters of the nonce the account page shows so the user recognises their sign-in.
const STATE_HINT_CHARS: usize = 6;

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

/// The network half of the browser sign-in: open the authorize page, then exchange the code.
pub trait AccountGateway: Send + Sync {
    /// Opens the authorize page of `edition` for the pending sign-in.
    fn open_authorize(&self, edition: Edition, state_nonce: &str, code_challenge: &str) -> Result<(), GatewayError>;
    /// Exchanges a consumed callback for the account's credentials.
    fn exchange(&self, exchange: &PkceExchange) -> Result<SignInGrant, GatewayError>;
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

pub const fn edition_of(choice: AccountEditionChoice) -> Edition {
    match choice {
        AccountEditionChoice::Cn => Edition::Cn,
        AccountEditionChoice::Intl => Edition::Intl,
    }
}

pub const fn choice_of(edition: Edition) -> AccountEditionChoice {
    match edition {
        Edition::Cn => AccountEditionChoice::Cn,
        Edition::Intl => AccountEditionChoice::Intl,
    }
}

const fn route_choice(mode: RouteMode) -> AccountRouteChoice {
    match mode {
        RouteMode::Relay => AccountRouteChoice::PlatformRelay,
        RouteMode::Direct => AccountRouteChoice::Direct,
    }
}

const fn badge(status: MembershipState) -> AccountMembershipBadge {
    match status {
        MembershipState::Active => AccountMembershipBadge::Active,
        MembershipState::Suspended => AccountMembershipBadge::Suspended,
        MembershipState::NoPlan | MembershipState::Unverified | MembershipState::SignedOut => {
            AccountMembershipBadge::None
        }
    }
}

/// Whether any endpoint is pinned by hand in the settings document.
pub fn manual_endpoints(overrides: Option<&EndpointOverridesV1>) -> bool {
    overrides.is_some_and(|overrides| {
        [&overrides.web, &overrides.platform, &overrides.account, &overrides.cloud, &overrides.mcp]
            .into_iter()
            .any(Option::is_some)
    })
}

/// Account page props from the published snapshot, the region the next sign-in uses, the route
/// the resolver selected and the short code of a pending sign-in.
pub fn props(
    snapshot: &AccountSnapshot,
    edition: AccountEditionChoice,
    route: Option<RouteMode>,
    state_hint: Option<&str>,
    manual: bool,
) -> AccountProps {
    let state = match (&snapshot.summary, snapshot.sign_in_pending) {
        (Some(summary), _) => AccountViewState::SignedIn {
            account_id: summary.account_id.clone(),
            epoch: snapshot.epoch,
            display_name: summary.display_name.clone(),
            masked_contact: summary.masked_phone_or_email.clone(),
            edition_label: choice_of(summary.edition),
            route_mode: route_choice(route.unwrap_or(RouteMode::Direct)),
            membership: badge(summary.status),
            balance: summary.credit_balance,
            reauth_required: snapshot.auth_state == AuthState::ReauthRequired,
        },
        (None, true) => AccountViewState::SigningInPkce {
            state_hint: state_hint.map(|nonce| nonce.chars().take(STATE_HINT_CHARS).collect()).unwrap_or_default(),
        },
        (None, false) => AccountViewState::SignedOut,
    };
    AccountProps { state, edition, manual_endpoints: manual }
}

/// The facts the models domain decides availability with. Like the desktop baseline, a
/// signed-in account can pay when its plan is active or its balance is not negative; a
/// signed-out account needs no fetch, so its facts are verified.
pub fn facts(snapshot: &AccountSnapshot) -> AccountFacts {
    let logged_in = snapshot.auth_state == AuthState::SignedIn;
    let summary = snapshot.summary.as_ref().filter(|_| logged_in);
    let balance = summary.and_then(|summary| summary.credit_balance.as_ref());
    let account_usable = summary.is_some_and(|summary| {
        summary.status == MembershipState::Active || balance.is_some_and(|money| money.amount_minor >= 0)
    });
    AccountFacts { epoch: snapshot.epoch, logged_in, account_usable, verified: !logged_in || balance.is_some() }
}

/// Process-level endpoint pins read once at start (`CODEPUPPY_*_URL`); empty values do not pin.
pub fn process_endpoints(read: impl Fn(&str) -> Option<String>) -> ProcessEndpointOverrides {
    let pin = |key: EndpointKey| read(key.process_variable()).filter(|value| !value.trim().is_empty());
    ProcessEndpointOverrides {
        web: pin(EndpointKey::Web),
        platform: pin(EndpointKey::Platform),
        account: pin(EndpointKey::Account),
        cloud: pin(EndpointKey::Cloud),
        mcp: pin(EndpointKey::Mcp),
    }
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
    }

    #[test]
    fn empty_process_pins_fall_through() {
        let pins = process_endpoints(|name| match name {
            "CODEPUPPY_PLATFORM_URL" => Some(String::from("https://p.env.test")),
            "CODEPUPPY_WEB_URL" => Some(String::from("  ")),
            _ => None,
        });
        assert_eq!(pins.platform.as_deref(), Some("https://p.env.test"));
        assert_eq!(pins.web, None);
    }
}
