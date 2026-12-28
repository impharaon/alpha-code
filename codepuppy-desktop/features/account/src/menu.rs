//! The menu of the picture at the foot of the window: who is signed in, what is left, and the ways to the
//! account, the settings, help and the door.

use codepuppy_ui::components::{
    Align, Avatar, Button, ButtonLook, Divider, Glyph, Ink, Justify, KeyHints, KeyValueList, Place, Popover, Pressable,
    Segmented, Spacer, Sparkline, Stack, Text, TextSize,
};
use codepuppy_ui::frame::ACCOUNT_KEY;
use codepuppy_ui::{ChoiceLabel, Command, DrawnFor, IconName, Message, Node, ThemeChoice, Tone, UiIntent, nodes};

use crate::{AccountEditionChoice, AccountEpoch, FeatureAction, OverviewView, WebPage, Who, plan_badge, week_meter};

const TOGGLE_COMMAND: &str = "account.menu.toggle";
const SHOW_PAGE_COMMAND: &str = "account.menu.page";
const HELP_COMMAND: &str = "account.menu.help";
const COPY_VERSION_COMMAND: &str = "account.menu.version";
const SCHEME_KEY: &str = "account/menu-scheme";

const SCHEMES: [(ThemeChoice, Message); 3] = [
    (ThemeChoice::Light, Message::SettingsThemeLight),
    (ThemeChoice::Dark, Message::SettingsThemeDark),
    (ThemeChoice::System, Message::AccountMenuFollowsSystem),
];

/// Who the menu is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MenuAccount {
    /// Not read yet: that is not signed out.
    Reading,
    SignedOut,
    /// Nobody is signed in, as what is stored of it could not be read.
    Unread,
    SignedIn,
}

impl MenuAccount {
    /// Whether somebody can sign in here.
    const fn is_nobody(self) -> bool {
        matches!(self, Self::SignedOut | Self::Unread)
    }
}

/// What the account has, and how much of it went lately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuSummary {
    pub overview: OverviewView,
    /// 「190.0 万」
    pub today: String,
    pub trend: Option<TrendView>,
}

/// How many tokens the last days took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrendView {
    /// 「近 14 天」
    pub label: String,
    /// The same with every number, for a reader.
    pub read: String,
    pub tokens: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuProps {
    pub is_open: bool,
    pub account: MenuAccount,
    /// The account the window shows: a press is about it, and about no other that came since.
    pub epoch: AccountEpoch,
    /// Where somebody signs in.
    pub edition: AccountEditionChoice,
    /// The mail address or the masked phone number of the account.
    pub name: Option<String>,
    /// Not there before the account service answered once.
    pub summary: Option<MenuSummary>,
    pub scheme: ThemeChoice,
    /// 「版本 0.4.0」
    pub version: String,
    /// The version was put on the clipboard a moment ago.
    pub is_copied: bool,
}

impl MenuProps {
    /// The account as its picture shows it.
    pub fn who(&self) -> Who {
        let nameless = match self.account {
            MenuAccount::Reading => Message::AccountMenuReading,
            MenuAccount::SignedOut => Message::AccountSignedOut,
            MenuAccount::Unread => Message::AccountMenu,
            MenuAccount::SignedIn => Message::AccountMenuSignedIn,
        };
        Who::new(self.name.as_deref().filter(|_| self.account == MenuAccount::SignedIn), nameless)
    }
}

/// What a press on the picture or in its menu asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuAction {
    /// Opens the menu, or closes it.
    Toggle,
    /// The same as a control of the page asks for.
    Account(FeatureAction),
    /// Shows the page of the account.
    ShowPage,
    ShowSettings,
    Scheme(ThemeChoice),
    /// Looks for a newer release of the application.
    CheckForUpdates,
    Help,
    CopyVersion,
}

impl MenuAction {
    /// What of the menu it was pressed in it counts for.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::Account(action) => action.depends_on(),
            Self::Toggle
            | Self::ShowPage
            | Self::ShowSettings
            | Self::Scheme(_)
            | Self::CheckForUpdates
            | Self::Help
            | Self::CopyVersion => &[],
        }
    }
}

impl MenuAction {
    /// Whether the menu stays open while it is done.
    pub const fn stays_open(self) -> bool {
        matches!(self, Self::Scheme(_) | Self::CopyVersion)
    }
}

/// A line of the menu that does something.
fn way(key: &'static str, icon: IconName, words: Message, press: impl Into<UiIntent>) -> Pressable {
    line(key, icon, words, None).press(press)
}

fn line(key: &'static str, icon: IconName, words: Message, keys: Option<&'static str>) -> Pressable {
    let is_danger = icon == IconName::LogOut;
    let [mark, ink] = if is_danger { [Ink::Tone(Tone::Danger); 2] } else { [Ink::Secondary, Ink::Primary] };
    let mut children = nodes![
        Glyph::new(format!("{key}-icon"), icon).size(14).ink(mark),
        Text::new(format!("{key}-words"), words).ink(ink).one_line(),
    ];
    if let Some(keys) = keys {
        children.extend(nodes![Spacer::new(format!("{key}-rest")), KeyHints::new(format!("{key}-keys"), keys)]);
    }
    Pressable::new(key, words, children).wide().padding([5, 8, 5, 8])
}

fn head(props: &MenuProps) -> Node {
    let who = props.who();
    let under = match props.account {
        MenuAccount::Reading => None,
        MenuAccount::SignedOut => Some(Message::AccountMenuSignedOut),
        MenuAccount::Unread => Some(Message::AppRecordUnreadable),
        MenuAccount::SignedIn => Some(Message::AccountMenuPlatform),
    };
    let name = Text::new("account/menu-name", who.name.clone()).strong().one_line();
    let under =
        under.map(|under| Text::new("account/menu-under", under).size(TextSize::Caption).muted().one_line().into());
    let words = Stack::column("account/menu-who").gap(0).grow();
    let words = words.children(std::iter::once(name.into()).chain(under).collect());
    let badge =
        props.summary.as_ref().filter(|_| props.account == MenuAccount::SignedIn).map(|summary| {
            plan_badge("account/menu-plan", summary.overview.plan.as_ref().map(|plan| plan.name.as_str()))
        });
    let picture = Avatar::new("account/menu-picture", who.letter, who.name).large();
    let parts = nodes![picture, words].into_iter().chain(badge).collect();
    Stack::row("account/menu-head").gap(10).padding([8, 8, 10, 8]).one_line().children(parts).into()
}

/// What the account has, on a card.
fn card(summary: &MenuSummary) -> Node {
    let card = KeyValueList::new("account/menu-card").framed();
    let card = match &summary.overview.plan {
        Some(plan) => {
            let left = Text::new("account/menu-week-left", plan.week.left.clone()).size(TextSize::Caption).medium();
            let reset = Text::new("account/menu-week-reset", plan.week.reset.clone()).size(TextSize::Caption).muted();
            let words = Stack::row("account/menu-week-words").gap(6).children(nodes![left, reset]);
            let meter = week_meter("account/menu-week", &plan.week).slim();
            let week = Stack::column("account/menu-week-value").gap(4).align(Align::End).children(nodes![words, meter]);
            card.item_with(Message::AccountWeekQuota, None::<Message>, nodes![week])
        }
        None => card.item(Message::AccountMenuMember, Message::AccountFreeAllowance),
    };
    let card = card
        .item(Message::AccountBalanceLabel, summary.overview.balance.clone())
        .item(Message::AccountMenuToday, summary.today.clone());
    match &summary.trend {
        Some(trend) => {
            let line = Sparkline::new("account/menu-trend", trend.read.clone(), trend.tokens.clone());
            card.item_with(trend.label.clone(), None::<Message>, nodes![line]).into()
        }
        None => card.into(),
    }
}

/// The two ways to the plans and to more money, side by side.
fn buttons(summary: &MenuSummary) -> Node {
    let button = |key, label, icon, page: WebPage| Button::new(key, label).sm().wide().icon(icon).press(page.command());
    let top_up = button("account/menu-top-up", Message::AccountTopUp, IconName::Plus, WebPage::TopUp);
    let plans = |label| button("account/menu-plans", label, IconName::ArrowUpRight, WebPage::Plans);
    let pair = if summary.overview.plan.is_some() {
        nodes![top_up, plans(Message::AccountMenuPlan)]
    } else {
        nodes![plans(Message::AccountPlans).look(ButtonLook::Primary), top_up]
    };
    Stack::row("account/menu-buttons").one_line().children(pair).into()
}

fn panel(props: &MenuProps) -> Vec<Node> {
    let is_signed_in = props.account == MenuAccount::SignedIn;
    let inset = |key: &'static str, node: Node| Stack::column(key).padding([0, 4, 8, 4]).child(node).into();
    let mut top = vec![head(props)];
    if props.account.is_nobody() {
        let sign_in = Button::primary("account/menu-sign-in", Message::AccountMenuSignIn).sm().wide();
        top.push(inset("account/menu-door", sign_in.icon(IconName::User).press(Command::AccountSignIn).into()));
    }
    if let Some(summary) = props.summary.as_ref().filter(|_| is_signed_in) {
        top.push(inset("account/menu-has", card(summary)));
        top.push(inset("account/menu-ways", buttons(summary)));
    }

    let page = way("account/menu-page", IconName::Gauge, Message::NavAccount, SHOW_PAGE_COMMAND);
    let settings = line("account/menu-settings", IconName::Settings, Message::NavSettings, Some("Mod+,"));
    let chosen = SCHEMES.iter().position(|(scheme, _)| *scheme == props.scheme);
    let scheme = Stack::row("account/menu-appearance").one_line().padding([2, 8, 2, 8]).children(nodes![
        Glyph::new("account/menu-appearance-icon", IconName::Sun).size(14),
        Text::new("account/menu-appearance-words", Message::AccountMenuAppearance).one_line(),
        Spacer::new("account/menu-appearance-rest"),
        Segmented::new(SCHEME_KEY, Message::AccountMenuAppearance, SCHEMES.map(|(_, words)| words), chosen).sm(),
    ]);
    let updates = way("account/menu-updates", IconName::Refresh, Message::AccountMenuUpdates, Command::CheckForUpdates);
    let help = way("account/menu-help", IconName::CircleHelp, Message::AccountMenuHelp, HELP_COMMAND);
    let ways = nodes![settings.press(Command::SurfaceSettings), scheme, updates, help];
    let ways = is_signed_in.then(|| page.into()).into_iter().chain(ways).collect();

    let version =
        if props.is_copied { Message::AccountMenuCopied.into() } else { ChoiceLabel::from(props.version.clone()) };
    let words = Text::new("account/menu-version-words", version.clone()).size(TextSize::Caption).muted().one_line();
    let words = Stack::row("account/menu-version-middle").grow().justify(Justify::Center).child(words);
    let version = Pressable::new("account/menu-version", version, nodes![words]).wide().corner(4).padding([3, 8, 3, 8]);
    let version = version.press(COPY_VERSION_COMMAND);
    let out = way("account/sign-out", IconName::LogOut, Message::AccountSignOut, Command::AccountSignOut);
    let foot = is_signed_in.then(|| out.into()).into_iter().chain([version.into()]).collect();

    let part = |key: &'static str, children| Stack::column(key).gap(0).padding([6; 4]).children(children);
    nodes![
        Stack::column("account/menu-top").gap(0).padding([6, 6, 0, 6]).children(top),
        Divider::new("account/menu-line-1"),
        part("account/menu-middle", ways),
        Divider::new("account/menu-line-2"),
        part("account/menu-foot", foot),
    ]
}

/// The picture with its menu.
pub fn view(props: &MenuProps) -> Node {
    let who = props.who();
    let picture = Avatar::new("account/menu-button", who.letter, who.name);
    let button = Pressable::new(ACCOUNT_KEY, Message::AccountMenu, nodes![picture]).corner(8).padding([3; 4]);
    let menu = Popover::new(button).open(props.is_open, TOGGLE_COMMAND);
    menu.place(Place::RightEnd).width(288).padding(0).children(panel(props)).into()
}

/// What `intent` asks for, or `None` when it does not apply to what the menu shows.
pub fn intent_action(props: &MenuProps, intent: UiIntent) -> Option<MenuAction> {
    let (is_signed_in, epoch) = (props.account == MenuAccount::SignedIn, props.epoch);
    if let UiIntent::Choose { listbox: SCHEME_KEY, index } = intent {
        return SCHEMES.get(index).map(|(scheme, _)| MenuAction::Scheme(*scheme));
    }
    let UiIntent::Command(id) = intent else { return None };
    match id {
        TOGGLE_COMMAND => Some(MenuAction::Toggle),
        SHOW_PAGE_COMMAND => is_signed_in.then_some(MenuAction::ShowPage),
        HELP_COMMAND => Some(MenuAction::Help),
        COPY_VERSION_COMMAND => Some(MenuAction::CopyVersion),
        _ => match Command::from_id_str(id) {
            Some(Command::SurfaceSettings) => Some(MenuAction::ShowSettings),
            Some(Command::CheckForUpdates) => Some(MenuAction::CheckForUpdates),
            Some(Command::AccountSignIn) => {
                props.account.is_nobody().then_some(MenuAction::Account(FeatureAction::SignIn(props.edition)))
            }
            Some(Command::AccountSignOut) => {
                is_signed_in.then_some(MenuAction::Account(FeatureAction::SignOut { epoch }))
            }
            _ => WebPage::of_command(id)
                .filter(|_| is_signed_in)
                .map(|page| MenuAction::Account(FeatureAction::OpenWeb { page, epoch })),
        },
    }
}
