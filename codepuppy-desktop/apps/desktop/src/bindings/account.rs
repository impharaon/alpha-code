//! Account binding: projects the account domain's snapshot into the account page and the models
//! domain's facts, and carries the browser sign-in through its network seam. It decides nothing:
//! the epoch fence, the PKCE checks and the renewal coalescing belong to the account domain, which
//! also owns the sign-in network need ([`AccountGateway`]) re-exported here for its callers.

pub use codepuppy_account::{
    AccountGateway, GatewayError, NONCE_BYTES, UnavailableAccountGateway, VERIFIER_BYTES, base64url, code_challenge,
};
use codepuppy_account::{
    AuthState, Edition, EndpointKey, MembershipState, ProcessEndpointOverrides, RouteMode, Snapshot as AccountSnapshot,
};
use codepuppy_contracts::settings::EndpointOverridesV1;
use codepuppy_models::AccountFacts;
use feature_account::{
    AccountEditionChoice, AccountMembershipBadge, AccountRouteChoice, AccountViewState, ViewProps as AccountProps,
};

/// Characters of the nonce the account page shows so the user recognises their sign-in.
const STATE_HINT_CHARS: usize = 6;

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
