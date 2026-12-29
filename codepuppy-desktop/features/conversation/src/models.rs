//! Which model answers the next message, and how much it thinks before it does.

use codepuppy_contracts::models::{ModelKey, ModelSource, ProviderId, ReasoningVariantId, SelectedInvalidReason};
use codepuppy_ui::components::{
    ChoiceEntry, ChoiceMark, ChoiceMenu, ChoiceRow, ComposerChip, ComposerIcon, ComposerPanel, Mark, PanelNotice,
    PanelSide, SearchField,
};
use codepuppy_ui::{ChoiceLabel, Command, I18nCatalog, Message, Node, Tone, UiIntent, nodes};

use crate::{COMPOSER, PageAction};

/// The model of the next message; it opens the list.
pub const MODEL_BUTTON: &str = "conversation/model";
pub(crate) const TOGGLE_COMMAND: &str = "conversation.models.toggle";
/// The search of the list; the shell routes typed text to it while focused. The one on the page of the models has
/// the same key: a window has only one of them.
pub const MODEL_SEARCH: &str = "models/search";
/// The list. Its rows count through all the groups.
pub const MODELS: &str = "conversation/models";
const ADD_COMMAND: &str = "conversation.models.add";
const TOP_UP_COMMAND: &str = "conversation.models.top-up";
const READ_ACCOUNT_COMMAND: &str = "conversation.models.read-account";
pub(crate) const READ_LISTS_COMMAND: &str = "conversation.models.read-lists";
/// The line that says from when the list is.
const OUTDATED: &str = "conversation/models-outdated";
/// How much the model thinks, and the levels there are.
pub const EFFORT: &str = "conversation/effort";
pub const EFFORTS: &str = "conversation/efforts";

/// The groups of the list, in their order.
const SOURCES: [ModelSource; 3] = [ModelSource::Platform, ModelSource::Byok, ModelSource::Custom];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelView {
    pub key: ModelKey,
    pub name: String,
    /// What its supplier is called, where the user brings the key.
    pub supplier: Option<String>,
    /// The vendor whose mark it has.
    pub vendor: Option<String>,
    /// Whether it thinks before it answers.
    pub thinks: bool,
    /// What it costs beside the others, in words, where the list says it.
    pub price: Option<String>,
    /// Why it cannot be chosen now.
    pub unavailable: Option<SelectedInvalidReason>,
}

impl ModelView {
    fn mark(&self) -> Mark {
        Mark::Provider(self.vendor.clone().unwrap_or_default())
    }
}

/// A provider the user can bring a key for, and has not yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderView {
    pub id: ProviderId,
    pub name: String,
    /// The vendor whose mark it has.
    pub vendor: Option<String>,
    /// The first of its models, if they are known.
    pub model: Option<String>,
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelRowView {
    Model(ModelView),
    /// Its models are listed once it has a key.
    NeedsKey(ProviderView),
}

impl ModelRowView {
    const fn source(&self) -> ModelSource {
        match self {
            Self::Model(model) => model.key.source,
            Self::NeedsKey(_) => ModelSource::Byok,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelsView {
    /// The one that answers the next message.
    pub chosen: Option<ModelView>,
    /// Whether the models are still on their way.
    pub is_loading: bool,
    /// How much `chosen` can be told to think; empty when it cannot be told.
    pub efforts: Vec<ReasoningVariantId>,
    /// How much it is told to; `None` leaves that to it.
    pub effort: Option<ReasoningVariantId>,
    /// Why the platform has no list of its models here, in words, where one is missed.
    pub without_platform: Option<Message>,
    /// The open list; `None` while it is closed.
    pub list: Option<ModelListView>,
}

/// What the models of the platform are paid from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PurseView {
    /// Nobody said yet.
    #[default]
    Reading,
    /// The account service did not say.
    Unread,
    SignedOut,
    /// There is not enough to pay with.
    Empty,
    /// A membership: which one, what is left of it and until when, in words.
    Plan(String),
    /// The money there is, in words.
    Balance(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelListView {
    /// What was typed into the search.
    pub query: String,
    /// What fits it.
    pub rows: Vec<ModelRowView>,
    pub purse: PurseView,
    /// What the prices are measured by, in words.
    pub price_basis: Option<String>,
    /// Whether the models of the platform are still to come.
    pub is_unfetched: bool,
    /// Whose models could not be listed as they are now.
    pub unlisted: Vec<ModelSource>,
    /// From when the list of the platform is and why there is no newer one, in words, where that is worth any.
    pub outdated: Option<String>,
}

impl ModelListView {
    fn of(&self, source: ModelSource) -> impl Iterator<Item = &ModelRowView> {
        self.rows.iter().filter(move |row| row.source() == source)
    }

    /// The rows as they stand one under the other.
    fn in_order(&self) -> impl Iterator<Item = &ModelRowView> {
        SOURCES.into_iter().flat_map(|source| self.of(source))
    }
}

/// What to say at the end of the row of a model that cannot be chosen.
const fn reason(reason: SelectedInvalidReason) -> Message {
    match reason {
        SelectedInvalidReason::NeedsLogin => Message::ModelsListNeedsLogin,
        SelectedInvalidReason::NeedsCredit => Message::ModelsListNeedsCredit,
        SelectedInvalidReason::ProviderGone => Message::ModelsListGone,
    }
}

fn row(row: &ModelRowView, catalog: &I18nCatalog) -> ChoiceRow {
    match row {
        ModelRowView::Model(model) => model_row(model, catalog),
        ModelRowView::NeedsKey(provider) => {
            let mark = Mark::Provider(provider.vendor.clone().unwrap_or_default());
            let row = ChoiceRow::new(provider.name.clone()).mark(ChoiceMark::Vendor(mark)).muted(true);
            let row = row.aside(Message::ModelsListKeyMissing);
            match &provider.model {
                Some(model) => row.id(format!("{model} · {}", provider.name)),
                None => row,
            }
        }
    }
}

fn model_row(model: &ModelView, catalog: &I18nCatalog) -> ChoiceRow {
    let ModelKey { source, provider_id, model_id } = &model.key;
    let id = match source {
        ModelSource::Platform => model_id.as_str().to_owned(),
        ModelSource::Byok | ModelSource::Custom => {
            format!("{} · {}", model_id.as_str(), model.supplier.as_deref().unwrap_or(provider_id.as_str()))
        }
    };
    let row = ChoiceRow::new(model.name.clone()).mark(ChoiceMark::Vendor(model.mark())).id(id);
    // What it costs is there to compare also where it cannot be chosen now.
    let aside = [model.unavailable.map(|why| catalog.text(reason(why)).to_owned()), model.price.clone()];
    let aside: Vec<String> = aside.into_iter().flatten().collect();
    let aside = (!aside.is_empty()).then(|| ChoiceLabel::Text(aside.join(" · ")));
    let row = row.dot(model.thinks.then_some(Message::ModelsBadgeReasoning)).aside(aside);
    match model.unavailable {
        None => row,
        Some(SelectedInvalidReason::NeedsLogin) => row.muted(true).press(Command::AccountSignIn),
        Some(SelectedInvalidReason::NeedsCredit) => row.muted(true).press(TOP_UP_COMMAND),
        Some(SelectedInvalidReason::ProviderGone) => row.enabled(false),
    }
}

/// `notice` with the button that asks for the lists again.
fn asked_again(notice: PanelNotice) -> PanelNotice {
    let key = format!("{}-again", notice.key);
    notice.action(key, Message::CommonRetry, READ_LISTS_COMMAND)
}

/// The models of `source` under its name, with what there is to know where they are not all there.
fn group(view: &ModelListView, source: ModelSource, catalog: &I18nCatalog) -> Vec<ChoiceEntry> {
    let rows = view.of(source).map(|shown| row(shown, catalog).into());
    let name = Message::model_source(source).into();
    let of_platform = source == ModelSource::Platform;
    let missing = (of_platform && view.is_unfetched)
        .then(|| ChoiceEntry::Empty(Message::ModelsListUnfetched.into(), Message::ModelsListUnfetchedHint.into()));
    let mut entries: Vec<ChoiceEntry> = missing.into_iter().chain(rows).collect();
    if view.unlisted.contains(&source) {
        let key = if of_platform { "conversation/models-platform" } else { "conversation/models-own" };
        let notice = asked_again(PanelNotice::new(key, Tone::Neutral, Message::ModelsListUnlisted));
        entries.insert(0, ChoiceEntry::Lacking(name, notice.into()));
    } else if !entries.is_empty() {
        let basis = view.price_basis.clone().filter(|_| of_platform);
        entries.insert(0, ChoiceEntry::Title(name, basis.map(ChoiceLabel::Text)));
    }
    entries
}

fn list(view: &ModelListView, chosen: Option<&ModelView>, is_loading: bool, catalog: &I18nCatalog) -> ChoiceMenu {
    let mut entries: Vec<ChoiceEntry> = SOURCES.into_iter().flat_map(|source| group(view, source, catalog)).collect();
    if view.rows.is_empty() {
        let none = if is_loading { Message::ModelsListLoading } else { Message::ModelsListNone };
        entries.push(ChoiceEntry::Note(none.into()));
    }
    let is_chosen = |row: &ModelRowView| match row {
        ModelRowView::Model(model) => chosen.is_some_and(|chosen| chosen.key == model.key),
        ModelRowView::NeedsKey(_) => false,
    };
    let chosen = view.in_order().position(is_chosen);
    ChoiceMenu::new(MODELS, Message::ModelsListLabel, entries, chosen)
}

/// What the models of the platform are paid from, and what helps where that is not enough.
fn purse(view: &PurseView) -> PanelNotice {
    let (tone, words): (_, ChoiceLabel) = match view {
        PurseView::Reading => (Tone::Neutral, Message::ModelsPurseReading.into()),
        PurseView::Unread => (Tone::Danger, Message::ModelsPurseUnread.into()),
        PurseView::SignedOut => (Tone::Warning, Message::ModelsPreflightNeedsLogin.into()),
        PurseView::Empty => (Tone::Warning, Message::ModelsPurseEmpty.into()),
        PurseView::Plan(words) => (Tone::Success, words.clone().into()),
        PurseView::Balance(words) => (Tone::Neutral, words.clone().into()),
    };
    let notice = PanelNotice::new("conversation/models-purse", tone, words);
    match view {
        PurseView::Unread => {
            notice.action("conversation/models-read-account", Message::CommonRetry, READ_ACCOUNT_COMMAND)
        }
        PurseView::SignedOut => {
            notice.action("conversation/models-sign-in", Command::AccountSignIn.label(), Command::AccountSignIn)
        }
        _ => notice,
    }
}

/// The model of the next message with the list it opens.
pub(crate) fn chosen(view: &ModelsView, is_first: bool, catalog: &I18nCatalog) -> Node {
    let words = match &view.chosen {
        Some(model) => model.name.clone(),
        None if view.is_loading => catalog.text(Message::ComposerModelLoading).to_owned(),
        None => catalog.text(Message::ModelsPickerOpen).to_owned(),
    };
    let tip = format!("{} · {words}", catalog.text(Message::ModelsPickerOpen));
    let mark = view.chosen.as_ref().map_or(Mark::Provider(String::new()), ModelView::mark);
    let chip = ComposerChip::new(MODEL_BUTTON, words).vendor(mark).tip(tip).cut().arrow();
    let panel = ComposerPanel::new(chip, COMPOSER).under(is_first).side(PanelSide::End).least(374);
    let panel = panel.open(view.list.is_some(), TOGGLE_COMMAND);
    let Some(open) = &view.list else { return panel.into() };
    let search = SearchField::new(MODEL_SEARCH, Message::ModelsSearchLabel, open.query.clone()).in_panel();
    let add = ChoiceRow::action(Message::ModelsListAdd, ADD_COMMAND);
    let add = ChoiceMenu::new("conversation/models-more", Message::ModelsListAdd, [add], None);
    let outdated = open.outdated.clone().map(|words| asked_again(PanelNotice::new(OUTDATED, Tone::Neutral, words)));
    panel
        .head(nodes![search.placeholder(Message::ModelsListSearch), purse(&open.purse)])
        .children(nodes![list(open, view.chosen.as_ref(), view.is_loading, catalog)])
        .foot(std::iter::once(add.into()).chain(outdated.map(|line| line.foot().into())).collect())
        .into()
}

/// The words of the level that holds.
pub(crate) fn effort_words(view: &ModelsView) -> ChoiceLabel {
    match &view.effort {
        _ if view.efforts.is_empty() => "—".to_owned().into(),
        Some(level) => level.as_str().to_owned().into(),
        None => Message::ComposerDefault.into(),
    }
}

/// Why the model cannot be told how much to think.
pub(crate) fn no_effort(view: &ModelsView) -> Option<Message> {
    match &view.chosen {
        _ if !view.efforts.is_empty() => None,
        Some(_) => Some(Message::ComposerEffortNone),
        None if view.is_loading => Some(Message::ComposerEffortLoading),
        None => Some(Message::ComposerEffortNeedsModel),
    }
}

/// How much the model thinks, with the levels there are.
pub(crate) fn effort(view: &ModelsView, is_first: bool, catalog: &I18nCatalog) -> Node {
    let missing = no_effort(view);
    let chip = ComposerChip::new(EFFORT, effort_words(view)).icon(ComposerIcon::Effort).arrow();
    let chip = chip.tip(missing.unwrap_or(Message::ComposerEffort)).muted(missing.is_some());
    let panel = |least| ComposerPanel::new(chip, COMPOSER).under(is_first).side(PanelSide::End).least(least);
    let name = view.chosen.as_ref().map(|model| model.name.as_str());
    let entries: Vec<ChoiceEntry> = match (name, missing) {
        (Some(name), None) => {
            let by_model = ChoiceRow::new(Message::ComposerDefault).detail(Message::ComposerEffortByModel);
            let levels = view.efforts.iter().map(|level| ChoiceRow::new(level.as_str().to_owned()));
            let title = ChoiceEntry::Title(catalog.filled(Message::ComposerEffortOf, name).into(), None);
            std::iter::once(title).chain(std::iter::once(by_model).chain(levels).map(ChoiceEntry::from)).collect()
        }
        (Some(name), Some(_)) => vec![
            ChoiceEntry::Title(Message::ComposerEffort.into(), None),
            ChoiceEntry::Note(catalog.filled(Message::ComposerEffortNoneHint, name).into()),
        ],
        (None, _) => vec![ChoiceEntry::Title(missing.unwrap_or(Message::ComposerEffort).into(), None)],
    };
    let chosen = view
        .effort
        .as_ref()
        .map_or(Some(0), |level| view.efforts.iter().position(|known| known == level).map(|index| index + 1));
    let menu = ChoiceMenu::new(EFFORTS, Message::ComposerEffort, entries, chosen);
    panel(if missing.is_none() { 170 } else { 260 }).children(nodes![menu]).into()
}

/// What a press on them asks for.
pub(crate) fn intent_action(view: &ModelsView, intent: UiIntent) -> Option<PageAction> {
    match intent {
        UiIntent::Command(TOGGLE_COMMAND) => Some(PageAction::ToggleModels),
        UiIntent::Command(ADD_COMMAND) => Some(PageAction::AddProvider),
        UiIntent::Command(TOP_UP_COMMAND) => Some(PageAction::TopUp),
        UiIntent::Command(READ_ACCOUNT_COMMAND) => Some(PageAction::ReadAccount),
        UiIntent::Command(READ_LISTS_COMMAND) => Some(PageAction::ReadLists),
        UiIntent::Command(_) if view.list.is_some() => {
            (intent.command()? == Command::AccountSignIn).then_some(PageAction::SignIn)
        }
        UiIntent::Choose { listbox: MODELS, index } => match view.list.as_ref()?.in_order().nth(index)? {
            ModelRowView::Model(model) => {
                model.unavailable.is_none().then(|| PageAction::SelectModel(model.key.clone()))
            }
            ModelRowView::NeedsKey(provider) => Some(PageAction::EnterKey(provider.id.clone())),
        },
        UiIntent::Choose { listbox: EFFORTS, index } if !view.efforts.is_empty() => match index.checked_sub(1) {
            None => Some(PageAction::SelectEffort(None)),
            Some(level) => view.efforts.get(level).cloned().map(|level| PageAction::SelectEffort(Some(level))),
        },
        _ => None,
    }
}
