//! A file in the right rail as the released client shows it (`features/preview`, `session-rail/files`): the
//! frame around it, a picture, what is said while it is read or cannot be shown, the menu of the file, and
//! what a page of the rail says that has nothing to show. The released preview has no bar of its own: where
//! one goes from file to file, zooms and opens elsewhere is [`file_menu`].

use rune::{Align, Beat, El, Icon, KeyPlatform, LoopSpec, Sequence, SurfaceFit, col, el, row};

use super::draw::{Draw, Picture, around, outlined, ringed, soft};
use super::menu::{Menu, MenuItem};
use super::status::{Status, StatusLook, drawn_status};
use super::{
    Button, ButtonLook, ChoiceLabel, Fact, IconButton, Node, NodeKey, OptionalLabel, Part, Role, TextSize, UiIntent,
    Weight,
};
use crate::i18n::Message;
use crate::icons::{IconName, icon, stroked};
use crate::render::raster_pixels;
use crate::theme::Tone;
use crate::tokens::{leading, motion, radius};

/// The place of a file. What is in it goes to its edges.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PreviewFrame {
    pub key: NodeKey,
    /// Whose place it is, for readers: the tabs above show the name of the file.
    pub title: ChoiceLabel,
    pub status: Option<(Status, ChoiceLabel)>,
    pub is_isolated: bool,
    pub note: Option<ChoiceLabel>,
    pub children: Vec<Node>,
}

impl PreviewFrame {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>) -> PreviewFrame {
        PreviewFrame {
            key: key.into(),
            title: title.into(),
            status: None,
            is_isolated: false,
            note: None,
            children: Vec::new(),
        }
    }

    with! {
        /// How the file is, in a strip above it: whether it was checked.
        fn status(status: Status, words: impl Into<ChoiceLabel>) => status = Some((status, words.into()));
        /// The file is drawn apart from the application, without network and scripts. The strip says it.
        fn isolated() => is_isolated = true;
        /// What to know of what is seen, above it: that it is only the beginning of the file.
        fn note(words: impl Into<OptionalLabel>) => note = words.into().0;
        fn children(children: Vec<Node>) => children = children;
    }
}

impl Part for PreviewFrame {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Region
    }

    fn nodes(&self) -> &[Node] {
        &self.children
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.children
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        tell(Fact::Words(self.status.as_ref().map(|(_, words)| words)));
        tell(Fact::Words(self.note.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let isolated = self.is_isolated.then(|| {
            let words = draw.words(
                draw.word(Message::WorkspacePreviewIsolated),
                TextSize::Micro,
                Weight::Medium,
                palette.text_secondary,
            );
            row()
                .items_center()
                .gap(4.0)
                .px(7.0)
                .py(draw.inset(20.0, TextSize::Micro))
                .radius(radius::FULL)
                .fill(palette.muted_background.color())
                .child(icon(IconName::Shield, 12.0, palette.text_secondary))
                .child(words)
        });
        let status = self.status.as_ref();
        let status = status.map(|(status, words)| drawn_status(draw, status, draw.say(words), StatusLook::Pill));
        let strip = (status.is_some() || isolated.is_some()).then(|| {
            row()
                .w_full()
                .min_h(28.0)
                .items_center()
                .gap(6.0)
                .px(10.0)
                .pt(2.0)
                .pb(3.0)
                .fill(palette.panel_background.color())
                .border_sides([0.0, 0.0, 1.0, 0.0], palette.border_faint.color())
                .children(isolated)
                .children(status)
        });
        let note = self.note.as_ref().map(|words| {
            let words = draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_secondary);
            let note = row().mx(12.0).my(8.0).px(11.0).py(7.0).radius(radius::SM).fill(palette.warning.surface.color());
            outlined(note, palette.border).child(words)
        });
        let inside = col().key(format!("{}:inside", self.key)).role("none");
        col()
            .key(&*self.key)
            .role(Role::Region.aria())
            .label(draw.say(&self.title))
            .w_full()
            .grow(1.0)
            .children(strip)
            .children(note)
            .child(inside.w_full().grow(1.0).children(draw.in_column(&self.children)))
    }
}

/// A picture that is seen as a whole: as large as it is, or as there is room.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PreviewPicture {
    pub key: NodeKey,
    /// What is on it, for readers.
    pub alt: ChoiceLabel,
    pub picture: Picture,
    pub open: Option<UiIntent>,
}

impl PreviewPicture {
    pub fn new(key: impl Into<NodeKey>, alt: impl Into<ChoiceLabel>, picture: Picture) -> PreviewPicture {
        PreviewPicture { key: key.into(), alt: alt.into(), picture, open: None }
    }

    with! {
        /// What a double press sends: it opens the picture in another application.
        fn open(intent: impl Into<UiIntent>) => open = Some(intent.into());
    }
}

impl Part for PreviewPicture {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Img
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.alt)));
        tell(Fact::Sends(self.open));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let Picture { width, height, rgba } = &self.picture;
        let picture = el()
            .key(&*self.key)
            .role(Role::Img.aria())
            .label(draw.say(&self.alt))
            .w_full()
            .max_w(*width as f32)
            .max_h_full()
            .pixels_fit(&raster_pixels(*width, *height, rgba), SurfaceFit::Fit);
        let picture = match self.open {
            Some(intent) => picture.on_double_press(draw.press(intent)),
            None => picture,
        };
        let place = col().w_full().grow(1.0).min_h(0.0).items_center().justify_center().padding(12.0);
        around(&self.key, place.child(picture))
    }
}

/// A file that is being read.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PreviewLoading {
    pub key: NodeKey,
    pub read: Option<ChoiceLabel>,
    pub cancel: Option<UiIntent>,
}

/// How wide the bar of a file that is read is.
const BAR: f32 = 180.0;

/// A part of the bar goes through it, long in the middle and gone at the ends: `(its left end, its right end)`
/// at the start, in the middle and at the end, and where it stands with reduced motion, which holds the first
/// moment of a loop.
const LEFT: &[Beat] = &beats([0.3 * BAR, 0.4 * BAR, BAR, 0.0]);
/// The right end, from the left one: what is moved is as wide as the bar and cut at the left end.
const RIGHT: &[Beat] = &beats([(0.7 - 0.3 - 1.0) * BAR, (0.8 - 0.4 - 1.0) * BAR, -BAR, -BAR]);

/// `[still, middle, end, start]` as the beats of the loop.
const fn beats(places: [f32; 4]) -> [Beat; 5] {
    let [still, middle, end, start] = places;
    [
        Beat::new(0.0).translate(still, 0.0),
        Beat::new(0.001).translate(middle, 0.0),
        Beat::new(0.6).translate(end, 0.0).easing(motion::EASE_OUT),
        Beat::new(0.601).translate(start, 0.0),
        Beat::new(1.2).translate(middle, 0.0).easing(motion::EASE_OUT),
    ]
}

impl PreviewLoading {
    pub fn new(key: impl Into<NodeKey>) -> PreviewLoading {
        PreviewLoading { key: key.into(), read: None, cancel: None }
    }

    with! {
        /// How much of it is read.
        fn read(words: impl Into<OptionalLabel>) => read = words.into().0;
        /// What the button sends that gives it up.
        fn cancel(intent: impl Into<UiIntent>) => cancel = Some(intent.into());
    }
}

/// The key of the button that gives up reading, in the [`PreviewLoading`] keyed `key`.
pub fn cancel_key(key: &str) -> String {
    format!("{key}:cancel")
}

impl Part for PreviewLoading {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Status
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.read.as_ref()));
        tell(Fact::Sends(self.cancel));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let layer = || el().absolute(0.0, 0.0).w(BAR).h_full();
        let moved = |part: El, beats| part.looping(LoopSpec::sequence(Sequence::new(beats).repeating()));
        let part = moved(layer().radius(radius::FULL).fill(palette.accent_solid.color()), RIGHT);
        let bar = el()
            .size(BAR, 4.0)
            .clip_rounded(2.0)
            .fill(palette.inset_background.color())
            .a11y_hidden()
            .child(moved(layer().clip_rounded(2.0), LEFT).child(part));
        let read = self.read.as_ref().map(|words| {
            let words = draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted);
            words.font_features([(*b"tnum", 1)])
        });
        let cancel = self.cancel.map(|intent| {
            let button = Button::new(cancel_key(&self.key), Message::CommonCancel).press(intent);
            action(draw, &button).mt(4.0)
        });
        centred()
            .key(&*self.key)
            .role(Role::Status.aria())
            .busy(true)
            .child(bar)
            .children(read)
            .child(detail(draw, draw.word(Message::WorkspacePreviewReading).to_owned()))
            .children(cancel)
    }
}

/// Why a file is not shown, and what can be done with it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PreviewCard {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    /// The colour of the title: a warning for what is too large, danger for a failure.
    pub tone: Tone,
    pub detail: Option<ChoiceLabel>,
    pub fact: Option<ChoiceLabel>,
    pub actions: Vec<Button>,
}

impl PreviewCard {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>) -> PreviewCard {
        PreviewCard {
            key: key.into(),
            title: title.into(),
            tone: Tone::Neutral,
            detail: None,
            fact: None,
            actions: Vec::new(),
        }
    }

    with! {
        fn tone(tone: Tone) => tone = tone;
        fn detail(words: impl Into<OptionalLabel>) => detail = words.into().0;
        /// The name of the file and its size, or where it is, as they are.
        fn fact(words: impl Into<OptionalLabel>) => fact = words.into().0;
        /// The buttons under it. They have the look of the card; the primary one is in the accent.
        fn actions(actions: Vec<Button>) => actions = actions;
    }
}

impl Part for PreviewCard {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        tell(Fact::Words(self.detail.as_ref()));
        tell(Fact::Words(self.fact.as_ref()));
        self.actions.iter().for_each(|button| button.facts(tell));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let ink = match self.tone {
            Tone::Warning => palette.warning.foreground,
            Tone::Danger => palette.danger.foreground,
            Tone::Neutral | Tone::Info | Tone::Success => palette.text_primary,
        };
        let title = draw.say(&self.title);
        let heading = draw.words(title.clone(), TextSize::Small, Weight::Medium, ink).align(Align::Center);
        let detail = self.detail.as_ref().map(|words| detail(draw, draw.say(words)));
        let fact = self.fact.as_ref().map(|words| {
            let style = draw.theme.typography.code(draw.theme.typography.caption);
            let style = style.lh(style.size * leading::NORMAL);
            let words = rune::text(draw.say(words)).font(style).color(palette.text_secondary.color());
            let words = words.shrink().wrap_anywhere().align(Align::Center).selectable(true);
            row().px(8.0).py(3.0).max_w_full().radius(radius::SM).fill(palette.muted_background.color()).child(words)
        });
        let actions = (!self.actions.is_empty()).then(|| {
            let actions = row().mt(4.0).gap(8.0).items_center().justify_center().flex_wrap().max_w_full();
            actions.children(self.actions.iter().map(|button| action(draw, button)))
        });
        centred()
            .key(&*self.key)
            .role(Role::Group.aria())
            .label(title)
            .child(heading)
            .children(detail)
            .children(fact)
            .children(actions)
    }
}

/// What stands in the middle of the place of a file.
fn centred() -> El {
    col().w_full().grow(1.0).items_center().justify_center().gap(8.0).px(16.0).py(24.0)
}

/// Some lines in the middle, at most 34 figures wide.
fn detail(draw: &Draw<'_>, words: String) -> El {
    let style = draw.style(TextSize::Caption, Weight::Regular);
    let ink = draw.palette().text_muted.color();
    let widest = 34.0 * rune::text::advance("0", style);
    let words = rune::text(words).font(style.lh(style.size * leading::SNUG)).color(ink);
    words.shrink().wrap().align(Align::Center).max_w(widest)
}

/// A button in the look the cards of the preview have.
fn action(draw: &Draw<'_>, button: &Button) -> El {
    let palette = draw.palette();
    let is_main = button.look == ButtonLook::Primary;
    let (fill, line, ink) = if is_main {
        (palette.accent_solid, palette.accent_solid, palette.text_on_accent)
    } else {
        (palette.panel_background, palette.border, palette.text_primary)
    };
    let words = draw.say(&button.label);
    let drawn = row()
        .key(&*button.key)
        .role(Role::Button.aria())
        .label(words.clone())
        .focusable(true)
        .items_center()
        .justify_center()
        .px(13.0)
        .py(draw.inset(30.6, TextSize::Caption))
        .radius(radius::MD)
        .max_w_full()
        .fill(fill.color())
        .child(draw.label(words, TextSize::Caption, Weight::Regular, ink));
    let drawn = ringed(outlined(drawn, line), palette);
    let drawn = match button.press.filter(|_| button.gate.is_usable()) {
        Some(intent) => {
            let drawn = soft(drawn).press_on_return().on_press(draw.press(intent));
            if is_main { drawn } else { drawn.hover_fill(palette.muted_background.color()) }
        }
        None => drawn.opacity(0.45).aria_disabled(true),
    };
    draw.gated(&button.key, &button.gate, drawn)
}

/// What can be done with the file in the preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FileAction {
    Previous,
    Next,
    FitWidth,
    ActualSize,
    ZoomOut,
    ZoomIn,
    CopyPicture,
    QuickLook,
    SaveCopy,
    Reveal,
    OpenDefault,
    OpenWindow,
}

impl FileAction {
    /// Its words, its icon, and why it cannot be used now where that can be.
    const fn look(self) -> (Message, IconName, Option<Message>) {
        match self {
            Self::Previous => {
                (Message::WorkspaceFilePrevious, IconName::ArrowLeft, Some(Message::WorkspaceFileNoPrevious))
            }
            Self::Next => (Message::WorkspaceFileNext, IconName::ArrowRight, Some(Message::WorkspaceFileNoNext)),
            Self::FitWidth => (Message::WorkspacePreviewZoomFit, IconName::Maximize, None),
            Self::ActualSize => (Message::WorkspacePreviewZoomActual, IconName::Scan, None),
            Self::ZoomOut => {
                (Message::WorkspacePreviewZoomOut, IconName::MagnifierMinus, Some(Message::WorkspacePreviewZoomLeast))
            }
            Self::ZoomIn => {
                (Message::WorkspacePreviewZoomIn, IconName::MagnifierPlus, Some(Message::WorkspacePreviewZoomMost))
            }
            Self::CopyPicture => (Message::WorkspaceImageCopy, IconName::Copy, None),
            Self::QuickLook => (Message::WorkspaceFileQuickLook, IconName::Eye, None),
            Self::SaveCopy => (Message::WorkspaceFileSaveCopy, IconName::Download, None),
            Self::Reveal if matches!(KeyPlatform::current(), KeyPlatform::Mac) => {
                (Message::WorkspaceFileRevealInFinder, IconName::FolderOpen, None)
            }
            Self::Reveal => (Message::WorkspaceFileReveal, IconName::FolderOpen, None),
            Self::OpenDefault => (Message::WorkspaceFileOpenWith, IconName::External, None),
            Self::OpenWindow => (Message::WorkspaceFileOpenWindow, IconName::Maximize, None),
        }
    }

    /// Between files, the size it is seen in, the file itself: with a line between them.
    const fn group(self) -> u8 {
        match self {
            Self::Previous | Self::Next => 0,
            Self::FitWidth | Self::ActualSize | Self::ZoomOut | Self::ZoomIn => 1,
            _ => 2,
        }
    }
}

/// The menu of the file in the preview, behind the button keyed `key` in the row of the tabs. It has what the
/// file offers, in the order of [`FileAction`]: each with what it sends, or `None` where it is at its end (no
/// file before this one, the largest size), and then says why.
pub fn file_menu(key: impl Into<NodeKey>, offered: impl IntoIterator<Item = (FileAction, Option<UiIntent>)>) -> Menu {
    let mut offered: Vec<_> = offered.into_iter().collect();
    offered.sort_by_key(|(action, _)| *action);
    let mut menu = Menu::new(IconButton::new(key, IconName::More, Message::WorkspaceFileMenu));
    let mut group = offered.first().map(|(action, _)| action.group());
    for (action, press) in offered {
        if group != Some(action.group()) {
            group = Some(action.group());
            menu = menu.separator();
        }
        let (words, icon, at_end) = action.look();
        let item = MenuItem::new(words).icon(icon);
        menu = menu.item(match (press, at_end) {
            (Some(press), _) => item.press(press),
            (None, Some(reason)) => item.blocked(reason),
            (None, None) => item.enabled(false),
        });
    }
    menu
}

/// Which page of the rail has nothing to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RailPage {
    Files,
    Terminal,
    /// The turn changed no files.
    Changes,
    /// The project has no version control, so that changes cannot be told.
    NoRepository,
}

static FILES: Icon = stroked!(
    "rail-files",
    "1.44",
    r#"<path d="M3.5 7.5a2 2 0 0 1 2-2h3.8l2 2h7.2a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2Z"/>"#
);
static TERMINAL: Icon = stroked!("rail-terminal", "1.44", r#"<path d="m5.5 8 4 4-4 4M12 16.5h6.5"/>"#);
static CHANGES: Icon = stroked!("rail-changes", "1.44", r#"<path d="M20 6L9 17l-5-5"/>"#);
static NO_REPOSITORY: Icon = stroked!(
    "rail-no-repository",
    "1.44",
    r#"<circle cx="6.5" cy="17.5" r="2.2"/><circle cx="17.5" cy="6.5" r="2.2"/><path d="M6.5 15.3V9.5a3 3 0 0 1 3-3h4"/><path d="m11.5 4.5 2 2-2 2"/><path d="M17.5 8.7v5.8a3 3 0 0 1-3 3h-4"/><path d="m12.5 19.5-2-2 2-2"/>"#
);

/// What a page of the rail says that has nothing to show. On every page it stands at the same height, 30 % of
/// the place it fills, so that nothing jumps from page to page.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RailEmpty {
    pub key: NodeKey,
    pub page: RailPage,
    pub title: ChoiceLabel,
    pub description: Option<ChoiceLabel>,
    pub actions: Vec<Node>,
}

impl RailEmpty {
    pub fn new(key: impl Into<NodeKey>, page: RailPage, title: impl Into<ChoiceLabel>) -> RailEmpty {
        RailEmpty { key: key.into(), page, title: title.into(), description: None, actions: Vec::new() }
    }

    with! {
        fn description(words: impl Into<OptionalLabel>) => description = words.into().0;
        /// The button under it: the way to the first one.
        fn actions(actions: Vec<Node>) => actions = actions;
    }
}

impl Part for RailEmpty {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.actions
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.actions
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        tell(Fact::Words(self.description.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let glyph = match self.page {
            RailPage::Files => &FILES,
            RailPage::Terminal => &TERMINAL,
            RailPage::Changes => &CHANGES,
            RailPage::NoRepository => &NO_REPOSITORY,
        };
        let glyph = rune::icon(glyph, 20.0).color(palette.text_muted.color()).a11y_hidden();
        let title = draw.style(TextSize::Label, Weight::Strong);
        let title = rune::text(draw.say(&self.title)).font(title.lh(title.size * leading::NORMAL));
        let title = title.color(palette.text_primary.color()).shrink().wrap().align(Align::Center);
        let description = self.description.as_ref().map(|words| {
            let words = draw.words(draw.say(words), TextSize::Small, Weight::Regular, palette.text_muted);
            words.align(Align::Center).mt(4.0)
        });
        let actions = (!self.actions.is_empty()).then(|| {
            let actions = row().mt(14.0).items_center().justify_center().gap(8.0).flex_wrap().max_w_full();
            actions.children(draw.nodes(&self.actions))
        });
        col()
            .key(&*self.key)
            .role(Role::Group.aria())
            .label(draw.say(&self.title))
            .w_full()
            .grow(1.0)
            .items_center()
            .px(36.0)
            .child(el().flex_basis_frac(0.3).min_h(28.0).shrink_by(0.0))
            .child(glyph)
            .child(title.role(Role::Heading.aria()).level(4).mt(12.0))
            .children(description)
            .children(actions)
    }
}
