//! The model new chats start with: a preference whose row stands on the page of the models.

use codepuppy_contracts::models::SelectedInvalidReason;
use codepuppy_ui::components::{Badge, Item, SaveStatus, Select, SettingGroup, SettingRow};
use codepuppy_ui::{Message, Node, Tone, UiIntent, nodes};

use crate::FeatureAction;

/// The list the model is chosen from.
pub const NEW_CHAT_KEY: &str = "settings/new-chat";
/// Why the chosen one cannot be used now.
pub const UNAVAILABLE_KEY: &str = "settings/new-chat-unavailable";

/// A model that can be chosen, as the models domain lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelOption {
    /// `provider/model`, the persisted form.
    pub reference: String,
    pub name: String,
    /// Why it cannot be used now, as the model picker and a refused send say it; `None` when it can.
    pub unavailable: Option<SelectedInvalidReason>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChatModel {
    /// The one that is saved: `provider/model`, or empty for the model the platform recommends. `None` while
    /// the settings cannot be read.
    pub saved: Option<String>,
    pub options: Vec<ModelOption>,
    /// Why the last change was not saved.
    pub refused: Option<Message>,
}

/// The card with the row. One that is saved and not listed any more is shown all the same, and nothing takes
/// its place.
pub fn view(props: &NewChatModel) -> Node {
    let saved = props.saved.as_deref().unwrap_or_default();
    let listed = props.options.iter().position(|option| option.reference == saved);
    let gone = (!saved.is_empty() && listed.is_none())
        .then(|| Item::new(saved.split_once('/').map_or(saved, |(_, model)| model).to_owned()).enabled(false));
    let names = props.options.iter().map(|option| Item::new(option.name.clone()));
    let items = [Item::new(Message::SettingsNewChatModelAutomatic)].into_iter().chain(names).chain(gone);
    let chosen = if saved.is_empty() { 0 } else { 1 + listed.unwrap_or(props.options.len()) };
    let label = Message::SettingsNewChatModelLabel;
    let select = Select::new(NEW_CHAT_KEY, label, items, chosen).label_hidden().width(240);
    // It stays the user's choice while it cannot be used; the row says why, in the words of the model picker.
    let reason = listed.and_then(|index| props.options.get(index)?.unavailable);
    let badge = reason.map(|why| Badge::new(UNAVAILABLE_KEY, Message::selected_invalid(why)).tone(Tone::Warning));
    let row = SettingRow::new("settings/new-chat:row", label)
        .badge(badge.into_iter().map(Node::from).collect())
        .control(nodes![select.enabled(props.saved.is_some())]);
    let row = match props.refused {
        Some(why) => row.status(SaveStatus::Error).error(why),
        None => row,
    };
    SettingGroup::new("settings/new-chat-card", None::<Message>).children(nodes![row]).into()
}

/// What a choice in the row asks for, or `None` when the intent is of something else.
pub fn intent_action(props: &NewChatModel, intent: UiIntent) -> Option<FeatureAction> {
    let UiIntent::Choose { listbox: NEW_CHAT_KEY, index } = intent else { return None };
    props.saved.as_ref()?;
    let reference = match index.checked_sub(1) {
        Some(index) => props.options.get(index)?.reference.clone(),
        None => String::new(),
    };
    Some(FeatureAction::SetNewChatModel(reference))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_ui::ChoiceLabel;

    use super::*;

    fn props(saved: Option<&str>, unavailable: Option<SelectedInvalidReason>) -> NewChatModel {
        let option = |reference: &str, name: &str| ModelOption {
            reference: reference.to_owned(),
            name: name.to_owned(),
            unavailable,
        };
        NewChatModel {
            saved: saved.map(str::to_owned),
            options: vec![option("codepuppy/pro", "Pro"), option("lab/flash", "Flash")],
            refused: None,
        }
    }

    fn choose(props: &NewChatModel, index: usize) -> Option<FeatureAction> {
        intent_action(props, UiIntent::Choose { listbox: NEW_CHAT_KEY, index })
    }

    #[test]
    fn the_first_choice_is_automatic_and_the_others_are_the_models() {
        let props = props(Some("lab/flash"), None);
        let page = view(&props);
        let list = page.component::<Select>(NEW_CHAT_KEY).unwrap();
        assert_eq!((list.items.len(), list.chosen, list.is_usable()), (3, Some(2), true));
        for (index, saved) in ["", "codepuppy/pro", "lab/flash"].into_iter().enumerate() {
            assert_eq!(choose(&props, index), Some(FeatureAction::SetNewChatModel(saved.to_owned())));
        }
        assert_eq!(choose(&props, 3), None);
        assert_eq!(intent_action(&props, UiIntent::Choose { listbox: "settings/theme", index: 0 }), None);
    }

    #[test]
    fn a_saved_model_that_is_not_listed_any_more_is_shown_and_not_offered() {
        let props = props(Some("gone/old-one"), None);
        let page = view(&props);
        let list = page.component::<Select>(NEW_CHAT_KEY).unwrap();
        let shown = &list.items[list.chosen.unwrap()];
        assert_eq!((&shown.label, shown.is_usable()), (&ChoiceLabel::from("old-one".to_owned()), false));
        assert_eq!(choose(&props, 3), None);
    }

    #[test]
    fn the_saved_model_that_cannot_be_used_says_why_and_stays_the_choice() {
        use SelectedInvalidReason as Reason;
        assert!(view(&props(Some("lab/flash"), None)).find(UNAVAILABLE_KEY).is_none());
        for reason in [Reason::NeedsLogin, Reason::NeedsCredit, Reason::ProviderGone] {
            let props = props(Some("lab/flash"), Some(reason));
            let page = view(&props);
            let badge = page.component::<Badge>(UNAVAILABLE_KEY).unwrap();
            assert_eq!(badge.label, ChoiceLabel::from(Message::selected_invalid(reason)));
            assert_eq!(page.component::<Select>(NEW_CHAT_KEY).unwrap().chosen, Some(2));
            assert!(choose(&props, 1).is_some());
        }
    }

    #[test]
    fn nothing_can_be_chosen_while_the_settings_cannot_be_read_and_a_refused_change_says_why() {
        let unread = props(None, None);
        assert!(!view(&unread).component::<Select>(NEW_CHAT_KEY).unwrap().is_usable());
        assert_eq!(choose(&unread, 1), None);
        let refused = NewChatModel { refused: Some(Message::AppDataNoPermission), ..props(Some(""), None) };
        let page = view(&refused);
        let row = page.component::<SettingRow>("settings/new-chat:row").unwrap();
        assert_eq!((row.status, &row.error), (SaveStatus::Error, &Some(Message::AppDataNoPermission.into())));
    }
}
