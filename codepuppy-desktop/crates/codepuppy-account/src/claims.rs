//! Typed account models: platform access claims (`TokenClaimsV1`), the account status
//! (`AccountStatusV1`) and the published account summary. No untyped JSON value survives decoding.

use codepuppy_contracts::entities::AccountId;
use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor, UtcTimestamp};
use serde::Deserialize;

use crate::credentials::{PlatformPurposeScope, TokenPurpose};
use crate::environments::Edition;

/// Every scope a `TokenClaimsV1` may list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
pub enum ClaimScope {
    #[serde(rename = "model.invoke")]
    ModelInvoke,
    #[serde(rename = "cloud.dispatch")]
    CloudDispatch,
    #[serde(rename = "cloud.read")]
    CloudRead,
    #[serde(rename = "artifact.read")]
    ArtifactRead,
    #[serde(rename = "account.read")]
    AccountRead,
    #[serde(rename = "account.keys.manage")]
    AccountKeysManage,
    #[serde(rename = "billing.reconcile")]
    BillingReconcile,
    #[serde(rename = "artifact.upload")]
    ArtifactUpload,
    #[serde(rename = "billing.settle")]
    BillingSettle,
}

impl ClaimScope {
    pub const fn of_platform(scope: PlatformPurposeScope) -> Self {
        match scope {
            PlatformPurposeScope::ModelInvoke => Self::ModelInvoke,
            PlatformPurposeScope::CloudDispatch => Self::CloudDispatch,
            PlatformPurposeScope::CloudRead => Self::CloudRead,
            PlatformPurposeScope::ArtifactRead => Self::ArtifactRead,
            PlatformPurposeScope::AccountRead => Self::AccountRead,
            PlatformPurposeScope::AccountKeysManage => Self::AccountKeysManage,
        }
    }
}

/// Why claims or an account status could not be accepted. No variant carries token material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum ClaimsError {
    #[error("the payload does not match its schema")]
    Schema,
    #[error("the schema version is not 1")]
    UnsupportedVersion,
    #[error("the token is not a platform access token for the desktop")]
    WrongTokenUse,
    #[error("the subject is not a valid account id")]
    InvalidSubject,
    #[error("the token lifetime is invalid")]
    InvalidLifetime,
    #[error("the token was issued for another purpose")]
    PurposeMismatch,
}

/// Decoded platform access claims.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenClaimsV1 {
    pub sub: AccountId,
    pub iat_ms: UtcTimestamp,
    pub exp_ms: UtcTimestamp,
    pub edition: Option<Edition>,
    pub scopes: Vec<ClaimScope>,
    pub purpose: TokenPurpose,
}

#[derive(Deserialize)]
struct PlatformAccessClaimsWire {
    schema_version: u8,
    sub: String,
    scope: Vec<ClaimScope>,
    iat: i64,
    exp: i64,
    iss: String,
    aud: String,
    token_use: String,
    purpose: PlatformPurposeScope,
    #[serde(default)]
    edition: Option<String>,
}

const PLATFORM_ISSUER: &str = "codepuppy-web";
const PLATFORM_AUDIENCE: &str = "codepuppy-platform-api";
const PLATFORM_TOKEN_USE: &str = "platform_access";

fn seconds_to_utc(seconds: i64) -> Result<UtcTimestamp, ClaimsError> {
    seconds.checked_mul(1_000).map(UtcTimestamp::from_epoch_millis).ok_or(ClaimsError::InvalidLifetime)
}

impl TokenClaimsV1 {
    /// Decodes the JSON payload of a platform access JWT (`token_use: platform_access`). The
    /// purpose must be listed in its own scope, the subject must be an account id and the
    /// lifetime must end after it starts. An unknown edition string is not an edition.
    pub fn decode_platform_access(payload: &[u8]) -> Result<Self, ClaimsError> {
        let wire: PlatformAccessClaimsWire = serde_json::from_slice(payload).map_err(|_| ClaimsError::Schema)?;
        if wire.schema_version != 1 {
            return Err(ClaimsError::UnsupportedVersion);
        }
        if wire.iss != PLATFORM_ISSUER || wire.aud != PLATFORM_AUDIENCE || wire.token_use != PLATFORM_TOKEN_USE {
            return Err(ClaimsError::WrongTokenUse);
        }
        if !wire.scope.contains(&ClaimScope::of_platform(wire.purpose)) {
            return Err(ClaimsError::PurposeMismatch);
        }
        let sub = AccountId::new(wire.sub).map_err(|_| ClaimsError::InvalidSubject)?;
        let iat_ms = seconds_to_utc(wire.iat)?;
        let exp_ms = seconds_to_utc(wire.exp)?;
        if exp_ms <= iat_ms {
            return Err(ClaimsError::InvalidLifetime);
        }
        Ok(Self {
            sub,
            iat_ms,
            exp_ms,
            edition: wire.edition.as_deref().and_then(Edition::parse_wire),
            scopes: wire.scope,
            purpose: TokenPurpose::platform(wire.purpose),
        })
    }

    /// Fail-closed expiry with a clock-skew allowance: expired once `now + skew` reaches
    /// `exp`. A negative skew is treated as zero, so skew can only make expiry earlier.
    pub fn is_expired_at(&self, now: UtcTimestamp, skew_ms: i64) -> bool {
        let skewed = now.epoch_millis().saturating_add(skew_ms.max(0));
        skewed >= self.exp_ms.epoch_millis()
    }

    /// Refuses claims issued for any purpose other than `purpose` (`requireTokenPurpose`).
    pub fn require_purpose(&self, purpose: PlatformPurposeScope) -> Result<(), ClaimsError> {
        if self.purpose == TokenPurpose::platform(purpose) && self.scopes.contains(&ClaimScope::of_platform(purpose)) {
            Ok(())
        } else {
            Err(ClaimsError::PurposeMismatch)
        }
    }
}

/// Plan state reported by the platform (`account.plan.status`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Active,
    None,
    DevBypass,
}

/// Plan tier. A tier this build does not know is kept as `Unrecognized` rather than guessed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlanTier {
    Free,
    Member,
    Unrecognized,
}

impl PlanTier {
    pub fn from_wire(text: &str) -> Self {
        match text {
            "free" => Self::Free,
            "member" => Self::Member,
            _ => Self::Unrecognized,
        }
    }
}

/// Membership state shown for the current identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MembershipState {
    Active,
    /// Signed in without an active plan.
    NoPlan,
    Suspended,
    /// Signed in, but the status of the current account epoch has not arrived yet.
    Unverified,
    SignedOut,
}

/// The parts of `AccountStatusV1` the desktop decides with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountStatusV1 {
    pub suspended: bool,
    pub plan_status: PlanStatus,
    pub plan_tier: PlanTier,
    pub wallet_balance: MoneyMinor,
    pub wallet_available: MoneyMinor,
    pub admission_ok: bool,
}

#[derive(Deserialize)]
struct StatusWire {
    schema_version: u8,
    account: StatusAccountWire,
}

#[derive(Deserialize)]
struct StatusAccountWire {
    suspended: bool,
    plan: StatusPlanWire,
    wallet: StatusWalletWire,
    admission: StatusAdmissionWire,
}

#[derive(Deserialize)]
struct StatusPlanWire {
    status: PlanStatus,
    tier: String,
}

#[derive(Deserialize)]
struct StatusWalletWire {
    balance_fen: i64,
    available_fen: i64,
}

#[derive(Deserialize)]
struct StatusAdmissionWire {
    ok: bool,
}

/// Currency of every wallet amount the platform reports (`*_fen`).
pub(crate) const WALLET_CURRENCY: &str = "CNY";

impl AccountStatusV1 {
    pub fn decode(json: &[u8]) -> Result<Self, ClaimsError> {
        let wire: StatusWire = serde_json::from_slice(json).map_err(|_| ClaimsError::Schema)?;
        if wire.schema_version != 1 {
            return Err(ClaimsError::UnsupportedVersion);
        }
        let currency = CurrencyCode::parse(WALLET_CURRENCY).map_err(|_| ClaimsError::Schema)?;
        let account = wire.account;
        Ok(Self {
            suspended: account.suspended,
            plan_status: account.plan.status,
            plan_tier: PlanTier::from_wire(&account.plan.tier),
            wallet_balance: MoneyMinor::new(account.wallet.balance_fen, currency),
            wallet_available: MoneyMinor::new(account.wallet.available_fen, currency),
            admission_ok: account.admission.ok,
        })
    }

    pub const fn membership(&self) -> MembershipState {
        if self.suspended {
            return MembershipState::Suspended;
        }
        match self.plan_status {
            PlanStatus::Active | PlanStatus::DevBypass => MembershipState::Active,
            PlanStatus::None => MembershipState::NoPlan,
        }
    }
}

/// Identity facts announced at sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountIdentity {
    pub account_id: AccountId,
    pub display_name: String,
    /// E-mail address, or the masked phone number of a phone login (`138****1234`).
    pub masked_phone_or_email: String,
}

/// The account view published to windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountSummaryV1 {
    pub account_id: AccountId,
    pub display_name: String,
    pub masked_phone_or_email: String,
    pub edition: Edition,
    pub plan_tier: PlanTier,
    /// Available wallet credit; `None` until the status of this epoch arrives.
    pub credit_balance: Option<MoneyMinor>,
    pub status: MembershipState,
}

impl AccountSummaryV1 {
    pub fn project(identity: &AccountIdentity, edition: Edition, status: Option<&AccountStatusV1>) -> Self {
        Self {
            account_id: identity.account_id.clone(),
            display_name: identity.display_name.clone(),
            masked_phone_or_email: identity.masked_phone_or_email.clone(),
            edition,
            plan_tier: status.map_or(PlanTier::Unrecognized, |status| status.plan_tier),
            credit_balance: status.map(|status| status.wallet_available),
            status: status.map_or(MembershipState::Unverified, AccountStatusV1::membership),
        }
    }
}
