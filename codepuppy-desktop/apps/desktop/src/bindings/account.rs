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
use codepuppy_cloud::{JobPhase, RunActivity, RunPhase};
use codepuppy_contracts::settings::EndpointOverridesV1;
use codepuppy_models::AccountFacts;
use codepuppy_ui::{I18nCatalog, Message};
use feature_account::{
    AccountEditionChoice, AccountMembershipBadge, AccountRouteChoice, AccountViewState, CloudRunBadge, CloudRunSummary,
    ViewProps as AccountProps,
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

/// The account's cloud runs as the page lists them. A run the cloud has no job for is named by the
/// request it was sent as.
pub fn cloud_runs(activity: &[RunActivity]) -> Vec<CloudRunSummary> {
    let badge = |phase| match phase {
        RunPhase::Unconfirmed | RunPhase::Accepted | RunPhase::Job(JobPhase::Queued | JobPhase::Blocked) => {
            CloudRunBadge::Pending
        }
        RunPhase::Job(JobPhase::Running | JobPhase::Cancelling) => CloudRunBadge::Running,
        RunPhase::Job(JobPhase::Completed) => CloudRunBadge::Succeeded,
        RunPhase::Job(JobPhase::Failed) | RunPhase::NotReceived => CloudRunBadge::Failed,
        RunPhase::Job(JobPhase::Cancelled) => CloudRunBadge::Cancelled,
    };
    let reference = |run: &RunActivity| match &run.job {
        Some(job) => job.as_str().to_owned(),
        None => run.request_id.as_str().to_owned(),
    };
    activity.iter().map(|run| CloudRunSummary { reference: reference(run), badge: badge(run.phase) }).collect()
}

/// Account page props from the published snapshot, the region the next sign-in uses, the route
/// the resolver selected and the short code of a pending sign-in. The caller adds the cloud runs and
/// the open wallet.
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
    AccountProps { state, cloud_runs: Vec::new(), wallet: None, edition, manual_endpoints: manual }
}

/// What the avatar of the frame shows and is read as: the first letter of the account and its name.
pub fn avatar(snapshot: Option<&AccountSnapshot>, catalog: &I18nCatalog) -> (String, String) {
    let summary = snapshot.and_then(|snapshot| snapshot.summary.as_ref());
    let name = summary.map(|summary| [&summary.display_name, &summary.masked_phone_or_email]);
    match name.and_then(|names| names.into_iter().find(|name| !name.trim().is_empty())) {
        Some(name) => (name.trim().chars().take(1).flat_map(char::to_uppercase).collect(), name.clone()),
        None => {
            (catalog.text(Message::FrameAvatarSignedOut).to_owned(), catalog.text(Message::AccountSignedOut).to_owned())
        }
    }
}

/// The facts the models domain decides availability with. Like the desktop baseline, a
/// signed-in account can pay when its plan is active or its balance is not negative, zero
/// included: only a negative balance without an active plan is unable to. A balance not read yet
/// leaves the facts unverified, which refuses nothing; a signed-out account needs no fetch, so its
/// facts are verified.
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
    use codepuppy_account::{AccountSummaryV1, PlanTier};
    use codepuppy_contracts::entities::{AccountEpoch, AccountId};
    use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor};

    use super::*;

    /// The signed-in account with this plan and wallet balance.
    fn signed_in(status: MembershipState, balance: Option<i64>) -> AccountSnapshot {
        let summary = AccountSummaryV1 {
            account_id: AccountId::new("acct_user_1").unwrap(),
            display_name: String::from("测试账户"),
            masked_phone_or_email: String::from("138****0000"),
            edition: Edition::Cn,
            plan_tier: PlanTier::Unrecognized,
            credit_balance: balance.map(|amount| MoneyMinor::new(amount, CurrencyCode::parse("CNY").unwrap())),
            status,
        };
        AccountSnapshot {
            auth_state: AuthState::SignedIn,
            summary: Some(summary),
            ..AccountSnapshot::signed_out(AccountEpoch::new(1))
        }
    }

    #[test]
    fn only_a_negative_balance_without_an_active_plan_is_known_to_be_unable_to_pay() {
        let read = |status, balance| {
            let facts = facts(&signed_in(status, balance));
            assert!(facts.logged_in);
            (facts.account_usable, facts.verified)
        };
        // Not read yet: unverified, so the models domain refuses nothing on it.
        assert_eq!(read(MembershipState::Unverified, None), (false, false));
        assert_eq!(read(MembershipState::NoPlan, None), (false, false));
        assert_eq!(read(MembershipState::NoPlan, Some(1)), (true, true));
        assert_eq!(read(MembershipState::NoPlan, Some(0)), (true, true), "a balance of zero is usable");
        assert_eq!(read(MembershipState::NoPlan, Some(-1)), (false, true));
        assert_eq!(read(MembershipState::Suspended, Some(-1)), (false, true));
        assert_eq!(read(MembershipState::Active, Some(-1)), (true, true), "an active plan pays");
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
