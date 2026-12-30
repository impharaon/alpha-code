//! What the user wrote into the configuration themselves: connectors and agents that come with no package. They stand
//! beside those of the packages and are switched and removed like them. A connector tells how it is, an agent has a
//! page with what it says of itself.

use codepuppy_ui::components::{
    Button, DirectoryRow, Glyph, IconButton, InlineNotice, LogoSize, Menu, MenuItem, Status, StatusMark,
};
use codepuppy_ui::{IconName, Tone};

use super::*;

const OPEN: &str = "customization/written-open";
pub(crate) const SWITCH: &str = "customization/written-switch";
pub(crate) const REMOVE: &str = "customization/written-remove";
const AUTHORIZE: &str = "customization/written-authorize";
const CHANGE: &str = "customization/written-account-change";
const SIGN_OUT: &str = "customization/written-sign-out";
/// That the configuration does not count, on the channels that list what the user wrote into it.
pub const UNREAD_KEY: &str = "customization/written-unread";
pub(crate) const CONFIGURATION_OPEN: &str = "customization.configuration.open";

/// One of them by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Written {
    Connector(String),
    Agent(String),
}

impl Written {
    pub const fn name(&self) -> &String {
        let (Self::Connector(name) | Self::Agent(name)) = self;
        name
    }

    pub(crate) const fn channel(&self) -> CustomizationChannel {
        match self {
            Self::Connector(_) => CustomizationChannel::Connectors,
            Self::Agent(_) => CustomizationChannel::Agents,
        }
    }
}

/// One of them as the page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WrittenView {
    pub entry: Written,
    /// What an agent says it is for; may be empty.
    pub description: String,
    pub status: RuntimeStatus,
    /// What a connector failed at, where that is known.
    pub failed_at: Option<Message>,
    /// How far the start of a connector on this computer is, or what it stopped at. That says more than the two above.
    pub start: Option<StartView>,
    /// The service of a connector wants the user to sign in.
    pub wants_sign_in: bool,
    /// They are signed in there.
    pub is_signed_in: bool,
    /// They signed out last or changed the account, and its service did not confirm that it took the old one back.
    pub is_unconfirmed: bool,
}

/// Why what the configuration says now does not count.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreadView {
    /// The sentence home says too.
    pub why: String,
    /// Nobody knows what the user has in it: what they miss in the list may well be there. Otherwise the list has
    /// what counted last and still does.
    pub is_unknown: bool,
}

/// That what the user wrote into the configuration could not be read, and why, with what lets them mend it.
pub(crate) fn unread(props: &ViewProps) -> Option<Node> {
    let unread = props.written_unread.as_ref()?;
    if !matches!(props.channel, CustomizationChannel::Connectors | CustomizationChannel::Agents) {
        return None;
    }
    let missing = unread.is_unknown.then_some(ChoiceLabel::from(Message::CustomizationOwnUnread));
    let open = Button::new("customization/configuration-open", Message::ConfigurationOpen).sm();
    let notice = InlineNotice::new(UNREAD_KEY, Tone::Warning, unread.why.clone()).title(missing);
    Some(notice.actions(nodes![open.press(CONFIGURATION_OPEN)]).into())
}

/// The key of the card of one of them; the button of its menu has it with `:menu` after it.
pub fn written_key(entry: &Written) -> String {
    match entry {
        Written::Connector(name) => format!("customization/written/connector:{name}"),
        Written::Agent(name) => format!("customization/written/agent:{name}"),
    }
}

/// What a search finds it by.
pub(crate) fn words(props: &ViewProps, at: usize) -> Option<String> {
    props.written.get(at).map(|own| [own.entry.name(), own.description.as_str()].join(" "))
}

/// What is wrong with a connector, or how it is where the mark beside its name does not say it.
fn state(own: &WrittenView, say: &I18nCatalog) -> Option<ChoiceLabel> {
    let failed_at = own.failed_at.filter(|_| own.status == RuntimeStatus::Failed);
    let works = match own.status {
        RuntimeStatus::Ready => Some(Message::CustomizationWrittenReady),
        RuntimeStatus::Enabled => Some(Message::CustomizationStatusEnabled),
        _ => None,
    };
    let trouble = account::trouble(say, failed_at.map(ChoiceLabel::from), own.is_unconfirmed);
    trouble.or(works.map(ChoiceLabel::from))
}

pub(crate) fn card(props: &ViewProps, at: usize) -> Option<Node> {
    let own = props.written.get(at)?;
    let (key, name) = (written_key(&own.entry), own.entry.name());
    let label = props.catalog_of().filled(Message::CustomizationManageNamed, name);
    let menu = Menu::new(IconButton::new(format!("{key}:menu"), IconName::More, label).sm());
    let remove = MenuItem::new(Message::CustomizationRemove).danger().press((REMOVE, at));
    let mark = |status, word| Node::from(StatusMark::new(format!("{key}:status"), status).label(word));
    let row = DirectoryRow::new(key.clone(), name.clone());
    let row = match &own.entry {
        Written::Connector(_) => {
            let turn_on = MenuItem::new(Message::CustomizationTurnOn).on(own.status.switched_on());
            // Whoever has an account there sees to it here, as in the menu of a connector of an extension.
            let account = [(Message::ConnectorAccountChange, CHANGE), (Message::AccountSignOut, SIGN_OUT)];
            let account = account.into_iter().filter(|_| own.is_signed_in && !own.wants_sign_in);
            let account = account.map(|(words, list)| MenuItem::new(words).press((list, at)));
            let menu = menu.item(turn_on.press((SWITCH, at))).items(account).separator().item(remove);
            let start = own.start.as_ref();
            // One that works says nothing about it, as a package does not, and one with a start says it in its line.
            let (word, status) = own.status.word();
            let is_said = status == Status::Success || start.is_some();
            let badge = (!is_said).then(|| mark(status, word)).into_iter().collect();
            let has_stopped = start.is_some_and(|start| start.stopped.is_some());
            let line = start.map(|start| start.line.clone().into()).or_else(|| state(own, &props.catalog_of()));
            let help = start.and_then(|start| start.button(&key, at));
            let sign_in = Button::new(format!("{key}:authorize"), Message::CustomizationAuthorize).sm();
            let sign_in = own.wants_sign_in.then(|| sign_in.press((AUTHORIZE, at)).into());
            let actions = help.into_iter().chain(sign_in).chain([menu.into()]).collect();
            let logo = card::logo(&key, name, name, LogoSize::Medium);
            let row = row.description(line).in_trouble(has_stopped).lead(nodes![logo]).badge(badge).actions(actions);
            return Some(match start.and_then(|start| start.details(&key)) {
                Some(details) => Stack::column(format!("{key}:start")).gap(4).children(nodes![row, details]).into(),
                None => row.into(),
            });
        }
        Written::Agent(_) => {
            let is_on = own.status.switched_on();
            let mut badge = vec![card::source(format!("{key}:from"), Message::CustomizationSelfMade)];
            badge.extend((!is_on).then(|| mark(Status::Idle, Message::CustomizationStatusDisabled)));
            let logo = Glyph::new(format!("{key}:logo"), card::kind_icon(PartKind::Agent));
            let row = row.description(description(own)).lead(nodes![logo.framed(LogoSize::Medium).quiet()]);
            let details = MenuItem::new(Message::CustomizationDetails).press((OPEN, at));
            let menu = menu.item(details).item(MenuItem::new(switch(is_on)).press((SWITCH, at)));
            row.badge(badge).actions(nodes![menu.separator().item(remove)]).open((OPEN, at))
        }
    };
    Some(row.into())
}

const fn switch(is_on: bool) -> Message {
    if is_on { Message::CustomizationDisable } else { Message::CustomizationEnable }
}

/// What an agent is for, or that it does not say so.
pub(crate) fn description(own: &WrittenView) -> ChoiceLabel {
    let line = own.description.trim();
    if line.is_empty() { Message::CustomizationNoDescription.into() } else { line.to_owned().into() }
}

/// What a press on a card, in its menu, or on the page of an agent asks for.
pub(crate) fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let UiIntent::Choose { listbox, index } = intent else { return None };
    let own = || props.written.get(index);
    Some(match listbox {
        OPEN => match &own()?.entry {
            Written::Agent(name) => FeatureAction::Show(Shown::Written(name.clone())),
            Written::Connector(_) => return None,
        },
        SWITCH => {
            let own = own()?;
            FeatureAction::ToggleWritten { entry: own.entry.clone(), enabled: !own.status.switched_on() }
        }
        REMOVE => FeatureAction::RemoveWritten(own()?.entry.clone()),
        AUTHORIZE => FeatureAction::AuthorizeConnector(AccountOf::Written(own()?.entry.name().clone())),
        CHANGE => FeatureAction::ChangeConnectorAccount(AccountOf::Written(own()?.entry.name().clone())),
        SIGN_OUT => FeatureAction::SignOutConnector(AccountOf::Written(own()?.entry.name().clone())),
        _ => return None,
    })
}
