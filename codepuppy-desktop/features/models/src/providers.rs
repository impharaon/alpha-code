//! The page 「模型与服务商」, one of the pages of the settings: the model new chats start on, the providers the user has a key of
//! or an endpoint at, and what the platform offers. It shows what the models and account domains decided. Of
//! a stored key it only ever has the last characters.

use codepuppy_contracts::models::{ProviderId, SelectedInvalidReason};
use codepuppy_ui::components::{
    Button, Glyph, IconButton, InlineNotice, Item, LogoSize, Menu, MenuItem, PageScaffold, SaveStatus, Select,
    SettingGroup, SettingRow, Stack, Status, StatusMark, async_boundary,
};
use codepuppy_ui::components::{Mark, Phase};
use codepuppy_ui::{ChoiceLabel, Command, DrawnFor, IconName, Message, Node, Tone, UiIntent, nodes};

use crate::FeatureAction;
use crate::form::{EndpointProtocol, FormSeen};

mod dialog;
mod platform;

pub use dialog::{ProviderDialog, ProviderName, TestView};
pub use platform::{ListTrouble, PLATFORM_SEARCH_KEY, PlatformModelRow, PlatformProps, PriceView};

/// Key of the choice of the model new chats start on.
const NEW_CHAT_KEY: &str = "models/new-chat";
/// Key of the rows of the providers: a press on row `n` arrives with it and says what it asks for.
const ROWS_KEY: &str = "models/provider";
const ADD_COMMAND: &str = "models.providers.add";
const REPAIR_COMMAND: &str = "models.providers.repair";

/// What a row shows of a key it only knows the end of.
const KEY_DOTS: &str = "••••••••";

/// A model new chats can start on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChatOption {
    /// `provider/model`, as the settings keep it.
    pub reference: String,
    pub name: String,
    /// Whose it is, when that is not the platform.
    pub provider: Option<String>,
    /// The mark of its vendor; `None` for a model of an endpoint of the user.
    pub brand: Option<String>,
    /// Why it cannot be used now.
    pub unavailable: Option<SelectedInvalidReason>,
}

/// The model new chats start on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NewChatView {
    pub options: Vec<NewChatOption>,
    /// The reference of the one that is saved; empty for whatever the platform recommends.
    pub chosen: String,
    /// The settings can be read and changed.
    pub is_usable: bool,
    /// Why the last change was not saved.
    pub refused: Option<Message>,
}

impl NewChatView {
    /// The saved model when it is none of the options: it stays the choice of the user.
    fn unlisted(&self) -> Option<&str> {
        let is_listed = self.chosen.is_empty() || self.options.iter().any(|option| option.reference == self.chosen);
        (!is_listed).then_some(self.chosen.as_str())
    }

    /// The reference of the option at `index`, the one of the platform's recommendation first.
    fn reference(&self, index: usize) -> Option<String> {
        match index.checked_sub(1) {
            None => Some(String::new()),
            Some(at) => self.options.get(at).map(|option| option.reference.clone()),
        }
    }

    fn view(&self) -> Node {
        let automatic = Item::new(Message::SettingsNewChatModelAutomatic);
        let listed = self.options.iter().map(|option| {
            let item = Item::new(option.name.clone()).detail(option.provider.clone());
            match &option.brand {
                Some(brand) => item.mark(Mark::Provider(brand.clone())),
                None => item.icon(IconName::Server),
            }
        });
        // Its own name is all that is known of it.
        let model = |reference: &str| reference.split_once('/').map_or(reference, |(_, model)| model).to_owned();
        let unlisted = self.unlisted().map(|reference| Item::new(model(reference)));
        let items: Vec<Item> = std::iter::once(automatic).chain(listed).chain(unlisted).collect();
        let at = self.options.iter().position(|option| option.reference == self.chosen);
        let chosen = match at {
            Some(at) => at + 1,
            None if self.chosen.is_empty() => 0,
            None => items.len() - 1,
        };
        let select = Select::new(NEW_CHAT_KEY, Message::SettingsNewChatModelLabel, items, chosen)
            .label_hidden()
            .enabled(self.is_usable);
        let unavailable = at.and_then(|at| self.options.get(at)).and_then(|option| option.unavailable);
        SettingRow::new("models/new-chat-row", Message::SettingsNewChatModelLabel)
            .description(unavailable.map(Message::selected_invalid))
            .status(if self.refused.is_some() { SaveStatus::Error } else { SaveStatus::Idle })
            .error(self.refused)
            .control(nodes![select])
            .into()
    }
}

/// What a provider of the list is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProviderKind {
    /// One this build knows, with the vendor its mark is of: the user only brings a key.
    Direct { brand: String },
    /// An endpoint of the user, on this host.
    Own { host: String, is_on: bool },
}

/// Where the key of a provider is from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyView {
    /// There is none that can be used.
    Missing,
    /// Whether there is one could not be read.
    Unread,
    Environment,
    /// It was typed here; its last characters.
    Saved(String),
}

/// One provider the user brought.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderRow {
    pub id: ProviderId,
    pub name: String,
    pub kind: ProviderKind,
    pub key: KeyView,
    /// How it answered when it was asked in this window.
    pub test: Option<TestView>,
    /// The button of what else can be done with it, as it is read.
    pub more: String,
}

/// What a press on the row of a provider asks for.
#[derive(Clone, Copy)]
enum RowPress {
    Test,
    UpdateKey,
    Edit,
    Toggle,
    Remove,
}

impl RowPress {
    const ALL: [RowPress; 5] = [Self::Test, Self::UpdateKey, Self::Edit, Self::Toggle, Self::Remove];

    const fn on(self, row: usize) -> UiIntent {
        UiIntent::Choose { listbox: ROWS_KEY, index: row * Self::ALL.len() + self as usize }
    }
}

impl ProviderRow {
    fn view(&self, row: usize) -> Node {
        let key = |part: &str| format!("models/provider/{}:{part}", self.id.as_str());
        let lead = match &self.kind {
            ProviderKind::Direct { brand } => Glyph::new(key("mark"), Mark::Provider(brand.clone())),
            ProviderKind::Own { .. } => Glyph::new(key("mark"), IconName::Server).quiet(),
        };
        let failure = if let Some(TestView::Failed(why)) = &self.test { Some(why.clone()) } else { None };
        let is_keyless = self.key == KeyView::Missing;
        let is_unread = self.key == KeyView::Unread;
        let is_alert = is_keyless || is_unread || failure.is_some();
        let (status, says) = match (&self.kind, &self.test) {
            _ if is_keyless => (Status::Error, Message::ProvidersNeedsKey.into()),
            (ProviderKind::Own { is_on: false, .. }, _) => (Status::Idle, Message::CustomizationStatusDisabled.into()),
            (_, Some(TestView::Failed(_))) => (Status::Error, Message::ProvidersNoAnswer.into()),
            (_, Some(TestView::Passed(says))) => (Status::Success, ChoiceLabel::Text(says.clone())),
            _ => (Status::Success, Message::ProvidersUsable.into()),
        };
        let status = StatusMark::new(key("status"), status).label(says).pill();
        let line = SettingRow::new(key("row"), self.name.clone())
            .alert(is_alert)
            .lead(nodes![lead.framed(LogoSize::Small)])
            .badge(if is_unread { Vec::new() } else { nodes![status] });
        let line = match (failure, &self.kind, &self.key) {
            (Some(why), ..) => line.description(why),
            (_, _, KeyView::Unread) => line.description(Message::AppRecordUnreadable),
            (_, ProviderKind::Own { host, .. }, _) => line.description(host.clone()),
            (_, _, KeyView::Missing) => line.description(Message::ProvidersKeyUnusable),
            (_, _, KeyView::Environment) => line.description(Message::ProvidersKeyFromEnvironment),
            (_, _, KeyView::Saved(end)) => line.description(format!("{KEY_DOTS}{end}")).code(),
        };
        let first = if is_alert {
            let button = Button::new(key("update-key"), Message::ProvidersUpdateKey).sm().icon(IconName::Key);
            button.press(RowPress::UpdateKey.on(row))
        } else {
            let button = Button::ghost(key("test"), Message::ProvidersTest).sm().icon(IconName::Refresh);
            button.busy(self.test == Some(TestView::Running)).press(RowPress::Test.on(row))
        };
        let more = Menu::new(IconButton::new(key("more"), IconName::More, self.more.clone()));
        let update = MenuItem::new(Message::ProvidersUpdateKey).icon(IconName::Key);
        let edit = MenuItem::new(Message::ModelsCustomEdit).icon(IconName::Pencil);
        let switch = MenuItem::new(Message::CustomizationEnable);
        let remove = |message| MenuItem::new(message).icon(IconName::Trash).danger().press(RowPress::Remove.on(row));
        let more = match &self.kind {
            ProviderKind::Direct { .. } => {
                let more = more.item(update.press(RowPress::UpdateKey.on(row)));
                // What the environment has is not the application's to take away.
                if self.key == KeyView::Environment { more } else { more.item(remove(Message::ProvidersRemoveKey)) }
            }
            ProviderKind::Own { is_on, .. } => more
                .item(edit.press(RowPress::Edit.on(row)))
                .item(switch.on(*is_on).press(RowPress::Toggle.on(row)))
                .item(remove(Message::ProvidersRemove)),
        };
        line.control(nodes![first, more]).into()
    }

    fn action(&self, press: RowPress) -> ProvidersAction {
        let id = self.id.clone();
        match (press, &self.kind) {
            (RowPress::Test, _) => ProvidersAction::Test(id),
            (RowPress::UpdateKey, ProviderKind::Direct { .. }) => ProvidersAction::UpdateKey(id),
            // The key of an endpoint is kept with its address, in the dialog that has both.
            (RowPress::UpdateKey, ProviderKind::Own { .. }) | (RowPress::Edit, _) => ProvidersAction::Edit(id),
            (RowPress::Toggle, kind) => {
                ProvidersAction::Switch { id, is_on: matches!(kind, ProviderKind::Own { is_on: false, .. }) }
            }
            (RowPress::Remove, ProviderKind::Direct { .. }) => ProvidersAction::RemoveKey(id),
            (RowPress::Remove, ProviderKind::Own { .. }) => ProvidersAction::Remove(id),
        }
    }
}

/// What the page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProvidersProps {
    /// It is not known yet which providers have a key.
    pub is_reading: bool,
    pub new_chat: NewChatView,
    /// The model of this window waits for a membership or money.
    pub needs_credit: bool,
    pub providers: Vec<ProviderRow>,
    /// The file of the endpoints is damaged: none can be saved before it is set aside.
    pub is_damaged: bool,
    /// Some of what is stored of them could not be read: one that is missing here may be there, one that is on may be
    /// switched off.
    pub is_unread: bool,
    pub platform: PlatformProps,
    pub dialog: Option<ProviderDialog>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProvidersAction {
    /// The model new chats start on, as `provider/model`; empty for the platform's recommendation.
    SetNewChatModel(String),
    OpenAccount,
    /// Opens the dialog that adds a provider.
    Add,
    /// Opens the dialog that takes a new key of this provider, which this build knows.
    UpdateKey(ProviderId),
    /// Opens the dialog with this endpoint of the user.
    Edit(ProviderId),
    Switch {
        id: ProviderId,
        is_on: bool,
    },
    /// Forgets the key of a provider this build knows.
    RemoveKey(ProviderId),
    /// Forgets an endpoint of the user, with its key.
    Remove(ProviderId),
    /// Asks the provider whether it answers.
    Test(ProviderId),
    /// Sets the damaged file of the endpoints aside, so that the next one starts a new file.
    Repair,
    /// Asks for the lists of models once more.
    ReadLists,
    /// Empties the search over the models of the platform.
    ClearSearch,
    /// What is added is a key of this provider, or an endpoint of the user.
    Choose(Option<ProviderId>),
    SetProtocol(EndpointProtocol),
    /// Whether the models that were typed read images.
    SetImages(bool),
    /// Asks the provider of the dialog with what was typed and seen.
    TestTyped(FormSeen),
    Save(FormSeen),
    /// Closes the dialog and forgets what was typed into it.
    Close,
}

impl ProvidersAction {
    /// What of the page it was pressed on it counts for. The own services and their keys are the user's, whoever is
    /// signed in, and each is named; the form goes with what was seen of it.
    pub const fn depends_on(&self) -> &'static [DrawnFor] {
        match self {
            Self::SetNewChatModel(_)
            | Self::OpenAccount
            | Self::Add
            | Self::UpdateKey(_)
            | Self::Edit(_)
            | Self::Switch { .. }
            | Self::RemoveKey(_)
            | Self::Remove(_)
            | Self::Test(_)
            | Self::Repair
            | Self::ReadLists
            | Self::ClearSearch
            | Self::Choose(_)
            | Self::SetProtocol(_)
            | Self::SetImages(_)
            | Self::TestTyped(_)
            | Self::Save(_)
            | Self::Close => &[],
        }
    }
}

fn providers(props: &ProvidersProps) -> Node {
    let add = Button::ghost("models/providers-add", Message::ProvidersAdd).xs().icon(IconName::Plus).press(ADD_COMMAND);
    let unread = || SettingRow::new("models/providers-unread", Message::AppRecordUnreadable).alert(true).into();
    let mut rows: Vec<Node> = if props.providers.is_empty() && !props.is_unread {
        let empty = SettingRow::new("models/providers-empty", Message::ProvidersEmpty);
        nodes![empty.description(Message::ProvidersEmptyHint)]
    } else {
        props.providers.iter().enumerate().map(|(row, provider)| provider.view(row)).collect()
    };
    rows.extend(props.is_unread.then(unread));
    SettingGroup::new("models/providers", Message::ProvidersOwnKeys).actions(nodes![add]).children(rows).into()
}

/// Says that the file of the endpoints is damaged, with the button that sets it aside.
fn damaged() -> Node {
    let repair = Button::new("models/custom-repair", Message::ModelsCustomRepair).sm().press(REPAIR_COMMAND);
    InlineNotice::new("models/custom-damaged", Tone::Danger, Message::ModelsCustomDamaged)
        .actions(nodes![repair])
        .into()
}

/// Says why the model of this window waits, with the way to the account.
fn needs_credit() -> Node {
    let account = Button::new("models/open-account", Command::SurfaceAccount.label()).sm();
    let reason = Message::selected_invalid(SelectedInvalidReason::NeedsCredit);
    InlineNotice::new("models/needs-credit", Tone::Warning, reason)
        .actions(nodes![account.press(Command::SurfaceAccount)])
        .into()
}

fn parts(props: &ProvidersProps) -> Vec<Node> {
    let mut parts: Vec<Node> = props.needs_credit.then(needs_credit).into_iter().collect();
    let new_chat = SettingGroup::new("models/new-chat-card", None::<Message>);
    parts.push(new_chat.children(vec![props.new_chat.view()]).into());
    parts.extend(props.is_damaged.then(damaged));
    parts.push(providers(props));
    parts.push(props.platform.view());
    parts.extend(props.dialog.as_ref().map(ProviderDialog::view));
    nodes![Stack::column("models/providers-parts").gap(24).children(parts)]
}

/// What can be set on the page, for a search to find it by.
pub fn contents() -> Vec<Message> {
    vec![Message::SettingsNewChatModelLabel, Message::ProvidersOwnKeys, Message::ProvidersPlatform]
}

pub fn view(props: &ProvidersProps) -> Node {
    let phase = if props.is_reading { Phase::Loading } else { Phase::Ready };
    let page = async_boundary("models/providers-page", phase, || parts(props));
    PageScaffold::new("models/providers-root", Message::SettingsTabModels).centered().children(nodes![page]).into()
}

/// The page action a rendered control asks for, or `None` when the intent is not this page's or does not
/// apply to what is shown.
pub fn intent_action(props: &ProvidersProps, intent: UiIntent) -> Option<FeatureAction> {
    asked_for(props, intent).map(FeatureAction::Providers)
}

fn asked_for(props: &ProvidersProps, intent: UiIntent) -> Option<ProvidersAction> {
    if let Some(action) = props.dialog.as_ref().and_then(|dialog| dialog.action(intent)) {
        return Some(action);
    }
    match intent {
        UiIntent::Command(ADD_COMMAND) => Some(ProvidersAction::Add),
        UiIntent::Command(REPAIR_COMMAND) => Some(ProvidersAction::Repair),
        UiIntent::Command(platform::RETRY_COMMAND) => Some(ProvidersAction::ReadLists),
        UiIntent::Command(platform::CLEAR_SEARCH_COMMAND) => Some(ProvidersAction::ClearSearch),
        UiIntent::Command(id) if id == Command::SurfaceAccount.id_str() => Some(ProvidersAction::OpenAccount),
        UiIntent::Choose { listbox: NEW_CHAT_KEY, index } if props.new_chat.is_usable => {
            props.new_chat.reference(index).map(ProvidersAction::SetNewChatModel)
        }
        UiIntent::Choose { listbox: ROWS_KEY, index } => {
            let (row, press) = (index / RowPress::ALL.len(), index % RowPress::ALL.len());
            Some(props.providers.get(row)?.action(*RowPress::ALL.get(press)?))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests;
