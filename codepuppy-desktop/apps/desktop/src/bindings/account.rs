//! Account binding: projects the account domain's snapshot and what the account service said into the account
//! page, the menu of its picture and the models domain's facts, and carries the browser sign-in through its
//! network seam. It decides nothing: the epoch fence, the PKCE checks and the renewal coalescing belong to
//! the account domain, which also owns the sign-in network need ([`AccountGateway`]) re-exported here for its
//! callers. Every word with a number in it is made here.

pub use codepuppy_account::{
    AccountGateway, GatewayError, NONCE_BYTES, UnavailableAccountGateway, VERIFIER_BYTES, base64url, code_challenge,
};
use codepuppy_account::{
    AccountOverview, AccountReading, ActivePlan, AuthState, Edition, EndpointKey, EnvSecretName, EnvironmentKey,
    MembershipState, ProcessEndpointOverrides, Snapshot as AccountSnapshot,
};
use codepuppy_cloud::{LedgerAmount, LedgerKind, LedgerTransaction, SpendSource, daily_spend, spend_sources};
use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::{Redacted, UtcTimestamp};
use codepuppy_models::{AccountFacts, BYOK_ADAPTERS, ByokAdapter};
use codepuppy_ui::{
    ChoiceLabel, I18nCatalog, Locale, Message, ThemeChoice, format_change, format_money, grouped, yuan,
};
use feature_account::menu::{MenuAccount, MenuProps, MenuSummary, TrendView};
use feature_account::{
    AccountEditionChoice, AccountViewState, AmountView, BillView, FeatureAction as AccountAction, Loaded, OverviewView,
    PlanView, QuotaView, SignedInView, SpendView, ViewProps, WebPage,
};

use super::wall_time::WallTime;
use crate::application::account::overview::{AccountReads, ReadFailure, Reading, Said};

/// Characters of the nonce the account page shows so the user recognises their sign-in.
const STATE_HINT_CHARS: usize = 6;
/// How many days the chart of the costs has.
pub(crate) const SPEND_DAYS: u16 = 7;
/// How many lines of the ledger the bills are.
const BILL_LINES: usize = 50;
/// How many days the line of the tokens in the menu has at most.
const TREND_DAYS: usize = 14;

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

/// Where `page` is below the website.
pub const fn web_path(page: WebPage) -> &'static str {
    match page {
        WebPage::Account => "/account",
        WebPage::Plans => "/wallet?tab=subscription",
        WebPage::TopUp => "/wallet?tab=recharge",
    }
}

/// The mail address or the masked phone number of the account; one may have neither.
pub fn account_name(snapshot: &AccountSnapshot) -> Option<String> {
    let contact = snapshot.summary.as_ref().map(|summary| summary.masked_phone_or_email.trim());
    contact.filter(|contact| !contact.is_empty()).map(str::to_owned)
}

/// Translates one atomic `reading` and `reads` into [`ViewProps`].
pub(crate) fn page_props(
    reading: Option<&AccountReading>,
    known: bool,
    reads: &AccountReads,
    locale: Locale,
) -> ViewProps {
    let shown = reading.filter(|_| known);
    let shown_reads = reads.shown(shown.map(|r| r.snapshot.epoch));
    let state = if reading.is_some() && shown.is_none() {
        AccountViewState::Reading
    } else {
        state(shown.map(|r| &r.snapshot), shown.and_then(|r| r.pending_nonce.as_deref()), shown_reads, locale)
    };
    let edition = reading.map(|r| choice_of(r.chosen_edition)).unwrap_or_default();
    ViewProps { state, edition }
}

/// Translates one atomic `reading` and `reads` into [`MenuProps`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn menu_props(
    reading: Option<&AccountReading>,
    known: bool,
    epoch: AccountEpoch,
    reads: &AccountReads,
    locale: Locale,
    scheme: ThemeChoice,
    is_open: bool,
    is_copied: bool,
) -> MenuProps {
    let shown = reading.filter(|_| known).map(|r| &r.snapshot);
    let shown_reads = reads.shown(shown.map(|s| s.epoch));
    let account = match shown {
        None if reading.is_some() => MenuAccount::Reading,
        Some(snapshot) if snapshot.summary.is_some() => MenuAccount::SignedIn,
        _ => MenuAccount::SignedOut,
    };
    MenuProps {
        is_open,
        account,
        epoch,
        edition: reading.map(|r| choice_of(r.chosen_edition)).unwrap_or_default(),
        name: shown.and_then(account_name),
        summary: shown_reads.overview.said.as_ref().map(|said| menu_summary(said, locale)),
        scheme,
        version: version_label(locale),
        is_copied,
    }
}

/// Stamps `shown` onto an account action derived from a presented frame.
pub(crate) fn stamp_epoch(action: AccountAction, shown: AccountEpoch) -> AccountAction {
    match action {
        AccountAction::SignOut { .. } => AccountAction::SignOut { epoch: shown },
        AccountAction::Reauthenticate { .. } => AccountAction::Reauthenticate { epoch: shown },
        AccountAction::Read { what, .. } => AccountAction::Read { what, epoch: shown },
        AccountAction::ExportBills { .. } => AccountAction::ExportBills { epoch: shown },
        AccountAction::OpenWeb { page, .. } => AccountAction::OpenWeb { page, epoch: shown },
        other @ (AccountAction::SignIn(_) | AccountAction::CancelSignIn) => other,
    }
}

/// What the account page shows of the published snapshot, the short code of a pending sign-in and what the
/// account service said. Without a snapshot nobody is signed in.
pub(crate) fn state(
    snapshot: Option<&AccountSnapshot>,
    state_hint: Option<&str>,
    reads: &AccountReads,
    locale: Locale,
) -> AccountViewState {
    match snapshot {
        Some(snapshot) if snapshot.summary.is_some() => AccountViewState::SignedIn(Box::new(SignedInView {
            epoch: snapshot.epoch,
            name: account_name(snapshot),
            reauth_required: snapshot.auth_state == AuthState::ReauthRequired,
            overview: loaded(&reads.overview, locale, |said| overview(said, locale)),
            overview_old: not_refreshed(&reads.overview, locale),
            spend: loaded(&reads.ledger, locale, spend),
            bills: loaded(&reads.ledger, locale, |said| bills(said, locale)),
            ledger_old: not_refreshed(&reads.ledger, locale),
        })),
        Some(snapshot) if snapshot.sign_in_pending => AccountViewState::SigningInPkce {
            state_hint: state_hint.map(|nonce| nonce.chars().take(STATE_HINT_CHARS).collect()).unwrap_or_default(),
        },
        _ => AccountViewState::SignedOut,
    }
}

fn loaded<T, V>(reading: &Reading<T>, locale: Locale, view: impl FnOnce(&Said<T>) -> V) -> Loaded<V> {
    match (&reading.said, &reading.failed) {
        (Some(said), _) => Loaded::Ready(view(said)),
        (None, None) => Loaded::Loading,
        (None, Some(failure)) => Loaded::Failed(ChoiceLabel::Text(why(failure, locale))),
    }
}

/// Why the account service did not say what it was asked.
fn why(failure: &ReadFailure, locale: Locale) -> String {
    let words = |message| I18nCatalog::new(locale).text(message).to_owned();
    match (failure, locale) {
        (ReadFailure::SignInOver, _) => words(Message::AccountReauthRequired),
        (ReadFailure::NoAnswer, _) => words(Message::AccountServiceUnreachable),
        (ReadFailure::Refused(name), Locale::ZhCn) => format!("账户服务返回了错误({name})"),
        (ReadFailure::Refused(name), Locale::EnUs) => format!("The account service answered with an error ({name})"),
    }
}

/// What is said beside an answer that is there while the last question got none.
fn not_refreshed<T>(reading: &Reading<T>, locale: Locale) -> Option<ChoiceLabel> {
    let failure = reading.failed.as_ref().filter(|_| reading.said.is_some())?;
    let why = why(failure, locale);
    Some(ChoiceLabel::Text(match locale {
        Locale::ZhCn => format!("刷新失败：{why}"),
        Locale::EnUs => format!("Not refreshed: {why}"),
    }))
}

fn overview(said: &Said<AccountOverview>, locale: Locale) -> OverviewView {
    let plan = said.what.plan.as_ref();
    OverviewView { balance: format_money(&said.what.balance), plan: plan.map(|plan| plan_view(plan, said, locale)) }
}

/// When the seven days of `plan` begin anew, as the account service said it at `at`.
fn resets_at(plan: &ActivePlan, at: UtcTimestamp) -> UtcTimestamp {
    let in_millis = plan.week.resets_in_min.saturating_mul(60_000);
    UtcTimestamp::from_epoch_millis(at.epoch_millis().saturating_add_unsigned(in_millis))
}

/// The moments the page tells of what an account has, which was said at `at`.
pub(crate) fn moments_of_overview(overview: &AccountOverview, at: UtcTimestamp) -> Vec<UtcTimestamp> {
    overview.plan.iter().map(|plan| resets_at(plan, at)).collect()
}

/// Those it tells of the bills.
pub(crate) fn moments_of_bills(ledger: &[LedgerTransaction]) -> Vec<UtcTimestamp> {
    ledger.iter().take(BILL_LINES).map(|entry| entry.created_at).collect()
}

fn plan_view(plan: &ActivePlan, said: &Said<AccountOverview>, locale: Locale) -> PlanView {
    let week = &plan.week;
    let left = grouped(week.left());
    let WallTime { month, day, hour, minute, .. } = said.clock.at(resets_at(plan, said.at));
    let is_within_a_day = week.resets_in_min < 24 * 60;
    let (left, reset) = match locale {
        Locale::ZhCn if is_within_a_day => (format!("剩余 {left} 额度"), format!("{hour:02}:{minute:02} 重置")),
        Locale::ZhCn => (format!("剩余 {left} 额度"), format!("{month} 月 {day} 日重置")),
        Locale::EnUs if is_within_a_day => (format!("{left} left"), format!("resets at {hour:02}:{minute:02}")),
        Locale::EnUs => (format!("{left} left"), format!("resets on {month:02}-{day:02}")),
    };
    PlanView { name: plan.name.clone(), week: QuotaView { used: week.used, limit: week.limit, left, reset } }
}

const fn source_name(source: SpendSource) -> Message {
    match source {
        SpendSource::Chat => Message::AccountSpendChat,
        SpendSource::Web => Message::AccountSpendWeb,
        SpendSource::Vision => Message::AccountSpendVision,
        SpendSource::Generate => Message::AccountSpendGenerate,
        SpendSource::Decide => Message::AccountSpendDecide,
        SpendSource::Other => Message::AccountSpendOther,
    }
}

/// What the last days cost. The platform counts in days of UTC.
fn spend(said: &Said<Vec<LedgerTransaction>>) -> SpendView {
    let days = daily_spend(&said.what, SPEND_DAYS, said.at);
    let sources: std::collections::BTreeSet<SpendSource> =
        days.iter().flat_map(|day| day.by_source.keys().copied()).collect();
    let of = |source| days.iter().map(|day| day.by_source.get(&source).copied().unwrap_or_default()).collect();
    let name = |(at, day): (usize, &codepuppy_cloud::DaySpend)| {
        if at + 1 == days.len() {
            return Message::AccountToday.into();
        }
        let WallTime { month, day, .. } = WallTime::at(day.day, 0);
        ChoiceLabel::Text(format!("{month:02}-{day:02}"))
    };
    SpendView {
        days: days.iter().enumerate().map(name).collect(),
        sources: sources.into_iter().map(|source| (source_name(source), of(source))).collect(),
    }
}

const fn kind_name(kind: LedgerKind) -> Message {
    match kind {
        LedgerKind::PaymentCredited => Message::LedgerPayment,
        LedgerKind::BonusCredited => Message::LedgerBonus,
        LedgerKind::SubscriptionActivated => Message::LedgerSubscription,
        LedgerKind::ReservationCreated => Message::LedgerHeld,
        LedgerKind::ReservationSettled => Message::LedgerSettled,
        LedgerKind::ReservationExpired => Message::LedgerReleased,
        LedgerKind::UsageSettled => Message::LedgerUsage,
        LedgerKind::AllowanceConsumed => Message::LedgerAllowanceUsed,
        LedgerKind::AllowanceWindowRolled => Message::LedgerAllowanceReset,
        LedgerKind::AllowanceExpired => Message::LedgerAllowanceExpired,
        LedgerKind::DebtIncurred => Message::LedgerDebt,
        LedgerKind::RefundApplied => Message::LedgerRefund,
        LedgerKind::Correction => Message::LedgerCorrection,
        LedgerKind::Other => Message::AccountSpendOther,
    }
}

fn bills(said: &Said<Vec<LedgerTransaction>>, locale: Locale) -> Vec<BillView> {
    let lines = said.what.iter().zip(spend_sources(&said.what)).take(BILL_LINES);
    let bill = |(entry, source): (&LedgerTransaction, Option<SpendSource>)| {
        let WallTime { year, month, day, hour, minute, second } = said.clock.at(entry.created_at);
        let kind = kind_name(entry.kind);
        BillView {
            at: entry.created_at.epoch_millis(),
            time: format!("{month:02}-{day:02} {hour:02}:{minute:02}"),
            full_time: format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}"),
            content: source.map_or(kind, source_name),
            kind: source.map(|_| kind),
            amount: amount(entry, locale),
        }
    };
    lines.map(bill).collect()
}

/// Money and allowance are two units; what is only held moves neither.
fn amount(entry: &LedgerTransaction, locale: Locale) -> AmountView {
    let is_held = entry.kind == LedgerKind::ReservationCreated;
    let (shown, hundredths, unit, moved) = match entry.amount {
        LedgerAmount::Wallet(money) => {
            let shown = if is_held { yuan(money.amount_minor.unsigned_abs()) } else { format_change(&money) };
            (shown, money.amount_minor, money.currency.as_str().to_owned(), money.amount_minor)
        }
        LedgerAmount::Allowance(points) => {
            let sign = match points {
                _ if is_held => "",
                1.. => "+",
                0 => "",
                _ => "−",
            };
            let points_shown = grouped(points.unsigned_abs());
            let unit = match locale {
                Locale::ZhCn => "额度",
                Locale::EnUs => "allowance",
            };
            (format!("{sign}{points_shown} {unit}"), points.saturating_mul(100), unit.to_owned(), points)
        }
    };
    AmountView { shown, hundredths, unit, is_gain: !is_held && moved > 0, is_held }
}

/// What the menu of the picture shows of what the account service said last.
pub(crate) fn menu_summary(said: &Said<AccountOverview>, locale: Locale) -> MenuSummary {
    let days = &said.what.daily_tokens;
    let tokens = days.get(days.len().saturating_sub(TREND_DAYS)..).unwrap_or_default().to_vec();
    // One day alone is no trend.
    let trend = (tokens.len() > 1).then(|| {
        let each = tokens.iter().map(|day| compact(*day, locale)).collect::<Vec<_>>();
        let (label, read) = match locale {
            Locale::ZhCn => (format!("近 {} 天", tokens.len()), each.join("、")),
            Locale::EnUs => (format!("Last {} days", tokens.len()), each.join(", ")),
        };
        let read = match locale {
            Locale::ZhCn => format!("{label}用量:{read}"),
            Locale::EnUs => format!("Tokens, {}: {read}", label.to_lowercase()),
        };
        TrendView { label, read, tokens }
    });
    MenuSummary { overview: overview(said, locale), today: compact(said.what.today_tokens, locale), trend }
}

/// A number of tokens in as many letters as it needs to be told apart.
fn compact(tokens: u64, locale: Locale) -> String {
    let units: [(u64, &str); 2] = match locale {
        Locale::ZhCn => [(100_000_000, " 亿"), (10_000, " 万")],
        Locale::EnUs => [(1_000_000, "M"), (1_000, "K")],
    };
    match units.into_iter().find(|(unit, _)| tokens >= *unit) {
        // To one decimal, the half of it up.
        Some((unit, name)) => {
            let tenths = (tokens.saturating_mul(10).saturating_add(unit / 2)) / unit;
            format!("{}.{}{name}", tenths / 10, tenths % 10)
        }
        None => grouped(tokens),
    }
}

/// The version of this build, as the menu says it.
pub fn version_label(locale: Locale) -> String {
    let version = env!("CARGO_PKG_VERSION");
    match locale {
        Locale::ZhCn => format!("版本 {version}"),
        Locale::EnUs => format!("Version {version}"),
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

/// The names the keys of the built-in providers have in the environment, with what `read` finds under them.
pub fn environment_keys(read: impl Fn(&str) -> Option<String>) -> Vec<EnvironmentKey> {
    let named = |adapter: &ByokAdapter| {
        let (provider, name) = (ProviderId::new(adapter.id).ok()?, EnvSecretName::parse(adapter.key_env).ok()?);
        Some(EnvironmentKey { provider, name, exported: read(adapter.key_env).map(Redacted::new) })
    };
    BYOK_ADAPTERS.iter().filter_map(named).collect()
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
