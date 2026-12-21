//! Typed claims, account status and summary projection.

use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor, UtcTimestamp};

use super::{account, identity};
use crate::claims::{
    AccountStatusV1, AccountSummaryV1, ClaimScope, ClaimsError, MembershipState, PlanStatus, PlanTier, TokenClaimsV1,
};
use crate::credentials::{PlatformPurposeScope, TokenPurpose};
use crate::environments::Edition;

fn payload(overrides: &[(&str, serde_json::Value)]) -> Vec<u8> {
    let mut claims = serde_json::json!({
        "schema_version": 1,
        "sub": "acct_1",
        "scope": ["model.invoke", "cloud.read"],
        "iat": 1_800_000_000,
        "exp": 1_800_000_900,
        "jti": "jti-1",
        "iss": "codepuppy-web",
        "aud": "codepuppy-platform-api",
        "token_use": "platform_access",
        "purpose": "model.invoke",
        "edition": "cn"
    });
    for (key, value) in overrides {
        claims[*key] = value.clone();
    }
    serde_json::to_vec(&claims).unwrap()
}

#[test]
fn platform_access_claims_decode_into_typed_fields() {
    let claims = TokenClaimsV1::decode_platform_access(&payload(&[])).unwrap();
    assert_eq!(claims.sub, account("acct_1"));
    assert_eq!(claims.iat_ms, UtcTimestamp::from_epoch_millis(1_800_000_000_000));
    assert_eq!(claims.exp_ms, UtcTimestamp::from_epoch_millis(1_800_000_900_000));
    assert_eq!(claims.edition, Some(Edition::Cn));
    assert_eq!(claims.scopes, [ClaimScope::ModelInvoke, ClaimScope::CloudRead]);
    assert_eq!(claims.purpose, TokenPurpose::platform(PlatformPurposeScope::ModelInvoke));
    assert_eq!(claims.require_purpose(PlatformPurposeScope::ModelInvoke), Ok(()));
    assert_eq!(claims.require_purpose(PlatformPurposeScope::CloudRead), Err(ClaimsError::PurposeMismatch));
}

#[test]
fn claims_outside_the_platform_access_contract_are_refused() {
    let cases = [
        (vec![("schema_version", serde_json::json!(2))], ClaimsError::UnsupportedVersion),
        (vec![("token_use", serde_json::json!("billing_assertion"))], ClaimsError::WrongTokenUse),
        (vec![("aud", serde_json::json!("codepuppy-platform-upload"))], ClaimsError::WrongTokenUse),
        (vec![("iss", serde_json::json!("codepuppy-platform"))], ClaimsError::WrongTokenUse),
        (vec![("purpose", serde_json::json!("cloud.dispatch"))], ClaimsError::PurposeMismatch),
        (vec![("purpose", serde_json::json!("artifact.upload"))], ClaimsError::Schema),
        (vec![("exp", serde_json::json!(1_800_000_000))], ClaimsError::InvalidLifetime),
        (vec![("exp", serde_json::json!(i64::MAX))], ClaimsError::InvalidLifetime),
        (vec![("sub", serde_json::json!(""))], ClaimsError::InvalidSubject),
        (vec![("scope", serde_json::json!(["unknown.scope"]))], ClaimsError::Schema),
    ];
    for (overrides, expected) in cases {
        assert_eq!(TokenClaimsV1::decode_platform_access(&payload(&overrides)), Err(expected), "{overrides:?}");
    }
    assert_eq!(TokenClaimsV1::decode_platform_access(b"not json"), Err(ClaimsError::Schema));
    let unknown_edition =
        TokenClaimsV1::decode_platform_access(&payload(&[("edition", serde_json::json!("eu"))])).unwrap();
    assert_eq!(unknown_edition.edition, None);
}

#[test]
fn expiry_honours_clock_skew_and_never_extends_a_token() {
    let claims = TokenClaimsV1::decode_platform_access(&payload(&[])).unwrap();
    let exp = claims.exp_ms.epoch_millis();
    let before = UtcTimestamp::from_epoch_millis(exp - 30_000);
    assert!(!claims.is_expired_at(before, 0));
    assert!(!claims.is_expired_at(before, 29_999));
    assert!(claims.is_expired_at(before, 30_000));
    assert!(claims.is_expired_at(UtcTimestamp::from_epoch_millis(exp), 0));
    // A negative skew must not keep an expired token alive.
    assert!(claims.is_expired_at(UtcTimestamp::from_epoch_millis(exp), -60_000));
    assert!(claims.is_expired_at(UtcTimestamp::from_epoch_millis(i64::MAX), i64::MAX));
}

fn status_json(suspended: bool, plan: &str, tier: &str) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({
        "schema_version": 1,
        "account": {
            "suspended": suspended,
            "plan": { "status": plan, "tier": tier },
            "wallet": { "balance_fen": 1_500, "available_fen": 1_200 },
            "wallet_overflow": false,
            "admission": { "ok": true }
        }
    }))
    .unwrap()
}

#[test]
fn account_status_decodes_to_typed_values_and_a_membership_state() {
    let cny = CurrencyCode::parse("CNY").unwrap();
    let active = AccountStatusV1::decode(&status_json(false, "active", "member")).unwrap();
    assert_eq!(active.plan_status, PlanStatus::Active);
    assert_eq!(active.plan_tier, PlanTier::Member);
    assert_eq!(active.wallet_balance, MoneyMinor::new(1_500, cny));
    assert_eq!(active.wallet_available, MoneyMinor::new(1_200, cny));
    assert!(active.admission_ok);
    assert_eq!(active.membership(), MembershipState::Active);
    assert_eq!(
        AccountStatusV1::decode(&status_json(false, "dev_bypass", "free")).unwrap().membership(),
        MembershipState::Active
    );
    assert_eq!(
        AccountStatusV1::decode(&status_json(false, "none", "free")).unwrap().membership(),
        MembershipState::NoPlan
    );
    assert_eq!(
        AccountStatusV1::decode(&status_json(true, "active", "pro")).unwrap().membership(),
        MembershipState::Suspended
    );
    assert_eq!(
        AccountStatusV1::decode(&status_json(false, "active", "pro")).unwrap().plan_tier,
        PlanTier::Unrecognized
    );
    assert_eq!(AccountStatusV1::decode(&status_json(false, "paused", "free")), Err(ClaimsError::Schema));
    assert_eq!(AccountStatusV1::decode(br#"{"schema_version":2,"account":{}}"#), Err(ClaimsError::Schema));
}

#[test]
fn the_summary_is_unverified_until_the_status_of_its_epoch_arrives() {
    let who = identity("a");
    let pending = AccountSummaryV1::project(&who, Edition::Intl, None);
    assert_eq!(pending.status, MembershipState::Unverified);
    assert_eq!(pending.credit_balance, None);
    assert_eq!(pending.plan_tier, PlanTier::Unrecognized);
    let status = AccountStatusV1::decode(&status_json(false, "active", "member")).unwrap();
    let known = AccountSummaryV1::project(&who, Edition::Cn, Some(&status));
    assert_eq!(known.status, MembershipState::Active);
    assert_eq!(known.credit_balance, Some(status.wallet_available));
    assert_eq!(known.edition, Edition::Cn);
    assert_eq!(known.masked_phone_or_email, "138****1234");
}
