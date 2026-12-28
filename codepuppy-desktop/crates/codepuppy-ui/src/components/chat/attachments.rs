//! The files that go with a message, and what was written on lines of the changes, as they stand over its text.

use rune::{Cursor, El, Icon, SurfaceFit, col, el, row};

use super::super::draw::{Draw, Picture, outlined, ringed};
use super::super::layout::{TextSize, Weight};
use super::super::{ChoiceLabel, Fact, NodeKey, OptionalLabel, Part, Role, UiIntent, Width};
use crate::icons::{IconName, icon, stroked};
use crate::render::raster_pixels;
use crate::theme::{Swatch, Tone};
use crate::tokens::{focus, leading, radius};

/// How far a file that goes with a message is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AttachmentState {
    #[default]
    Ready,
    /// It is being read or changed into something the model understands.
    Busy,
    Failed,
}

/// The sheet with the kind of the file on it.
static SHEET: Icon = Icon {
    name: "attachment-sheet",
    view: 40.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="1.4"><path d="M11 5h13l7 7v21a2 2 0 0 1-2 2H11a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z"/><path d="M24 5v7h7"/></g>"#,
};
static CROSS: Icon = stroked!("attachment-remove", "2.4", r#"<path d="M7 7l10 10M17 7L7 17"/>"#);
static DONE: Icon = stroked!("attachment-done", "2", r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#);
static LACKING: Icon = stroked!("attachment-lacking", "2", r#"<path d="M12 7v6M12 17h.01"/>"#);

/// The round button in the corner of a file that takes away the one called `name`.
fn remove_button(draw: &Draw<'_>, key: &str, words: &ChoiceLabel, name: &str, press: UiIntent) -> El {
    let palette = draw.palette();
    let button = row().key(key).role(Role::Button.aria()).label(format!("{} {name}", draw.say(words)));
    let button = button.help(draw.say(words)).focusable(true).pin(None, Some(0.0), Some(0.0), None).size(20.0, 20.0);
    let button = button.center().radius(radius::FULL).fill(palette.text_primary.color());
    button
        .border(1.5, palette.panel_background.color())
        .focus_ring(focus::WIDTH, 0.0, palette.focus_ring.color())
        .press_on_return()
        .on_press(draw.press(press))
        .child(rune::icon(&CROSS, 11.0).color(palette.canvas.color()).a11y_hidden())
}

/// A file that goes with a message, with the button that takes it away; or something small that goes along.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttachmentChip {
    pub key: NodeKey,
    pub name: String,
    pub state: AttachmentState,
    pub detail: Option<ChoiceLabel>,
    /// How large it is.
    pub size: Option<String>,
    /// The sign before what became of it.
    pub mark: Option<Tone>,
    /// The key of the words that help, what they say and what they send.
    pub way: Option<(NodeKey, ChoiceLabel, UiIntent)>,
    pub is_sent: bool,
    /// The icon of something small, which is no file.
    pub small: Option<IconName>,
    /// The key of the button it is, and what a press on it sends.
    pub press: Option<(NodeKey, UiIntent)>,
    /// The key of the button that takes it away, its name and what it sends.
    pub remove: Option<(NodeKey, ChoiceLabel, UiIntent)>,
}

impl AttachmentChip {
    pub fn new(key: impl Into<NodeKey>, name: impl Into<String>) -> AttachmentChip {
        AttachmentChip {
            key: key.into(),
            name: name.into(),
            state: AttachmentState::default(),
            detail: None,
            size: None,
            mark: None,
            way: None,
            is_sent: false,
            small: None,
            press: None,
            remove: None,
        }
    }

    with! {
        fn state(state: AttachmentState) => state = state;
        /// What there is to know under its name: what is done with it, what became of it, why it failed.
        fn detail(words: impl Into<OptionalLabel>) => detail = words.into().0;
        /// How large it is, beside that.
        fn size(size: Option<String>) => size = size;
        /// The sign of what became of it.
        fn mark(tone: Option<Tone>) => mark = tone;
        /// It went with a message of the chat.
        fn sent() => is_sent = true;
        /// It is no file but something small on one line, with this icon.
        fn small(icon: IconName) => small = Some(icon);
    }

    /// A press on it sends this. The button has a key of its own.
    #[must_use]
    pub fn press(mut self, key: impl Into<NodeKey>, press: impl Into<UiIntent>) -> AttachmentChip {
        self.press = Some((key.into(), press.into()));
        self
    }

    /// The button that takes it away.
    #[must_use]
    pub fn remove(
        mut self,
        key: impl Into<NodeKey>,
        words: impl Into<ChoiceLabel>,
        press: impl Into<UiIntent>,
    ) -> AttachmentChip {
        self.remove = Some((key.into(), words.into(), press.into()));
        self
    }

    /// What helps when it did not become what the user wanted.
    #[must_use]
    pub fn way(
        mut self,
        key: impl Into<NodeKey>,
        words: impl Into<ChoiceLabel>,
        press: impl Into<UiIntent>,
    ) -> AttachmentChip {
        self.way = Some((key.into(), words.into(), press.into()));
        self
    }

    /// What is under the name, in `ink`: how large the file is and what is done with it, or what became of it.
    fn facts_line(&self, draw: &Draw<'_>, ink: Swatch) -> Option<El> {
        let palette = draw.palette();
        let small = |words: String, ink| draw.line(words, TextSize::Caption, Weight::Regular, ink);
        let detail = self.detail.as_ref().map(|words| match self.is_sent {
            // All of it is there to read, and what helps after it.
            true => draw.label(draw.say(words), TextSize::Caption, Weight::Regular, ink),
            false => small(draw.say(words), ink),
        });
        let size = self.size.clone().map(|size| small(size, palette.text_muted).shrink_by(0.0));
        let dot =
            (detail.is_some() && size.is_some()).then(|| small(String::from("·"), palette.text_muted).shrink_by(0.0));
        // It stands before the first of the lines its words need.
        let mark = self.mark.map(|tone| {
            let drawing = if tone == Tone::Success { &DONE } else { &LACKING };
            let drawing = rune::icon(drawing, 12.0).color(palette.tone(tone).foreground.color()).a11y_hidden();
            let line = draw.style(TextSize::Caption, Weight::Regular).size * leading::SNUG;
            row().min_h(line).items_center().shrink_by(0.0).child(drawing)
        });
        let way = self.way.as_ref().map(|(key, words, press)| {
            let words = draw.say(words);
            let line = rune::TextDecoration::underline(0..words.len()).color(ink.color());
            let said = draw.label(words.clone(), TextSize::Caption, Weight::Regular, ink).text_decoration(line);
            let link = row().key(&**key).role(Role::Button.aria()).label(format!("{words} {}", self.name));
            let link = link.focusable(true).shrink().min_w(0.0).radius(radius::XS);
            let link = link.focus_ring(focus::WIDTH, focus::GAP, palette.focus_ring.color());
            link.child(said).press_on_return().on_press(draw.press(*press))
        });
        // What became of it comes first, else how large it is.
        let (first, second) = match mark {
            Some(mark) => (Some(row().items_start().gap(4.0).shrink().min_w(0.0).child(mark).children(detail)), size),
            None => (size, detail),
        };
        let parts: Vec<El> = [first, dot, second, way].into_iter().flatten().collect();
        let line = row().items_center().gap(4.0);
        let line = if self.is_sent { line.flex_wrap() } else { line };
        (!parts.is_empty()).then(|| line.children(parts))
    }

    /// `body`, which is a button if a press on it sends something.
    fn pressed(&self, draw: &Draw<'_>, body: El) -> El {
        let Some((key, press)) = &self.press else { return body };
        let body = body.key(&**key).role(Role::Button.aria()).label(self.name.clone()).focusable(true);
        ringed(body, draw.palette()).press_on_return().on_press(draw.press(*press))
    }

    /// The small form, with `mark` before the name.
    fn line(&self, draw: &Draw<'_>, mark: IconName) -> El {
        let palette = draw.palette();
        let name = draw.line(self.name.clone(), TextSize::Small, Weight::Regular, palette.text_primary);
        let detail = self.detail.as_ref().map(|words| {
            draw.line(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted).shrink_by(0.0)
        });
        let body = row().h_full().items_center().gap(6.0).shrink().min_w(0.0).radius(radius::XS);
        let body = body.child(icon(mark, 14.0, palette.text_primary)).child(name).children(detail);
        let remove = self.remove.as_ref().map(|(key, words, press)| {
            let button =
                row().key(&**key).role(Role::Button.aria()).label(format!("{} {}", draw.say(words), self.name));
            let button = button.help(draw.say(words)).focusable(true).padding(2.0).shrink_by(0.0).radius(radius::XS);
            let cross = icon(IconName::X, 12.0, palette.text_muted).group_color(palette.text_primary.color());
            let button = button.hover_group().hover_fill(palette.overlay_hover.color()).child(cross);
            ringed(button, palette).press_on_return().on_press(draw.press(*press))
        });
        let line = row().key(&*self.key).role(Role::ListItem.aria()).label(self.name.clone()).help(self.name.clone());
        let line = line.h(28.0).max_w(220.0).items_center().gap(6.0).pl(6.0).pr(4.0).radius(radius::MD);
        let line = line.fill(palette.muted_background.color()).child(self.pressed(draw, body)).children(remove);
        match self.detail.as_ref().map(|words| draw.say(words)) {
            Some(said) => line.description(said),
            None => line,
        }
    }
}

/// The letters on the sheet of the file `name`.
fn kind_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((before, kind)) if !before.is_empty() && !kind.is_empty() => kind.chars().take(4).collect::<String>(),
        _ => String::from("file"),
    }
    .to_uppercase()
}

impl Part for AttachmentChip {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::ListItem
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.detail.as_ref()));
        tell(Fact::Sends(self.press.as_ref().map(|(_, press)| *press)));
        for (_, words, press) in self.remove.iter().chain(&self.way) {
            tell(Fact::Words(Some(words)));
            tell(Fact::Sends(Some(*press)));
        }
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        if let Some(mark) = self.small {
            return self.line(draw, mark);
        }
        let palette = draw.palette();
        let is_failed = self.state == AttachmentState::Failed;
        let kind = draw.theme.typography.as_code(draw.theme.typography.strong(8.5));
        let kind = rune::text(kind_of(&self.name)).font(kind).color(palette.text_secondary.color()).mt(8.0);
        let sheet = rune::icon(&SHEET, 40.0).color(palette.text_secondary.color());
        let glyph = match self.state {
            AttachmentState::Busy => row().size(40.0, 40.0).center().child(draw.loader(16.0, palette.text_muted)),
            _ => row().size(40.0, 40.0).center().child(sheet.absolute(0.0, 0.0)).child(kind),
        };
        let name = draw.line(self.name.clone(), TextSize::Small, Weight::Medium, palette.text_primary);
        let ink = if is_failed { palette.danger.on_surface } else { palette.text_secondary };
        let words = col().shrink().min_w(0.0).gap(2.0).child(name).children(self.facts_line(draw, ink));
        let (ground, line) = if is_failed {
            (palette.danger.surface, palette.danger.foreground.color().alpha(0.45))
        } else {
            let ground = if self.is_sent { palette.panel_background } else { palette.subtle_background };
            (ground, palette.border_faint.color())
        };
        let card = row()
            .w(if self.is_sent { 248.0 } else { 216.0 })
            .min_h(56.0)
            .items_center()
            .gap(8.0)
            .py(7.0)
            .pr(10.0)
            .pl(7.0)
            .radius(10.0);
        let card = card.fill(ground.color()).border(1.0, line);
        let card = card.child(glyph.shrink_by(0.0).a11y_hidden()).child(words);
        let remove = self.remove.as_ref();
        let remove = remove.map(|(key, words, press)| remove_button(draw, key, words, &self.name, *press));
        let said: Vec<String> = self.detail.iter().map(|words| draw.say(words)).chain(self.size.clone()).collect();
        let item = el().key(&*self.key).role(Role::ListItem.aria()).label(self.name.clone()).shrink_by(0.0);
        let item = if self.is_sent { item } else { item.pt(6.0).pr(6.0) };
        let item = item.help(self.name.clone()).child(self.pressed(draw, card)).children(remove);
        let item = if self.state == AttachmentState::Busy { item.busy(true) } else { item };
        if said.is_empty() { item } else { item.description(said.join(" · ")) }
    }
}

/// How the pictures of a message get to the model that is chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PictureRoute {
    /// The model sees them.
    Seen,
    /// The cloud tells the model in words what is on them.
    Told,
    /// They do not.
    Unseen,
    /// Nobody knows whether the model sees any.
    Unsure,
}

static SEEN: Icon = stroked!(
    "picture-seen",
    "2",
    r#"<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>"#
);
static TOLD: Icon =
    stroked!("picture-told", "2", r#"<path d="M7 18h10a4 4 0 0 0 .5-7.97A6 6 0 0 0 6.1 9.5 4.25 4.25 0 0 0 7 18z"/>"#);
static UNSEEN: Icon = stroked!(
    "picture-unseen",
    "2",
    r#"<path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/><path d="M4 4l16 16"/>"#
);
static UNSURE: Icon =
    stroked!("picture-unsure", "2", r#"<path d="M9.2 9a3 3 0 1 1 4.3 2.7c-.9.4-1.5 1.2-1.5 2.2v.6M12 18h.01"/>"#);

impl PictureRoute {
    /// Its sign, `size` points large.
    pub(super) fn sign(self, size: f32, ink: Swatch) -> El {
        let drawing = match self {
            Self::Seen => &SEEN,
            Self::Told => &TOLD,
            Self::Unseen => &UNSEEN,
            Self::Unsure => &UNSURE,
        };
        rune::icon(drawing, size).color(ink.color()).shrink_by(0.0).a11y_hidden()
    }
}

/// Where a small picture stands, which says how large it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PicturePlace {
    /// Over the text of the composer. It fills a square of 56 points.
    #[default]
    Composer,
    /// In a message, as its only one: whole, on 240 by 180 points at most.
    Alone,
    /// In a message, among others: whole, on 104 by 104 points at most.
    Among,
}

/// A picture that goes with a message, small. A press on it shows it large.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttachedPicture {
    pub key: NodeKey,
    pub name: String,
    /// `None` while it is being read. Of one that is seen whole its pixels say the proportions.
    pub picture: Option<Picture>,
    /// How many points it takes in a message at most: a small one is not made larger.
    pub size: Option<(u32, u32)>,
    pub place: PicturePlace,
    pub route: Option<PictureRoute>,
    /// The key of the button it is, what that is called and what it sends.
    pub open: Option<(NodeKey, ChoiceLabel, UiIntent)>,
    /// The key of the button that takes it away, its name and what it sends.
    pub remove: Option<(NodeKey, ChoiceLabel, UiIntent)>,
}

impl AttachedPicture {
    pub fn new(key: impl Into<NodeKey>, name: impl Into<String>) -> AttachedPicture {
        AttachedPicture {
            key: key.into(),
            name: name.into(),
            picture: None,
            size: None,
            place: PicturePlace::default(),
            route: None,
            open: None,
            remove: None,
        }
    }

    with! {
        fn place(place: PicturePlace) => place = place;
        /// How it gets to the model, as a sign in its corner.
        fn route(route: Option<PictureRoute>) => route = route;
    }

    /// Pixels for it, and the width and height of the picture itself.
    #[must_use]
    pub fn picture(mut self, picture: Picture, size: (u32, u32)) -> AttachedPicture {
        (self.picture, self.size) = (Some(picture), Some(size));
        self
    }

    /// A press on it sends this. The button has a key of its own, and is called `words`.
    #[must_use]
    pub fn open(
        mut self,
        key: impl Into<NodeKey>,
        words: impl Into<ChoiceLabel>,
        press: impl Into<UiIntent>,
    ) -> AttachedPicture {
        self.open = Some((key.into(), words.into(), press.into()));
        self
    }

    /// The button that takes it away.
    #[must_use]
    pub fn remove(
        mut self,
        key: impl Into<NodeKey>,
        words: impl Into<ChoiceLabel>,
        press: impl Into<UiIntent>,
    ) -> AttachedPicture {
        self.remove = Some((key.into(), words.into(), press.into()));
        self
    }

    /// How many points it is wide and high, with its line. One that is not there yet has the room it can take.
    fn extent(&self) -> (f32, f32) {
        let (across, down) = match self.place {
            PicturePlace::Composer => return (56.0, 56.0),
            PicturePlace::Alone => (240.0_f32, 180.0_f32),
            PicturePlace::Among => (104.0, 104.0),
        };
        let (width, height) = match self.size {
            Some((width, height)) if width > 0 && height > 0 => (width as f32, height as f32),
            _ => (across, down),
        };
        let scale = (across / width).min(down / height).min(1.0);
        ((width * scale).max(1.0) + 2.0, (height * scale).max(1.0) + 2.0)
    }
}

impl Part for AttachedPicture {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::ListItem
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        for (_, words, press) in self.open.iter().chain(&self.remove) {
            tell(Fact::Words(Some(words)));
            tell(Fact::Sends(Some(*press)));
        }
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let (width, height) = self.extent();
        let is_sent = self.place != PicturePlace::Composer;
        let frame = el().size(width, height).radius(if is_sent { radius::LG } else { 10.0 });
        let frame = outlined(frame.fill(palette.subtle_background.color()), palette.border);
        let frame = match &self.picture {
            Some(Picture { width, height, rgba }) => {
                frame.pixels_fit(&raster_pixels(*width, *height, rgba), SurfaceFit::Fill)
            }
            None => frame,
        };
        let route = self.route.map(|route| {
            let ground = row().size(18.0, 18.0).center().radius(radius::FULL).fill(palette.media_scrim.color());
            ground.pin(Some(4.0), None, None, Some(4.0)).child(route.sign(11.0, palette.text_on_media))
        });
        let frame = frame.children(route);
        let frame = match &self.open {
            Some((key, words, press)) => {
                let button = frame.key(&**key).role(Role::Button.aria()).label(draw.say(words)).focusable(true);
                ringed(button.cursor(Cursor::ZoomIn), palette).press_on_return().on_press(draw.press(*press))
            }
            None => frame,
        };
        let remove = self.remove.as_ref();
        let remove = remove.map(|(key, words, press)| remove_button(draw, key, words, &self.name, *press));
        let item = el().key(&*self.key).role(Role::ListItem.aria()).label(self.name.clone()).shrink_by(0.0);
        let item = if is_sent { item } else { item.pt(6.0).pr(6.0) };
        let item = item.help(self.name.clone()).child(frame).children(remove);
        if self.picture.is_none() { item.busy(true) } else { item }
    }
}
