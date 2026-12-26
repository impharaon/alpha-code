//! The wallet session ticket and ledger pages (#233).
//!
//! A short-lived session ticket is exchanged, with the platform credential, for a grant that
//! opens the isolated `WalletSession` web surface. The grant is bound to the account epoch it
//! was requested under: an answer that arrives after the account changed is dropped, and a
//! grant stops being usable when the account changes or the ticket expires. Ledger pages
//! (`LedgerPageV1`, newest first) are decoded into integer money and paged by sequence number.

use codepuppy_contracts::entities::{AccountEpoch, CloudAuthMode, RequestId, WebSurfaceProfile};
use codepuppy_contracts::ports::ClockPort;
use codepuppy_contracts::primitives::{CurrencyCode, MoneyMinor, Redacted, UtcTimestamp};
use serde::Deserialize;

use crate::tools::{CloudRequestPlanner, CloudRoute, DirectCloudHttpRequest, RequestSpec};
use crate::{AccountEpochPort, DomainError};

/// A grant to open the wallet surface for one account epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WalletSessionGrant {
    epoch: AccountEpoch,
    ticket: Redacted<String>,
    expires_at: UtcTimestamp,
}

impl WalletSessionGrant {
    /// Always the isolated wallet profile.
    pub const fn profile(&self) -> WebSurfaceProfile {
        WebSurfaceProfile::WalletSession
    }

    pub const fn epoch(&self) -> AccountEpoch {
        self.epoch
    }

    pub const fn ticket(&self) -> &Redacted<String> {
        &self.ticket
    }

    pub const fn expires_at(&self) -> UtcTimestamp {
        self.expires_at
    }

    /// Usable only under the same account and before the ticket expires.
    pub fn usable(&self, account: &dyn AccountEpochPort, clock: &dyn ClockPort) -> bool {
        account.current_epoch() == self.epoch && clock.now_utc() < self.expires_at
    }
}

/// Plans and accepts the wallet ticket exchange.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WalletTicketExchange;

impl WalletTicketExchange {
    /// The exchange request, sent with the platform credential.
    pub fn plan(
        planner: &CloudRequestPlanner<'_>,
        epoch: AccountEpoch,
        request_id: RequestId,
    ) -> Result<DirectCloudHttpRequest, DomainError> {
        planner.plan(RequestSpec {
            epoch,
            request_id,
            route: CloudRoute::WalletTicket,
            auth: CloudAuthMode::PlatformAccess,
            tool: None,
            job: None,
            query: Vec::new(),
            body: Vec::new(),
            uploads: Vec::new(),
        })
    }

    /// Turns the exchanged ticket into a grant if the account did not change meanwhile and
    /// the ticket has not already expired.
    pub fn accept(
        requested_under: AccountEpoch,
        ticket: Redacted<String>,
        expires_at: UtcTimestamp,
        account: &dyn AccountEpochPort,
        clock: &dyn ClockPort,
    ) -> Result<WalletSessionGrant, DomainError> {
        if account.current_epoch() != requested_under {
            return Err(DomainError::StaleEpoch);
        }
        if ticket.expose_secret().is_empty() {
            return Err(DomainError::ContractIncompatible);
        }
        if clock.now_utc() >= expires_at {
            return Err(DomainError::TicketExpired);
        }
        Ok(WalletSessionGrant { epoch: requested_under, ticket, expires_at })
    }
}

/// Where the next ledger page starts: entries older than `before_seq`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LedgerCursor {
    pub epoch: AccountEpoch,
    pub before_seq: Option<u64>,
}

impl LedgerCursor {
    /// The newest page of `epoch`'s ledger.
    pub const fn first(epoch: AccountEpoch) -> Self {
        Self { epoch, before_seq: None }
    }

    /// Plans the page request, sent with the platform credential.
    pub fn plan(
        &self,
        planner: &CloudRequestPlanner<'_>,
        request_id: RequestId,
        limit: usize,
    ) -> Result<DirectCloudHttpRequest, DomainError> {
        // The statement leaves out what only an audit needs: holds that ended, and windows that began anew.
        let mut query = vec![("view", String::from("statement")), ("limit", limit.to_string())];
        if let Some(before) = self.before_seq {
            query.push(("before", before.to_string()));
        }
        planner.plan(RequestSpec {
            epoch: self.epoch,
            request_id,
            route: CloudRoute::LedgerPage,
            auth: CloudAuthMode::PlatformAccess,
            tool: None,
            job: None,
            query,
            body: Vec::new(),
            uploads: Vec::new(),
        })
    }
}

/// Transaction kinds of the ledger. Kinds this build does not know are kept as `Other`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LedgerKind {
    PaymentCredited,
    BonusCredited,
    SubscriptionActivated,
    ReservationCreated,
    ReservationSettled,
    ReservationExpired,
    UsageSettled,
    AllowanceConsumed,
    AllowanceWindowRolled,
    AllowanceExpired,
    DebtIncurred,
    RefundApplied,
    Correction,
    #[serde(other)]
    Other,
}

/// Which balance a transaction moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LedgerDomain {
    Wallet,
    Allowance,
}

/// A wallet amount is money; an allowance amount counts allowance units, not money.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LedgerAmount {
    Wallet(MoneyMinor),
    Allowance(i64),
}

/// One ledger transaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerTransaction {
    pub seq: u64,
    pub op_id: String,
    pub kind: LedgerKind,
    pub amount: LedgerAmount,
    pub created_at: UtcTimestamp,
    pub action_id: Option<String>,
    pub reservation_id: Option<String>,
    pub window_id: Option<String>,
    pub external_ref: Option<String>,
}

/// One decoded page and where the next one starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LedgerPage {
    pub epoch: AccountEpoch,
    pub transactions: Vec<LedgerTransaction>,
    pub next: Option<LedgerCursor>,
}

impl LedgerPage {
    /// Where reading goes on for whoever wants all that happened from `since` on. `None` when this page reaches past
    /// it, or is the last one.
    pub fn next_from(&self, since: UtcTimestamp) -> Option<LedgerCursor> {
        let reaches = self.transactions.last().is_some_and(|oldest| oldest.created_at < since);
        self.next.filter(|_| !reaches)
    }
}

#[derive(Deserialize)]
struct LedgerPageWire {
    schema_version: u32,
    transactions: Vec<LedgerTransactionWire>,
}

#[derive(Deserialize)]
struct LedgerTransactionWire {
    schema_version: u32,
    seq: u64,
    op_id: String,
    kind: LedgerKind,
    domain: LedgerDomain,
    amount: i64,
    #[serde(default)]
    action_id: Option<String>,
    #[serde(default)]
    reservation_id: Option<String>,
    #[serde(default)]
    window_id: Option<String>,
    #[serde(default)]
    external_ref: Option<String>,
    created_at: i64,
}

/// Decodes the page requested with `cursor` and `limit`. Wallet amounts are minor units of
/// `currency`. Sequence numbers must strictly decrease and stay below the cursor; a full page
/// yields the cursor of the next one. A page for an account that is no longer current is
/// dropped.
pub fn decode_ledger_page(
    bytes: &[u8],
    cursor: &LedgerCursor,
    limit: usize,
    currency: CurrencyCode,
    account: &dyn AccountEpochPort,
) -> Result<LedgerPage, DomainError> {
    if account.current_epoch() != cursor.epoch {
        return Err(DomainError::StaleEpoch);
    }
    let wire: LedgerPageWire = serde_json::from_slice(bytes).map_err(|_| DomainError::ContractIncompatible)?;
    if wire.schema_version != 1 {
        return Err(DomainError::ContractIncompatible);
    }
    let mut ceiling = cursor.before_seq;
    let mut transactions = Vec::with_capacity(wire.transactions.len());
    for entry in wire.transactions {
        if entry.schema_version != 1 || ceiling.is_some_and(|ceiling| entry.seq >= ceiling) {
            return Err(DomainError::ContractIncompatible);
        }
        ceiling = Some(entry.seq);
        let amount = match entry.domain {
            LedgerDomain::Wallet => LedgerAmount::Wallet(MoneyMinor::new(entry.amount, currency)),
            LedgerDomain::Allowance => LedgerAmount::Allowance(entry.amount),
        };
        transactions.push(LedgerTransaction {
            seq: entry.seq,
            op_id: entry.op_id,
            kind: entry.kind,
            amount,
            created_at: UtcTimestamp::from_epoch_millis(entry.created_at),
            action_id: entry.action_id,
            reservation_id: entry.reservation_id,
            window_id: entry.window_id,
            external_ref: entry.external_ref,
        });
    }
    let next = (limit > 0 && transactions.len() >= limit)
        .then(|| transactions.last().map(|last| LedgerCursor { epoch: cursor.epoch, before_seq: Some(last.seq) }))
        .flatten();
    Ok(LedgerPage { epoch: cursor.epoch, transactions, next })
}
