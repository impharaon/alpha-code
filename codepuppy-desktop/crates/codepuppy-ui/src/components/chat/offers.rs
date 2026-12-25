//! The list of commands and of what can be mentioned, over the composer while a `/` or an `@` is typed.

use rune::{El, Icon, ScrollSpec, col, el, row};

use super::super::draw::{Draw, over_window, popup_ground, rest, wrapping_row};
use super::super::item::{ListKey, item_key};
use super::super::layout::{TextSize, Weight};
use super::super::popup::{Hung, Place};
use super::super::{ChoiceLabel, Fact, NodeKey, OptionalLabel, Part, Role, Width};
use super::composer::{Anchor, composer_anchor, composer_width};
use crate::i18n::Message;
use crate::icons::stroked;
use crate::theme::Swatch;
use crate::tokens::{leading, radius};

/// How high the list is at most.
const HIGHEST: f32 = 380.0;

/// What a line of an [`OfferList`] adds to the message or does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OfferIcon {
    /// A command of the application.
    Command,
    Skill,
    /// A command of the project.
    Project,
    /// A command of a connector.
    Connector,
    Agent,
    File,
    /// Something a connector has to read.
    Resource,
    Attach,
    Terminal,
    /// A way to work: planning, an agent of the user.
    Mode,
    Extensions,
}

/// A drawing on the grid of 16 the commands have.
macro_rules! small {
    ($id:literal, $path:literal) => {
        Icon {
            name: $id,
            view: 16.0,
            body: concat!(
                "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" ",
                "stroke-width=\"1.5\"><path d=\"",
                $path,
                "\"/></g>"
            ),
        }
    };
}

static COMMAND: Icon = small!("offer-command", "M3 4.5 6.5 8 3 11.5M8.5 12H13");
static SKILL: Icon = small!("offer-skill", "M8 1.8l1.6 4.1 4.1 1.6-4.1 1.6L8 13.2 6.4 9.1 2.3 7.5l4.1-1.6z");
static PROJECT: Icon =
    small!("offer-project", "M1.8 4.2c0-.6.4-1 1-1h3.4l1.4 1.6h5.6c.6 0 1 .4 1 1v6c0 .6-.4 1-1 1H2.8c-.6 0-1-.4-1-1z");
static CONNECTOR: Icon = small!("offer-connector", "M6 2v3.2M10 2v3.2M4.5 5.2h7v2.6a3.5 3.5 0 0 1-7 0zM8 11.3V14");
static AGENT: Icon = stroked!(
    "offer-agent",
    "1.8",
    r#"<path d="M8.4 12a3.6 3.6 0 1 0 7.2 0 3.6 3.6 0 1 0-7.2 0M15.6 8.5v4.8a2.6 2.6 0 0 0 5.2 0V12a8.8 8.8 0 1 0-3.5 7"/>"#
);
static FILE: Icon = stroked!(
    "offer-file",
    "1.8",
    r#"<path d="M14 3.5H7a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8.5ZM14 3.5v5h5"/>"#
);
static EXTENSIONS: Icon =
    stroked!("offer-extensions", "1.8", r#"<path d="M9 3.5V8M15 3.5V8M6.5 8h11v3.5a5.5 5.5 0 0 1-11 0ZM12 17v3.5"/>"#);
static ATTACH: Icon = stroked!(
    "offer-attach",
    "1.8",
    r#"<path d="m20 11.5-8 8a5 5 0 0 1-7-7l8.5-8.5a3.3 3.3 0 0 1 4.7 4.7L9.7 17.2a1.7 1.7 0 0 1-2.4-2.4l7.5-7.5"/>"#
);
static TERMINAL: Icon = stroked!("offer-terminal", "1.8", r#"<path d="m5.5 8 4 4-4 4M12 16.5h6.5"/>"#);
static MODE: Icon = stroked!(
    "offer-mode",
    "1.8",
    r#"<path d="M10.5 6.5H20M10.5 12H20M10.5 17.5H20M4 6.5l1.4 1.4L8 5.3M4 12l1.4 1.4L8 10.8M4 17.5l1.4 1.4L8 16.3"/>"#
);

impl OfferIcon {
    pub(super) fn drawn(self, ink: Swatch) -> El {
        let drawing = match self {
            Self::Command => &COMMAND,
            Self::Skill => &SKILL,
            Self::Project => &PROJECT,
            Self::Connector => &CONNECTOR,
            Self::Agent => &AGENT,
            Self::File => &FILE,
            Self::Resource | Self::Extensions => &EXTENSIONS,
            Self::Attach => &ATTACH,
            Self::Terminal => &TERMINAL,
            Self::Mode => &MODE,
        };
        rune::icon(drawing, 16.0).color(ink.color()).shrink_by(0.0).a11y_hidden()
    }
}

/// How the name of a line of an [`OfferList`] is written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OfferLook {
    /// An action, or something with a name.
    #[default]
    Name,
    /// What is typed: `/review`, `@explore`.
    Typed,
    /// The path of a file, which is the whole line.
    Path,
}

/// One line of an [`OfferList`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OfferRow {
    pub name: String,
    pub icon: OfferIcon,
    pub look: OfferLook,
    pub detail: String,
    pub tag: Option<ChoiceLabel>,
    pub is_tag_own: bool,
    pub is_enabled: bool,
}

impl OfferRow {
    pub fn new(icon: OfferIcon, name: impl Into<String>, look: OfferLook) -> OfferRow {
        OfferRow {
            name: name.into(),
            icon,
            look,
            detail: String::new(),
            tag: None,
            is_tag_own: false,
            is_enabled: true,
        }
    }

    with! {
        /// What it does, on the same line.
        fn detail(words: impl Into<String>) => detail = words.into();
        /// Where it comes from, at the end.
        fn tag(words: impl Into<OptionalLabel>) => tag = words.into().0;
        /// The tag is that of something the user added.
        fn own() => is_tag_own = true;
        fn enabled(is_enabled: bool) => is_enabled = is_enabled;
    }
}

/// The lines of one kind.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OfferGroup {
    pub title: ChoiceLabel,
    pub hint: Option<ChoiceLabel>,
    pub rows: Vec<OfferRow>,
}

impl OfferGroup {
    pub fn new(title: impl Into<ChoiceLabel>, rows: Vec<OfferRow>) -> OfferGroup {
        OfferGroup { title: title.into(), hint: None, rows }
    }

    with! {
        /// What there is to know under its title.
        fn hint(words: impl Into<OptionalLabel>) => hint = words.into().0;
    }
}

/// The list a composer opens while a `/` or an `@` is typed. The keyboard stays in the text: the page moves the
/// mark with the arrow keys and picks with Return.
///
/// The line at an index, counted through all groups, arrives as [`crate::UiIntent::Choose`] with the key of
/// the list.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct OfferList {
    pub key: ListKey,
    pub label: ChoiceLabel,
    pub composer: NodeKey,
    pub groups: Vec<OfferGroup>,
    pub marked: usize,
    pub hint: Option<ChoiceLabel>,
    pub is_under: bool,
}

/// The key of the line at `index` of the list `key`, counted through all groups.
pub fn offer_row_key(key: &str, index: usize) -> String {
    item_key(key, index)
}

impl OfferList {
    /// `composer` is the key of the text it belongs to, `marked` the line Return picks.
    pub fn new(
        key: &'static str,
        label: impl Into<ChoiceLabel>,
        composer: impl Into<NodeKey>,
        groups: Vec<OfferGroup>,
        marked: usize,
    ) -> OfferList {
        OfferList {
            key: key.into(),
            label: label.into(),
            composer: composer.into(),
            groups,
            marked,
            hint: None,
            is_under: false,
        }
    }

    with! {
        /// A few words about the other list, at the foot.
        fn hint(words: impl Into<OptionalLabel>) => hint = words.into().0;
        /// It goes under the composer: that of the first page.
        fn under(is_under: bool) => is_under = is_under;
    }

    fn count(&self) -> usize {
        self.groups.iter().map(|group| group.rows.len()).sum()
    }

    fn row(&self, draw: &Draw<'_>, index: usize, offer: &OfferRow) -> El {
        let palette = draw.palette();
        let is_marked = index == self.marked && offer.is_enabled;
        let one_line = |words: &str, size, weight, ink: Swatch| draw.line(words, size, weight, ink);
        let name = match offer.look {
            OfferLook::Name => one_line(&offer.name, TextSize::Small, Weight::Medium, palette.text_primary),
            OfferLook::Typed | OfferLook::Path => {
                let is_path = offer.look == OfferLook::Path;
                let size = if is_path { TextSize::Caption } else { TextSize::Small };
                let style = draw.theme.typography.as_code(draw.style(size, Weight::Regular));
                let name = rune::text(offer.name.clone()).font(style.lh(style.size * 1.4)).a11y_hidden();
                let name = name.color(palette.text_primary.color());
                if is_path { name.shrink().truncate() } else { name.nowrap() }
            }
        };
        let name = if offer.look == OfferLook::Path { name } else { name.shrink_by(0.0) };
        let detail = one_line(&offer.detail, TextSize::Caption, Weight::Regular, palette.text_secondary);
        let tag = offer.tag.as_ref().map(|words| {
            let ink = if offer.is_tag_own { palette.accent } else { palette.text_muted };
            let tag = one_line(&draw.say(words), TextSize::Micro, Weight::Regular, ink).shrink_by(0.0);
            if offer.is_tag_own { tag.opacity(0.75) } else { tag }
        });
        let key = item_key(self.key.as_str(), index);
        let mut line = row()
            .key(key)
            .role(Role::Option.aria())
            .label(offer.name.clone())
            .a11y_selected(is_marked)
            .w_full()
            .items_center()
            .gap(10.0)
            .px(10.0)
            .min_h(34.0)
            .radius(radius::SM)
            .child(offer.icon.drawn(if is_marked { palette.text_primary } else { palette.text_muted }))
            .child(name)
            .child(if offer.look == OfferLook::Path { detail.shrink_by(0.0) } else { detail.grow(1.0) })
            .children(tag);
        if !offer.detail.is_empty() {
            line = line.description(offer.detail.clone()).help(offer.detail.clone());
        }
        if is_marked {
            line = line.fill(palette.muted_background.color());
        }
        if !offer.is_enabled {
            return line.opacity(0.5).disabled(true);
        }
        let press = draw.press(self.key.choice(index, self.count()));
        line.hover_fill(palette.muted_background.color()).keyboard_focus_only().on_press(press)
    }

    fn drawn_rows(&self, draw: &Draw<'_>) -> Vec<El> {
        let palette = draw.palette();
        if self.count() == 0 && self.groups.iter().all(|group| group.hint.is_none()) {
            let title = draw.words(
                draw.word(Message::ComposerNoMatches),
                TextSize::Small,
                Weight::Medium,
                palette.text_secondary,
            );
            let hint = draw.words(
                draw.word(Message::ComposerNoMatchesHint),
                TextSize::Caption,
                Weight::Regular,
                palette.text_muted,
            );
            let nothing = col().role(Role::Status.aria()).w_full().items_center().px(12.0).py(22.0).gap(2.0);
            return vec![nothing.child(title).child(hint)];
        }
        let mut index = 0;
        let mut lines = Vec::new();
        for group in &self.groups {
            let title = draw.words(draw.say(&group.title), TextSize::Caption, Weight::Medium, palette.text_muted);
            lines.push(title.pt(8.0).px(10.0).pb(4.0));
            if let Some(hint) = &group.hint {
                let hint = draw.words(draw.say(hint), TextSize::Caption, Weight::Regular, palette.text_muted);
                lines.push(hint.pt(4.0).px(10.0).pb(8.0));
            }
            for offer in &group.rows {
                lines.push(self.row(draw, index, offer));
                index += 1;
            }
        }
        lines
    }
}

impl Part for OfferList {
    fn key(&self) -> &str {
        self.key.as_str()
    }

    fn role(&self) -> Role {
        Role::Listbox
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(self.hint.as_ref()));
        for group in &self.groups {
            tell(Fact::Words(Some(&group.title)));
            tell(Fact::Words(group.hint.as_ref()));
            group.rows.iter().for_each(|row| tell(Fact::Words(row.tag.as_ref())));
        }
        tell(Fact::Sends(Some(self.key.choice(0, self.count()))));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let count = self.count();
        // What the user reads at a size it has no room for on one line goes on in the next.
        let is_large = draw.theme.typography.body > 20.0;
        let quiet = |words: String| draw.line(words, TextSize::Micro, Weight::Regular, palette.text_muted);
        let tall = draw.style(TextSize::Micro, Weight::Regular).size * leading::NORMAL;
        let keys = [Message::ComposerKeysMove, Message::ComposerKeysPick, Message::ComposerKeysClose];
        let foot = if is_large { wrapping_row() } else { row().items_center() }
            .w_full()
            .shrink_by(0.0)
            .gap(12.0)
            .px(12.0)
            .min_h(tall + 13.0)
            .py(if is_large { 6.0 } else { 0.0 })
            .fill(palette.subtle_background.color())
            .corners([0.0, 0.0, radius::LG - 1.0, radius::LG - 1.0])
            .border_sides([1.0, 0.0, 0.0, 0.0], palette.border_faint.color())
            .a11y_hidden()
            .children(keys.map(|words| quiet(draw.word(words).to_owned()).shrink_by(0.0)))
            .child(rest(12.0))
            .children(self.hint.as_ref().map(|words| quiet(draw.say(words))))
            .children(
                (count > 0)
                    .then(|| quiet(draw.catalog.filled(Message::ComposerCount, &count.to_string())).shrink_by(0.0)),
            );
        let width = composer_width(draw, &self.composer) - 20.0;
        let marked = item_key(self.key.as_str(), self.marked);
        // The marked line comes into view when it is another one: the keyboard is in the text.
        let follows = el().key(format!("{marked}:marked")).size(0.0, 0.0).a11y_hidden();
        let follows = follows.on_mount_any(move |tx| tx.scroll_into_view(marked.clone()));
        let rows = col().w_full().min_h(0.0).shrink().padding(6.0).scroll(ScrollSpec::default());
        let surface = popup_ground(col(), draw.theme, draw.theme.shadows.md, palette.hairline)
            .key(self.key.as_str())
            .role(Role::Listbox.aria())
            .label(draw.say(&self.label))
            // The keyboard stays in the text, also after a press in the list.
            .keeps_text_selection()
            .w(width.max(0.0))
            .max_h(HIGHEST)
            .padding(1.0)
            .child(rows.children(self.drawn_rows(draw)))
            .child(foot)
            .child(follows);
        let place = if self.is_under { Place::Bottom } else { Place::Top };
        let hung = Hung::over(composer_anchor(&self.composer, Anchor::Whole), place);
        over_window(self.key.as_str(), [hung.placed(surface, self.key.as_str())])
    }
}
