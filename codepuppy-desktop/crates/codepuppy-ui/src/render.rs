//! Renders the declarative [`Node`] trees that feature pages build into real Rune elements.
//! Messages resolve through the [`I18nCatalog`]; presses become [`UiIntent`]s handed to the
//! caller's dispatcher, so pages stay free of Rune and of state mutation.

use std::rc::Rc;

use rune::{El, col, row, text};

use crate::commands::Command;
use crate::i18n::I18nCatalog;
use crate::theme::{DesktopTheme, Tone};
use crate::widgets::{BannerRole, action_button, composer_box, info_banner, switch_control};
use crate::{Choice, ChoiceLabel, Node, Role};

/// What a press on a rendered node asks the application to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum UiIntent {
    /// Run the command a button or switch names.
    Command(&'static str),
    /// Pick the choice at `index` of the listbox keyed `listbox`.
    Choose { listbox: &'static str, index: usize },
}

impl UiIntent {
    /// The closed command a `Command` intent names, if it is one of the desktop's commands.
    pub fn command(&self) -> Option<Command> {
        match self {
            Self::Command(id) => Command::from_id_str(id),
            Self::Choose { .. } => None,
        }
    }
}

/// Catalog and theme a tree renders with.
#[derive(Clone, Copy, Debug)]
pub struct RenderContext<'a> {
    pub catalog: &'a I18nCatalog,
    pub theme: &'a DesktopTheme,
}

/// The text a choice shows in `catalog`'s locale.
pub fn choice_text(choice: &Choice, catalog: &I18nCatalog) -> String {
    match &choice.label {
        ChoiceLabel::Message(message) => catalog.text_or_key(message).to_owned(),
        ChoiceLabel::Text(text) => text.clone(),
    }
}

/// Key of the option at `index` of a listbox. Choices that share a key get the index appended
/// so siblings stay unique.
pub fn option_key(choices: &[Choice], index: usize) -> String {
    let Some(choice) = choices.get(index) else { return String::new() };
    let shared = choices.iter().filter(|other| other.key == choice.key).count() > 1;
    if shared { format!("{}#{index}", choice.key) } else { choice.key.to_owned() }
}

/// Renders `node`; presses call `dispatch` with the intent.
pub fn render_node<S, F>(node: &Node, context: RenderContext<'_>, dispatch: F) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    render_with(node, &context, &Rc::new(dispatch))
}

fn render_with<S, F>(node: &Node, context: &RenderContext<'_>, dispatch: &Rc<F>) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    let theme = context.theme;
    let palette = &theme.palette;
    let type_scale = &theme.typography;
    let say = |message: &'static str| context.catalog.text_or_key(message);
    match node {
        Node::Column { key, children } => col()
            .key(*key)
            .w_full()
            .gap(theme.space(3))
            .children(children.iter().map(|child| render_with(child, context, dispatch))),
        Node::Heading { key, message } => text(say(message))
            .key(*key)
            .role(Role::Heading.aria())
            .font(type_scale.strong(type_scale.heading))
            .color(palette.text_primary.color()),
        Node::Text { key, text: content } => text(content.clone())
            .key(*key)
            .font(type_scale.regular(type_scale.body))
            .color(palette.text_primary.color())
            .wrap(),
        Node::Notice { key, message } => info_banner(key, BannerRole::Status, say(message), "", Tone::Info, theme),
        Node::Alert { key, message } => info_banner(key, BannerRole::Alert, say(message), "", Tone::Warning, theme),
        Node::Button { key, message, command, enabled } => {
            let dispatch = Rc::clone(dispatch);
            let command = *command;
            action_button(key, say(message), *enabled, true, theme, move |state: &mut S| {
                dispatch(state, UiIntent::Command(command));
            })
        }
        Node::Switch { key, message, on, command } => {
            let dispatch = Rc::clone(dispatch);
            let command = *command;
            switch_control(key, say(message), *on, theme, move |state: &mut S| {
                dispatch(state, UiIntent::Command(command));
            })
        }
        Node::Listbox { key, message, choices } => {
            col().key(*key).role(Role::Listbox.aria()).label(say(message)).w_full().gap(theme.space(1)).children(
                choices.iter().enumerate().map(|(index, choice)| {
                    let label = choice_text(choice, context.catalog);
                    listbox_option(key, &option_key(choices, index), index, choice, label, theme, dispatch)
                }),
            )
        }
        Node::Textbox { key, message, value, preedit } => {
            composer_box(key, say(message), value, preedit.as_deref(), "", theme)
        }
    }
}

#[allow(clippy::too_many_arguments, reason = "one rendered option is these facts together")]
fn listbox_option<S, F>(
    listbox: &'static str,
    key: &str,
    index: usize,
    choice: &Choice,
    label: String,
    theme: &DesktopTheme,
    dispatch: &Rc<F>,
) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    let palette = &theme.palette;
    let type_scale = &theme.typography;
    let (fill, ink) = match (choice.enabled, choice.selected) {
        (false, _) => (palette.panel_background, palette.text_disabled),
        (true, true) => (palette.accent_subtle, palette.accent),
        (true, false) => (palette.panel_background, palette.text_primary),
    };
    let option = row()
        .key(key)
        .role(Role::Option.aria())
        .label(label.clone())
        .focusable(true)
        .a11y_selected(choice.selected)
        .disabled(!choice.enabled)
        .w_full()
        .padding(theme.space(2))
        .radius(theme.radius())
        .fill(fill.color())
        .child(text(label).font(type_scale.regular(type_scale.body)).color(ink.color()).a11y_hidden());
    if choice.enabled {
        let dispatch = Rc::clone(dispatch);
        option.on_press(move |state: &mut S| dispatch(state, UiIntent::Choose { listbox, index }))
    } else {
        option
    }
}
