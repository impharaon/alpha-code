//! The account: the page "账户与用量", the menu of its picture ([`menu`]), the window of the website's pages
//! about it ([`wallet`]) and the guide of a first start ([`guide`]). The page shows who is signed in,
//! what is left of the plan and the balance, what the last days cost and the bills; the application gives it
//! every word and number. It never sees credentials; the account domain signs in, renews and signs out.
#![forbid(unsafe_code)]

pub mod guide;
pub mod menu;
pub mod wallet;

use codepuppy_contracts::entities::AccountEpoch;
use codepuppy_ui::components::{
    Avatar, Badge, BadgeLook, BarChart, Button, DataCell, DataColumn, DataTable, EmptyState, Figure, Ink, InlineNotice,
    Meter, PageScaffold, Phase, SettingGroup, SettingRow, Skeleton, Spacer, Stack, Text, async_boundary,
};
use codepuppy_ui::csv::{CsvField, csv_file};
use codepuppy_ui::{
    ChoiceLabel, Command, DrawnFor, I18nCatalog, IconName, Locale, Message, Node, Tone, UiIntent, nodes,
};

/// Command id of the button that gives up the sign-in that is open in the browser.
pub const CANCEL_SIGN_IN_COMMAND: &str = "account.sign-in.cancel";
/// Command id of the button that signs in again once the sign-in has expired.
pub const REAUTH_COMMAND: &str = "account.reauth";
/// Command id of the button that asks for the balance and the plan once more.
pub const READ_OVERVIEW_COMMAND: &str = "account.overview.read";
/// Command id of the buttons that ask for the bills, and what they say of the last days, once more.
pub const READ_LEDGER_COMMAND: &str = "account.ledger.read";
/// Command id of the button that saves the bills as a table.
pub const EXPORT_BILLS_COMMAND: &str = "account.bills.export";

/// The service region an account belongs to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AccountEditionChoice {
    #[default]
    Cn,
    Intl,
}

/// A page of the website that is about the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WebPage {
    /// The account itself: names, sign-ins, invoices.
    Account,
    /// The plans there are, and the one that runs.
    Plans,
    TopUp,
}

impl WebPage {
    pub const ALL: [WebPage; 3] = [WebPage::Account, WebPage::Plans, WebPage::TopUp];

    /// Command id of the buttons that open it.
    pub const fn command(self) -> &'static str {
        match self {
            Self::Account => "account.web.account",
            Self::Plans => "account.web.plans",
            Self::TopUp => "account.web.top-up",
        }
    }

    pub(crate) fn of_command(id: &str) -> Option<WebPage> {
        Self::ALL.into_iter().find(|page| page.command() == id)
    }
}

/// Something the account service is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Loaded<T> {
    Loading,
    /// Why it is not there, and the page can ask once more.
    Failed(ChoiceLabel),
    Ready(T),
}

/// What the account has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverviewView {
    pub balance: String,
    /// The plan that runs, if one does.
    pub plan: Option<PlanView>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanView {
    pub name: String,
    pub week: QuotaView,
}

/// How much of what seven days allow is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaView {
    pub used: u64,
    pub limit: u64,
    /// 「剩余 5,600 额度」
    pub left: String,
    /// 「12 月 25 日重置」
    pub reset: String,
}

/// What the last days cost: for each what every source took, in fen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpendView {
    pub days: Vec<ChoiceLabel>,
    pub sources: Vec<(Message, Vec<u64>)>,
}

/// An amount of a bill, as it is shown and as it counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmountView {
    pub shown: String,
    /// What the bills are sorted by: hundredths of its unit.
    pub hundredths: i64,
    /// What it counts, for the file: a currency, or the allowance of a plan.
    pub unit: String,
    /// Money or allowance the account got.
    pub is_gain: bool,
    /// Held back while work runs: neither spent nor credited, so left out of the summed column of the exported file.
    pub is_held: bool,
}

/// One line of the bills.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BillView {
    /// When, in milliseconds.
    pub at: i64,
    /// 「12-22 12:00」, and with the year and the seconds for the file.
    pub time: String,
    pub full_time: String,
    pub content: Message,
    /// `None` when the content says it already.
    pub kind: Option<Message>,
    pub amount: AmountView,
}

/// What the page shows of whoever is signed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedInView {
    /// The account epoch this view shows; actions carry it so a stale press is dropped.
    pub epoch: AccountEpoch,
    /// The mail address or the masked phone number; an account may have neither.
    pub name: Option<String>,
    /// The sign-in has expired and must be renewed in the browser.
    pub reauth_required: bool,
    pub overview: Loaded<OverviewView>,
    /// Why what `overview` shows is not from the last time it was asked for.
    pub overview_old: Option<ChoiceLabel>,
    pub spend: Loaded<SpendView>,
    pub bills: Loaded<Vec<BillView>>,
    /// The same of `spend` and `bills`.
    pub ledger_old: Option<ChoiceLabel>,
}

/// What the account domain reports about the sign-in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountViewState {
    /// Who is signed in is still being read.
    Reading,
    SignedOut,
    /// Nobody is signed in, as what is stored of it could not be read.
    Unread,
    /// The browser sign-in is open; `state_hint` is the short code the browser page shows, so the
    /// user can tell it is their sign-in.
    SigningInPkce {
        state_hint: String,
    },
    SignedIn(Box<SignedInView>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewProps {
    pub state: AccountViewState,
    /// The region the next sign-in uses.
    pub edition: AccountEditionChoice,
}

/// What the page asks the account service for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AccountRead {
    Overview,
    Ledger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeatureAction {
    /// Open the browser sign-in for `edition`. Whoever is signed in stays so until another account is.
    SignIn(AccountEditionChoice),
    CancelSignIn,
    SignOut {
        epoch: AccountEpoch,
    },
    Reauthenticate {
        epoch: AccountEpoch,
    },
    /// Ask the account service for `what` once more.
    Read {
        what: AccountRead,
        epoch: AccountEpoch,
    },
    /// Save the bills as a table where the user says.
    ExportBills {
        epoch: AccountEpoch,
    },
    OpenWeb {
        page: WebPage,
        epoch: AccountEpoch,
    },
}

impl FeatureAction {
    /// What of the page it was pressed on it counts for.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::SignIn(_) | Self::CancelSignIn => &[],
            Self::SignOut { .. }
            | Self::Reauthenticate { .. }
            | Self::Read { .. }
            | Self::ExportBills { .. }
            | Self::OpenWeb { .. } => &[DrawnFor::Account],
        }
    }
}

/// The picture of an account and its name, as the page, the menu and the frame of a window show them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Who {
    pub letter: ChoiceLabel,
    pub name: ChoiceLabel,
}

impl Who {
    /// The account called `name`; one without a name is called `nameless`.
    pub fn new(name: Option<&str>, nameless: Message) -> Who {
        let name = name.map(str::trim).filter(|name| !name.is_empty());
        let first = |name: &str| name.chars().take(1).flat_map(char::to_uppercase).collect::<String>();
        Who {
            letter: name.map_or_else(|| Message::FrameAvatarSignedOut.into(), |name| first(name).into()),
            name: name.map_or_else(|| nameless.into(), |name| name.to_owned().into()),
        }
    }
}

/// The badge of a plan, or of an account without one.
pub(crate) fn plan_badge(key: &'static str, plan: Option<&str>) -> Node {
    match plan {
        Some(plan) => Badge::new(key, plan.to_owned()).look(BadgeLook::Ink).into(),
        None => Badge::new(key, Message::AccountMembershipNone).into(),
    }
}

/// Seven days of a plan as a meter.
pub(crate) fn week_meter(key: &'static str, week: &QuotaView) -> Meter {
    Meter::new(key, Message::AccountWeekQuota, week.used, week.limit)
}

fn web_button(key: &'static str, message: Message, icon: IconName, page: WebPage) -> Button {
    Button::new(key, message).sm().icon(icon).press(page.command())
}

fn signed_out() -> Node {
    let sign_in = Button::primary("account/sign-in", Message::AccountSignInShort).icon(IconName::User);
    EmptyState::new("account/signed-out", Message::AccountSignedOutTitle)
        .icon(IconName::User)
        .actions(nodes![sign_in.press(Command::AccountSignIn)])
        .into()
}

fn signing_in(state_hint: &str) -> Node {
    let cancel = Button::new("account/pkce-cancel", Message::AccountPkceCancel).press(CANCEL_SIGN_IN_COMMAND);
    let waiting = EmptyState::new("account/pkce-waiting", Message::AccountPkceWaiting).icon(IconName::User);
    let hint = sign_in_code("account", state_hint);
    waiting.actions(hint.into_iter().chain([cancel.into()]).collect()).into()
}

/// The short code the browser page shows of the sign-in that is open, under `place`.
pub(crate) fn sign_in_code(place: &str, state_hint: &str) -> Option<Node> {
    (!state_hint.trim().is_empty()).then(|| {
        let label = Text::new(format!("{place}/pkce-hint-label"), Message::AccountPkceHint).muted();
        let code = Text::new(format!("{place}/pkce-hint"), state_hint.to_owned()).code();
        Stack::row(format!("{place}/pkce-code")).children(nodes![label, code]).into()
    })
}

/// The place of what was asked for.
fn place<T>(key: &'static str, loaded: &Loaded<T>, retry: &'static str, ready: impl FnOnce(&T) -> Node) -> Node {
    match loaded {
        Loaded::Loading => async_boundary(key, Phase::Loading, Vec::new),
        Loaded::Failed(why) => async_boundary(key, Phase::Failed(why.clone(), Some(retry.into())), Vec::new),
        Loaded::Ready(found) => ready(found),
    }
}

/// Who it is and what they have.
fn overview(view: &SignedInView, found: &OverviewView) -> Node {
    let who = Who::new(view.name.as_deref(), Message::AccountNameless);
    let plan = found.plan.as_ref();
    let see_plans = plan
        .is_none()
        .then(|| web_button("account/plans", Message::AccountPlans, IconName::ArrowUpRight, WebPage::Plans).into());
    let manage = web_button("account/manage", Message::AccountManage, IconName::External, WebPage::Account);
    let identity = SettingRow::new("account/identity", who.name.clone())
        .lead(nodes![Avatar::new("account/picture", who.letter, who.name)])
        .badge(vec![plan_badge("account/plan", plan.map(|plan| plan.name.as_str()))])
        .description(plan.is_none().then_some(Message::AccountFreeAllowance))
        .control(see_plans.into_iter().chain([manage.into()]).collect());

    let top_up = Button::primary("account/top-up", Message::AccountTopUp).sm().icon(IconName::Plus);
    let balance = Stack::row("account/balance-row").gap(16).padding([16; 4]).children(nodes![
        Figure::new("account/balance", Message::AccountBalanceLabel, found.balance.clone()),
        Spacer::new("account/balance-rest"),
        top_up.press(WebPage::TopUp.command()),
    ]);
    let week = plan.map(|plan| {
        let meter = week_meter("account/week", &plan.week);
        let meter = meter.note(format!("· {}", plan.week.reset)).foot(plan.week.left.clone());
        Stack::column("account/week-row").padding([14, 16, 16, 16]).child(meter).into()
    });
    let wallet = SettingGroup::new("account/wallet-card", None::<Message>);
    let wallet = wallet.children(std::iter::once(balance.into()).chain(week).collect());
    let card = SettingGroup::new("account/identity-card", None::<Message>).children(nodes![identity]);
    Stack::column("account/overview").gap(12).children(nodes![card, wallet]).into()
}

/// What the last days cost, by what it went to.
fn spend_chart(found: &SpendView) -> Node {
    let chart = BarChart::new("account/spend-chart", Message::AccountSpend, found.days.clone())
        .height(170)
        .total(Message::AccountSpendTotal);
    let chart = if found.sources.is_empty() {
        chart.series(Message::AccountSpendNothing, vec![0; found.days.len()])
    } else {
        found.sources.iter().fold(chart, |chart, (source, fen)| chart.series(*source, fen.clone()))
    };
    chart.into()
}

const BILL_HEADS: [Message; 4] =
    [Message::AccountBillTime, Message::AccountBillContent, Message::AccountBillKind, Message::AccountBillAmount];

/// Instead of the kind of a bill whose content says it already.
const NO_KIND: &str = "—";

fn bills(found: &[BillView]) -> Node {
    if found.is_empty() {
        return InlineNotice::new("account/bills-empty", Tone::Neutral, Message::AccountBillsEmpty).into();
    }
    let [time, content, kind, amount] = BILL_HEADS.map(DataColumn::new);
    let heads = [time.sortable().muted().digits(), content, kind.muted(), amount.end().sortable()];
    let table = DataTable::new("account/bills", Message::AccountBills, heads).dense();
    let table = found.iter().enumerate().fold(table, |table, (row, bill)| {
        let amount = Text::new(format!("account/bill-{row}-amount"), bill.amount.shown.clone()).one_line();
        let amount = if bill.amount.is_gain { amount.ink(Ink::Tone(Tone::Success)) } else { amount };
        table.row([
            DataCell::new(bill.time.clone()).sort_by(bill.at),
            DataCell::new(bill.content),
            bill.kind.map_or_else(|| DataCell::new(NO_KIND.to_owned()), DataCell::new),
            DataCell::nodes(nodes![amount]).sort_by(bill.amount.hundredths),
        ])
    });
    let export = Button::ghost("account/bills-export", Message::AccountBillsExport).xs().icon(IconName::Download);
    SettingGroup::new("account/bills-card", Message::AccountBills)
        .bare()
        .actions(nodes![export.press(EXPORT_BILLS_COMMAND)])
        .children(nodes![table])
        .into()
}

/// The bills as a file a spreadsheet opens, in the order the account service gave them.
pub fn bills_file(found: &[BillView], catalog: &I18nCatalog) -> String {
    let words = |message: Message| CsvField::Words(catalog.text(message).to_owned());
    let rows = found.iter().map(|bill| {
        let (kind, amount) = if bill.amount.is_held {
            let label = bill.kind.unwrap_or(Message::LedgerHeld);
            (
                CsvField::Words(format!("{} ({})", catalog.text(label), bill.amount.shown)),
                CsvField::Words(String::new()),
            )
        } else {
            (
                bill.kind.map_or_else(|| CsvField::Words(NO_KIND.to_owned()), words),
                CsvField::Number(hundredths(bill.amount.hundredths)),
            )
        };
        let unit = CsvField::Words(bill.amount.unit.clone());
        vec![CsvField::Words(bill.full_time.clone()), words(bill.content), kind, amount, unit]
    });
    let unit_head = match catalog.locale() {
        Locale::ZhCn => "单位",
        Locale::EnUs => "Unit",
    };
    let heads = BILL_HEADS.into_iter().map(|head| catalog.text(head).to_owned()).chain([unit_head.to_owned()]);
    csv_file(heads, rows)
}

/// `amount` hundredths as a decimal number without zeros at its end: `-12.5`.
fn hundredths(amount: i64) -> String {
    let (sign, amount) = (if amount < 0 { "-" } else { "" }, amount.unsigned_abs());
    let number = format!("{sign}{}.{:02}", amount / 100, amount % 100);
    number.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Says that the sign-in is over, with the button `key` that starts another one.
fn sign_in_over(key: &'static str) -> Node {
    let again = Button::new(key, Message::AccountReauth).sm().press(REAUTH_COMMAND);
    InlineNotice::new(format!("{key}-required"), Tone::Danger, Message::AccountReauthRequired)
        .actions(nodes![again])
        .into()
}

/// Says that what stands below is not new, and why, with a way to ask for it again. A sign-in that is over says
/// so itself.
fn not_new(key: &'static str, view: &SignedInView, why: Option<&ChoiceLabel>, again: &'static str) -> Option<Node> {
    let why = why.filter(|_| !view.reauth_required)?;
    Some(async_boundary(key, Phase::Failed(why.clone(), Some(again.into())), Vec::new))
}

fn signed_in(view: &SignedInView) -> Vec<Node> {
    let expired = view.reauth_required.then(|| sign_in_over("account/reauth"));
    // A sign-in that is over gets nothing more: what is not there is no failure of its own.
    fn is_shown<T>(view: &SignedInView, part: &Loaded<T>) -> bool {
        !view.reauth_required || matches!(part, Loaded::Ready(_))
    }
    let overview = is_shown(view, &view.overview)
        .then(|| place("account/overview", &view.overview, READ_OVERVIEW_COMMAND, |found| overview(view, found)));
    let spend = is_shown(view, &view.spend).then(|| {
        let spend = place("account/spend", &view.spend, READ_LEDGER_COMMAND, spend_chart);
        SettingGroup::new("account/spend-card", Message::AccountSpend).padded().children(vec![spend]).into()
    });
    let has_bills = matches!(&view.bills, Loaded::Ready(found) if !found.is_empty());
    let bills = is_shown(view, &view.bills)
        .then(|| place("account/bills", &view.bills, READ_LEDGER_COMMAND, |found| bills(found)));
    // What is said in the place of the bills follows the card above it at once.
    let ledger: Vec<Node> = spend.into_iter().chain(bills).collect();
    let ledger = (!ledger.is_empty())
        .then(|| Stack::column("account/ledger").gap(if has_bills { 24 } else { 0 }).children(ledger).into());
    let overview_old = not_new("account/overview-old", view, view.overview_old.as_ref(), READ_OVERVIEW_COMMAND);
    let ledger_old = not_new("account/ledger-old", view, view.ledger_old.as_ref(), READ_LEDGER_COMMAND);
    expired.into_iter().chain(overview_old).chain(overview).chain(ledger_old).chain(ledger).collect()
}

pub fn view(props: &ViewProps) -> Node {
    let parts = match &props.state {
        AccountViewState::Reading => nodes![Skeleton::new("account/reading")],
        AccountViewState::SignedOut => vec![signed_out()],
        AccountViewState::Unread => {
            nodes![InlineNotice::new("account/unread", Tone::Warning, Message::AppRecordUnreadable), signed_out()]
        }
        AccountViewState::SigningInPkce { state_hint } => vec![signing_in(state_hint)],
        AccountViewState::SignedIn(view) => signed_in(view),
    };
    let parts = Stack::column("account/parts").gap(24).children(parts);
    PageScaffold::new("account/page", Message::NavAccount).centered().children(nodes![parts]).into()
}

/// The page action a rendered control asks for, or `None` when the intent is not this page's
/// or does not apply to the state shown.
pub fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let UiIntent::Command(id) = intent else { return None };
    match &props.state {
        AccountViewState::Reading => None,
        AccountViewState::SignedOut | AccountViewState::Unread => {
            (Command::from_id_str(id) == Some(Command::AccountSignIn)).then_some(FeatureAction::SignIn(props.edition))
        }
        AccountViewState::SigningInPkce { .. } => (id == CANCEL_SIGN_IN_COMMAND).then_some(FeatureAction::CancelSignIn),
        AccountViewState::SignedIn(view) => {
            let epoch = view.epoch;
            match id {
                REAUTH_COMMAND => view.reauth_required.then_some(FeatureAction::Reauthenticate { epoch }),
                READ_OVERVIEW_COMMAND => Some(FeatureAction::Read { what: AccountRead::Overview, epoch }),
                READ_LEDGER_COMMAND => Some(FeatureAction::Read { what: AccountRead::Ledger, epoch }),
                EXPORT_BILLS_COMMAND => {
                    let has_bills = matches!(&view.bills, Loaded::Ready(bills) if !bills.is_empty());
                    has_bills.then_some(FeatureAction::ExportBills { epoch })
                }
                _ => WebPage::of_command(id).map(|page| FeatureAction::OpenWeb { page, epoch }),
            }
        }
    }
}

#[cfg(test)]
mod tests;
