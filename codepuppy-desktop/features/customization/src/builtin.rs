//! The abilities the engine brings itself, at the end of what is installed: its commands among the skills and its
//! agents among the agents. The user hides them, switches them off or puts words of their own in place of theirs.

use codepuppy_ui::IconName;
use codepuppy_ui::components::{
    AlertDialog, Button, Dialog, DialogSize, DirectoryRow, Glyph, IconButton, LogoSize, Mark, Menu, MenuItem, TextArea,
};

use super::*;

const HIDE: &str = "customization/builtin-hide";
const BAN: &str = "customization/builtin-disable";
const REWRITE: &str = "customization/builtin-rewrite";
const ASK_DEFAULTS: &str = "customization.builtin.defaults.ask";
const DEFAULTS: &str = "customization.builtin.defaults";
const BAN_DEFAULT: &str = "customization.builtin.disable-default";
const SAVE: &str = "customization.builtin.save";
/// The field of the words the user puts in place of those of an ability, and the button that saves them.
pub const BUILTIN_TEXT_KEY: &str = "customization/builtin-text";
pub const BUILTIN_SAVE_KEY: &str = "customization/builtin-save";
/// The agent an engine works with unless it is told another: its end is asked about.
const DEFAULT_AGENT: &str = "build";

/// An ability of the engine by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Builtin {
    Agent(String),
    Command(String),
}

impl Builtin {
    /// What the page calls it.
    fn shown(&self) -> String {
        match self {
            Self::Agent(name) => name.clone(),
            Self::Command(name) => format!("/{name}"),
        }
    }

    /// What it does, on its card.
    fn description(&self) -> Message {
        match self {
            Self::Command(_) => Message::CustomizationCommandKind,
            Self::Agent(name) => match name.as_str() {
                DEFAULT_AGENT => Message::CustomizationAgentBuild,
                "explore" => Message::CustomizationAgentExplore,
                "plan" => Message::CustomizationAgentPlan,
                _ => Message::CustomizationAgentGeneral,
            },
        }
    }
}

/// An ability of the engine, and what the user changed about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltinView {
    pub ability: Builtin,
    pub is_hidden: bool,
    pub is_disabled: bool,
    /// What the user wrote in place of its own words.
    pub text: Option<String>,
}

/// What a press changes about the abilities of the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BuiltinChange {
    Hide {
        agent: String,
        is_hidden: bool,
    },
    Disable {
        agent: String,
        is_disabled: bool,
    },
    /// Empty words bring back its own.
    Rewrite {
        ability: Builtin,
        text: String,
    },
    /// All of them are as they came.
    Defaults,
}

/// The key of the card of an ability; the button of its menu has it with `:menu` after it.
pub fn builtin_key(ability: &Builtin) -> String {
    match ability {
        Builtin::Agent(name) => format!("customization/builtin/agent:{name}"),
        Builtin::Command(name) => format!("customization/builtin/command:{name}"),
    }
}

/// What a search finds it by.
pub(crate) fn words(props: &ViewProps, at: usize) -> Option<String> {
    props.builtin.get(at).map(|own| own.ability.shown())
}

pub(crate) fn card(props: &ViewProps, at: usize) -> Option<Node> {
    let own = props.builtin.get(at)?;
    let say = props.catalog_of();
    let (key, name) = (builtin_key(&own.ability), own.ability.shown());
    let changed = [
        (own.is_hidden, Message::CustomizationIsHidden),
        (own.is_disabled, Message::CustomizationIsBanned),
        (own.text.is_some(), Message::CustomizationIsRewritten),
    ];
    let changed: Vec<&str> =
        changed.into_iter().filter(|(is_so, _)| *is_so).map(|(_, word)| say.text_or_key(word.key())).collect();
    let description: ChoiceLabel =
        if changed.is_empty() { own.ability.description().into() } else { changed.join(" · ").into() };

    let label = say.filled(Message::CustomizationManageNamed, &name);
    let mut menu = Menu::new(IconButton::new(format!("{key}:menu"), IconName::More, label).sm());
    menu = match &own.ability {
        Builtin::Command(_) => {
            let is_first = own.text.is_none();
            let edit = if is_first { Message::CustomizationRewrite } else { Message::CustomizationRewriteAgain };
            menu.item(MenuItem::new(edit).press((REWRITE, at)))
        }
        Builtin::Agent(_) => {
            let hide = if own.is_hidden { Message::CustomizationUnhide } else { Message::CustomizationHide };
            let ban = if own.is_disabled { Message::CustomizationEnable } else { Message::CustomizationBan };
            menu.item(MenuItem::new(hide).press((HIDE, at)))
                .item(MenuItem::new(ban).press((BAN, at)))
                .item(MenuItem::new(Message::CustomizationRewrite).press((REWRITE, at)))
                .separator()
                .item(MenuItem::new(Message::CustomizationDefaults).danger().press(ASK_DEFAULTS))
        }
    };
    let logo = Glyph::new(format!("{key}:logo"), Mark::Letters(name.clone())).framed(LogoSize::Medium).quiet();
    let from = card::source(format!("{key}:from"), Message::CustomizationBuiltin);
    let row = DirectoryRow::new(key, name).description(description).dimmed(own.is_hidden || own.is_disabled);
    Some(row.lead(nodes![logo]).badge(vec![from]).actions(nodes![menu]).into())
}

/// Where the user puts words of their own in place of those of the ability at `at`.
pub(crate) fn rewrite(props: &ViewProps, at: usize) -> Option<Node> {
    let own = props.builtin.get(at)?;
    let title = props.catalog_of().filled(Message::CustomizationRewriteNamed, &own.ability.shown());
    let (label, hint) = match own.ability {
        Builtin::Command(_) => (Message::CustomizationTemplate, Message::CustomizationTemplateHint),
        Builtin::Agent(_) => (Message::CustomizationAgentText, Message::CustomizationAgentTextHint),
    };
    let text = TextArea::new(BUILTIN_TEXT_KEY, label, props.builtin_text.clone()).rows(8).placeholder(hint);
    let cancel = Button::ghost("customization/builtin-cancel", Message::CommonCancel).press(CLOSE_DIALOG);
    let save = Button::primary(BUILTIN_SAVE_KEY, Message::CustomizationRewriteSave).press(SAVE);
    let dialog = Dialog::new("customization/builtin", title).size(DialogSize::Large).close(CLOSE_DIALOG);
    Some(dialog.children(nodes![text]).footer(nodes![cancel, save]).into())
}

pub(crate) fn ask_ban() -> Node {
    let (title, detail) = (Message::CustomizationBanDefault, Message::CustomizationBanDefaultDetail);
    let ask = AlertDialog::new("customization/builtin-disable-default", title, detail).danger().cancel(CLOSE_DIALOG);
    ask.confirm(Message::CustomizationBan, BAN_DEFAULT).into()
}

pub(crate) fn ask_defaults() -> Node {
    let (title, detail) = (Message::CustomizationDefaultsAsk, Message::CustomizationDefaultsDetail);
    let ask = AlertDialog::new("customization/builtin-defaults", title, detail).danger().cancel(CLOSE_DIALOG);
    ask.confirm(Message::CustomizationDefaults, DEFAULTS).into()
}

/// What a press on a card, or in one of the dialogs, asks for.
pub(crate) fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    let agent = |at: usize| {
        let own = props.builtin.get(at)?;
        let Builtin::Agent(name) = &own.ability else { return None };
        Some((name.clone(), own))
    };
    let change = match intent {
        UiIntent::Choose { listbox: HIDE, index } => {
            let (agent, own) = agent(index)?;
            BuiltinChange::Hide { agent, is_hidden: !own.is_hidden }
        }
        UiIntent::Choose { listbox: BAN, index } => {
            let (agent, own) = agent(index)?;
            if agent == DEFAULT_AGENT && !own.is_disabled {
                return Some(FeatureAction::Open(PageDialog::DisableDefault));
            }
            BuiltinChange::Disable { agent, is_disabled: !own.is_disabled }
        }
        UiIntent::Choose { listbox: REWRITE, index } => {
            return props.builtin.get(index).map(|_| FeatureAction::Open(PageDialog::Rewrite(index)));
        }
        UiIntent::Command(ASK_DEFAULTS) => return Some(FeatureAction::Open(PageDialog::Defaults)),
        UiIntent::Command(DEFAULTS) => BuiltinChange::Defaults,
        UiIntent::Command(BAN_DEFAULT) => {
            BuiltinChange::Disable { agent: String::from(DEFAULT_AGENT), is_disabled: true }
        }
        UiIntent::Command(SAVE) => {
            let Some(PageDialog::Rewrite(at)) = props.dialog else { return None };
            let ability = props.builtin.get(at)?.ability.clone();
            BuiltinChange::Rewrite { ability, text: props.builtin_text.clone() }
        }
        _ => return None,
    };
    Some(FeatureAction::ChangeBuiltin(change))
}
