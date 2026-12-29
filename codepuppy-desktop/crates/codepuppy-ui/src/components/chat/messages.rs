//! What stands in a chat besides the answers themselves: the questions, the line under an answer, how a turn
//! ended when it did not end well, what a shortened history keeps, and the files that were made.

use rune::{El, Icon, ScrollSpec, SurfaceFit, TxHandler, col, el, row};

use super::super::changes::counts;
use super::super::code::copy_button;
use super::super::draw::{Draw, Picture, around, dot, outlined, ringed, wrapping_row};
use super::super::layout::{TextSize, Weight};
use super::super::markdown::Markdown;
use super::super::{
    Button, ChoiceLabel, CommentCard, Fact, IconButton, Node, NodeKey, OptionalLabel, Part, Places, Role, UiIntent,
    Width,
};
use super::composer::TierLook;
use super::steps::{arrow, fold, step_ring};
use crate::i18n::Message;
use crate::icons::{IconName, stroked};
use crate::render::raster_pixels;
use crate::tokens::{focus, leading, radius};

/// How much of the chat a question takes at most.
const WIDEST: f32 = 0.82;

/// The widest line under an answer, and the widest card in its place.
const ANSWER: f32 = 760.0;

/// The dot before the name of a mode of the application.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ModeDot {
    /// In the colour of a permission level.
    Tier(TierLook),
    /// Of a mode that has no colour of its own.
    Grey,
}

static CALLED_SKILL: Icon =
    stroked!("called-skill", "1.7", r#"<path d="M12 3l1.9 5.1L19 10l-5.1 1.9L12 17l-1.9-5.1L5 10l5.1-1.9z"/>"#);
static CALLED_CONNECTOR: Icon = stroked!(
    "called-connector",
    "1.7",
    r#"<path d="M4 7l8-4 8 4-8 4z"/><path d="M4 7v10l8 4 8-4V7"/><path d="M12 11v10"/>"#
);

/// What was called by the name after a `/`: its words, its sign and its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CallLook {
    Command,
    Skill,
    Connector,
}

impl CallLook {
    const fn words(self) -> Message {
        match self {
            Self::Command => Message::ConversationRanCommand,
            Self::Skill => Message::ConversationRanSkill,
            Self::Connector => Message::ConversationRanPrompt,
        }
    }
}

/// A question that called something instead of saying it all itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestionCall {
    pub look: CallLook,
    pub name: String,
    /// What was said to it, which may be nothing.
    pub said: String,
}

impl QuestionCall {
    /// The line that says what was called, which opens to what was made of it if it `opens`.
    fn drawn(&self, draw: &Draw<'_>, key: &str, opens: bool, is_open: bool) -> El {
        let palette = draw.palette();
        // What has no room on one line at a large size of text goes on in the next.
        let is_large = draw.theme.typography.body > 20.0;
        let (ink, ground) = match self.look {
            CallLook::Command => (palette.accent, palette.accent_subtle),
            CallLook::Skill => (palette.orange, palette.orange_subtle),
            CallLook::Connector => (palette.purple, palette.purple_subtle),
        };
        let code = |weight| {
            let style = draw.theme.typography.as_code(draw.style(TextSize::Label, weight));
            style.lh(style.size * leading::SNUG)
        };
        let sign = match self.look {
            CallLook::Command => rune::text("/").font(code(Weight::Regular)).color(ink.color()),
            CallLook::Skill => rune::icon(&CALLED_SKILL, 13.0).color(ink.color()),
            CallLook::Connector => rune::icon(&CALLED_CONNECTOR, 13.0).color(ink.color()),
        };
        let sign = row().size(23.0, 23.0).shrink_by(0.0).center().radius(radius::SM).fill(ground.color()).child(sign);
        let words = draw.say(&self.look.words().into());
        let label = draw.line(words.clone(), TextSize::Small, Weight::Regular, palette.text_muted).shrink_by(0.0);
        let name = rune::text(self.name.clone()).font(code(Weight::Medium)).color(ink.color()).shrink().truncate();
        let said = self.said.split_whitespace().collect::<Vec<_>>().join(" ");
        let heard = [words, self.name.clone(), said.clone()].into_iter().filter(|words| !words.is_empty());
        let mut heard = heard.collect::<Vec<_>>().join(" ");
        let said = (!said.is_empty()).then(|| {
            draw.line(said, TextSize::Small, Weight::Regular, palette.text_primary).key(format!("{key}:said"))
        });
        let more = opens.then(|| {
            let words = draw.say(&Message::ConversationSeePrompt.into());
            heard = format!("{heard}, {words}");
            let words = draw.line(words, TextSize::Micro, Weight::Regular, palette.text_muted);
            let words = if is_large { words } else { words.shrink_by(0.0) };
            let more = row().items_center().gap(3.0);
            let more = if is_large { more.max_w_full() } else { more.shrink_by(0.0) };
            more.ml(2.0).child(words).child(arrow(is_open, 11.0, palette.text_muted))
        });
        let chip = if is_large { wrapping_row() } else { row().items_center() };
        let chip = chip.key(key).label(heard).max_w_frac(WIDEST).gap(8.0).pl(8.0).pr(12.0).py(7.0);
        let chip =
            chip.radius(radius::FULL).fill(palette.raised_background.color()).border(1.0, palette.border.color());
        let chip = chip.child(sign.a11y_hidden()).child(label).child(name.a11y_hidden()).children(said).children(more);
        if !opens {
            return chip.role(Role::Group.aria());
        }
        let chip = ringed(chip.role(Role::Button.aria()).focusable(true).expanded(is_open), palette);
        chip.hover_group_pointer().press_on_return().on_press(fold(draw, key, !is_open))
    }
}

/// What the user said, at the right, with the files and the comments that went with it. Under the pointer or the
/// keyboard the line under it shows: how it was sent, a button that copies it and one that edits it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct QuestionBubble {
    pub key: NodeKey,
    /// What was said. Of a question that called something it is behind the line that says so.
    pub text: String,
    pub call: Option<QuestionCall>,
    pub meta: Option<ChoiceLabel>,
    pub dot: Option<ModeDot>,
    /// The key of the button that edits it, its name and what it sends.
    pub edit: Option<(NodeKey, ChoiceLabel, UiIntent)>,
    /// What the comments are called together.
    pub comments: Option<ChoiceLabel>,
    pub places: Places<3>,
}

impl QuestionBubble {
    pub fn new(key: impl Into<NodeKey>, text: impl Into<String>) -> QuestionBubble {
        let key = key.into();
        let places = Places::new(&key);
        let text = text.into();
        QuestionBubble { key, text, call: None, meta: None, dot: None, edit: None, comments: None, places }
    }

    /// The comments on lines of the changes that went with it: [`CommentCard`]s, which `label` names together.
    #[must_use]
    pub fn comments(mut self, label: impl Into<ChoiceLabel>, cards: Vec<Node>) -> QuestionBubble {
        self.comments = Some(label.into());
        self.places.put(1, cards);
        self
    }

    /// What its button copies: the text, and the comments after it.
    fn copied(&self) -> String {
        let comments = self.places.at(1).iter().filter_map(|card| <&CommentCard>::try_from(card).ok());
        let text = Some(self.text.clone()).filter(|text| !text.is_empty());
        text.into_iter().chain(comments.map(CommentCard::told)).collect::<Vec<_>>().join("\n\n")
    }

    with! {
        /// How it was sent: the mode, the model, when.
        fn meta(words: impl Into<OptionalLabel>) => meta = words.into().0;
        /// What it called by the name after a `/`.
        fn call(call: Option<QuestionCall>) => call = call;
        /// The dot of the mode it was sent in.
        fn dot(dot: Option<ModeDot>) => dot = dot;
    }

    /// The button that changes it and sends it again.
    #[must_use]
    pub fn edit(
        mut self,
        key: impl Into<NodeKey>,
        words: impl Into<ChoiceLabel>,
        press: impl Into<UiIntent>,
    ) -> QuestionBubble {
        self.edit = Some((key.into(), words.into(), press.into()));
        self
    }

    places! {
        /// The files that went with it: [`super::AttachmentChip`]s in the look of a message.
        fn files => 0;
        /// The pictures that went with it, before the other files: [`super::AttachedPicture`]s.
        fn pictures => 2;
    }
}

impl Part for QuestionBubble {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.meta.as_ref()));
        tell(Fact::Words(self.comments.as_ref()));
        if let Some(call) = &self.call {
            tell(Fact::Words(Some(&call.look.words().into())));
            tell(Fact::Words(Some(&Message::ConversationSeePrompt.into())));
        }
        if let Some((_, words, press)) = &self.edit {
            tell(Fact::Words(Some(words)));
            tell(Fact::Sends(Some(*press)));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let files = [2, 0].map(|at| {
            let files = self.places.at(at);
            (!files.is_empty()).then(|| {
                let files = draw.nodes(files);
                row().role(Role::List.aria()).flex_wrap().justify_end().gap(6.0).max_w_frac(WIDEST).children(files)
            })
        });
        let call = self.call.as_ref().map(|call| {
            let (key, opens) = (format!("{}:call", self.key), !self.text.is_empty());
            let is_open = opens && draw.memory.is_unfolded(&key, false);
            (call.drawn(draw, &key, opens, is_open), is_open)
        });
        let behind = call.as_ref().filter(|(_, is_open)| *is_open).map(|_| {
            let words = draw.words(self.text.clone(), TextSize::Small, Weight::Regular, palette.text_secondary);
            let room = col().key(format!("{}:made", self.key)).max_w(520.0).max_h(200.0).scroll(ScrollSpec::default());
            let room = room.px(13.0).py(11.0).radius(radius::LG).fill(palette.subtle_background.color());
            let words = words.selectable(true).key(format!("{}:body", self.key));
            room.border(1.0, palette.border_faint.color()).child(words)
        });
        let bubble = (call.is_none() && !self.text.is_empty()).then(|| {
            let style = draw.style(TextSize::Body, Weight::Regular);
            let words = rune::text(self.text.clone()).font(style.lh(style.size * leading::NORMAL)).wrap_anywhere();
            let words =
                words.color(palette.user_bubble_text.color()).selectable(true).key(format!("{}:body", self.key));
            let bubble = col().max_w_frac(WIDEST).px(15.0).py(10.0).radius(radius::XL);
            bubble.fill(palette.user_bubble.color()).child(words)
        });
        let dot = self.dot.map(|dot| {
            let ink = match dot {
                ModeDot::Tier(tier) => tier.ink(palette),
                ModeDot::Grey => palette.text_muted,
            };
            el().size(6.0, 6.0).shrink_by(0.0).radius(radius::FULL).fill(ink.color()).a11y_hidden()
        });
        let meta = self.meta.as_ref().map(|words| {
            let line = draw.line(draw.say(words), TextSize::Micro, Weight::Regular, palette.text_disabled);
            row().shrink().min_w(0.0).items_center().gap(5.0).children(dot).child(line)
        });
        let comments = self.comments.as_ref().filter(|_| !self.places.at(1).is_empty()).map(|label| {
            let list = col().key(format!("{}:comments", self.key)).role(Role::List.aria()).label(draw.say(label));
            list.max_w_frac(WIDEST).items_end().gap(6.0).children(draw.nodes(self.places.at(1)))
        });
        let copied = self.copied();
        let copy = (!copied.is_empty())
            .then(|| copy_button(draw, format!("{}:copy", self.key), Message::ConversationCopyMessage, &copied));
        let edit = self.edit.as_ref().map(|(key, words, press)| {
            let edit = IconButton::new(key.clone(), IconName::Pencil, words.clone()).sm();
            edit.drawn(draw, Some(draw.press(*press)))
        });
        let line = row().max_w_full().min_h(24.0).items_center().justify_end().gap(7.0).pr(2.0);
        let ways = row().key(format!("{}:ways", self.key)).role("none").shrink_by(0.0).gap(1.0);
        let line = line.children(meta).child(ways.children(copy).children(edit));
        let line = line.group_opacity(0.0, 1.0);
        col()
            .key(&*self.key)
            .role("article")
            .w_full()
            .items_end()
            .gap(6.0)
            .hover_group()
            .children(files.into_iter().flatten())
            .children(comments)
            .children(call.map(|(call, _)| call))
            .children(behind)
            .children(bubble)
            .child(line)
    }
}

/// The line under an answer that is complete: who wrote it, and a button that copies all of it, which shows
/// under the pointer and while the keyboard is on it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AnswerFoot {
    pub key: NodeKey,
    pub text: String,
    pub provider: Option<String>,
    pub agent: Option<ChoiceLabel>,
    pub model: Option<ChoiceLabel>,
    pub kept: Option<(ChoiceLabel, ChoiceLabel)>,
    pub used: Option<ChoiceLabel>,
}

impl AnswerFoot {
    /// `text` is all of the answer, for the button that copies it.
    pub fn new(key: impl Into<NodeKey>, text: impl Into<String>) -> AnswerFoot {
        let (key, text) = (key.into(), text.into());
        AnswerFoot { key, text, provider: None, agent: None, model: None, kept: None, used: None }
    }

    with! {
        /// The provider, shown by its first letter.
        fn provider(name: Option<String>) => provider = name;
        /// The mode or the agent it was written in.
        fn agent(words: impl Into<OptionalLabel>) => agent = words.into().0;
        /// The model it was written with.
        fn model(words: impl Into<OptionalLabel>) => model = words.into().0;
        /// How much of what was sent for it the provider had kept: a word, and the number as its tooltip.
        fn kept(much: Option<(ChoiceLabel, ChoiceLabel)>) => kept = much;
        /// How much it was.
        fn used(words: impl Into<OptionalLabel>) => used = words.into().0;
    }
}

impl Part for AnswerFoot {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        let kept = self.kept.as_ref();
        let kept = [kept.map(|(much, _)| much), kept.map(|(_, percent)| percent)];
        [self.agent.as_ref(), self.model.as_ref(), self.used.as_ref()]
            .into_iter()
            .chain(kept)
            .for_each(|words| tell(Fact::Words(words)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let badge = self.provider.as_ref().map(|name| {
            let first: String = name.trim().chars().next().into_iter().flat_map(char::to_uppercase).collect();
            let letter =
                rune::text(first).font(draw.theme.typography.strong(8.0)).color(palette.text_on_accent.color());
            let ground = row().size(14.0, 14.0).shrink_by(0.0).center().radius(radius::XS);
            ground.fill(palette.accent_solid.color()).a11y_hidden().child(letter)
        });
        let agent = self
            .agent
            .as_ref()
            .map(|words| draw.words(draw.say(words), TextSize::Caption, Weight::Medium, palette.text_secondary));
        let who =
            (badge.is_some() || agent.is_some()).then(|| row().items_center().gap(5.0).children(badge).children(agent));
        let quiet = |words: &ChoiceLabel| {
            let words = draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted);
            words.font_features([(*b"tnum", 1)])
        };
        let kept = self.kept.as_ref().map(|(much, percent)| {
            let (key, said) = (format!("{}:kept", self.key), draw.say(percent));
            let much = row().key(key).role("note").label(said.clone()).help(said).child(quiet(much).a11y_hidden());
            ringed(much.radius(radius::XS).focusable(true), palette)
        });
        let mut items = Vec::new();
        for item in
            who.into_iter().chain(self.model.as_ref().map(quiet)).chain(kept).chain(self.used.as_ref().map(quiet))
        {
            if !items.is_empty() {
                items.push(dot(palette));
            }
            items.push(item);
        }
        let copy = (!self.text.is_empty()).then(|| {
            let key = format!("{}:copy", self.key);
            let copy = copy_button(draw, key.clone(), Message::ConversationCopyAnswer, &self.text);
            around(&key, row().grow(1.0).justify_end().child(row().group_opacity(0.0, 1.0).child(copy)))
        });
        let foot = row().key(&*self.key).role("none").w_full().max_w(ANSWER).min_h(24.0).items_center().gap(8.0);
        foot.hover_group().children(items).children(copy)
    }
}

static STOPPED: Icon = stroked!("turn-stopped", "1.7", r#"<rect x="7" y="7" width="10" height="10" rx="2"/>"#);
static WRONG: Icon = stroked!("turn-wrong", "1.7", r#"<circle cx="12" cy="12" r="9"/><path d="M12 8v5M12 16h.01"/>"#);

/// How a turn ended that has no answer, or not all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TurnEnd {
    /// The user stopped it, or it was cut off: a quiet line.
    Stopped,
    /// It did not work.
    Failed,
    /// The model wrote nothing.
    Empty,
}

/// What is said when a turn did not end with an answer, and what helps then.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct TurnNotice {
    pub key: NodeKey,
    pub end: TurnEnd,
    pub words: ChoiceLabel,
    pub detail: Option<ChoiceLabel>,
    pub code: Option<String>,
    /// What only somebody who builds something looks for, behind a line of its own.
    pub behind: Option<String>,
    /// The ways on: the key of each, its words and what it sends.
    pub ways: Vec<(NodeKey, ChoiceLabel, UiIntent)>,
}

impl TurnNotice {
    pub fn new(key: impl Into<NodeKey>, end: TurnEnd, words: impl Into<ChoiceLabel>) -> TurnNotice {
        TurnNotice {
            key: key.into(),
            end,
            words: words.into(),
            detail: None,
            code: None,
            behind: None,
            ways: Vec::new(),
        }
    }

    with! {
        /// Why, as far as it is known.
        fn detail(words: impl Into<OptionalLabel>) => detail = words.into().0;
        /// The name programs have for it.
        fn code(code: impl Into<String>) => code = Some(code.into());
        /// What programs say of it, which a press shows.
        fn behind(words: impl Into<String>) => behind = Some(words.into());
    }

    /// Something that helps.
    #[must_use]
    pub fn way(
        mut self,
        key: impl Into<NodeKey>,
        words: impl Into<ChoiceLabel>,
        press: impl Into<UiIntent>,
    ) -> TurnNotice {
        self.ways.push((key.into(), words.into(), press.into()));
        self
    }

    /// The ways on as words that can be pressed.
    fn links(&self, draw: &Draw<'_>, size: TextSize) -> Vec<El> {
        self.ways.iter().map(|(key, words, press)| way(draw, key, draw.say(words), size, draw.press(*press))).collect()
    }
}

/// Words that can be pressed.
pub(super) fn way(draw: &Draw<'_>, key: &str, words: String, size: TextSize, press: TxHandler) -> El {
    let palette = draw.palette();
    let link = row().key(key).role(Role::Button.aria()).label(words.clone()).focusable(true);
    let link = link.radius(radius::XS).focus_ring(focus::WIDTH, focus::GAP, palette.focus_ring.color());
    let words = draw.line(words, size, Weight::Medium, palette.accent);
    link.child(words).press_on_return().on_press(press)
}

impl Part for TurnNotice {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        if self.end == TurnEnd::Failed { Role::Alert } else { Role::Status }
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.words)));
        tell(Fact::Words(self.detail.as_ref()));
        for (_, words, press) in &self.ways {
            tell(Fact::Words(Some(words)));
            tell(Fact::Sends(Some(*press)));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let sign = |drawing, size, ink: crate::theme::Swatch| {
            rune::icon(drawing, size).color(ink.color()).shrink_by(0.0).a11y_hidden()
        };
        let notice = row().key(&*self.key).role(self.role().aria()).w_full();
        match self.end {
            TurnEnd::Stopped => {
                let words = draw.words(draw.say(&self.words), TextSize::Caption, Weight::Regular, palette.text_muted);
                let mut line = notice.items_center().gap(8.0);
                line = line.child(sign(&STOPPED, 12.0, palette.warning.foreground)).child(words);
                for link in self.links(draw, TextSize::Caption) {
                    line = line.child(dot(palette)).child(link);
                }
                line
            }
            TurnEnd::Failed => {
                let words = draw.words(draw.say(&self.words), TextSize::Small, Weight::Strong, palette.text_primary);
                let detail = self.detail.as_ref().map(|words| {
                    let words = draw.say(words);
                    draw.words(words, TextSize::Small, Weight::Regular, palette.text_secondary).selectable(true).mt(2.0)
                });
                let written = |code: &str| {
                    let style = draw.theme.typography.as_code(draw.style(TextSize::Micro, Weight::Regular));
                    let code = rune::text(code.to_owned()).font(style.lh(style.size * leading::NORMAL)).wrap();
                    code.selectable(true).mt(4.0).color(palette.text_muted.color())
                };
                let code = self.code.as_deref().map(written);
                let behind = self.behind.as_deref().map(|words| {
                    let key = format!("{}:behind", self.key);
                    let is_open = draw.memory.is_unfolded(&key, false);
                    let named = draw.word(Message::SettingsToolsDetails).to_owned();
                    let line = row().key(&*key).role(Role::Button.aria()).label(named.clone()).focusable(true);
                    let line = line.items_center().gap(4.0).radius(radius::XS).expanded(is_open);
                    let line = line.focus_ring(focus::WIDTH, focus::GAP, palette.focus_ring.color());
                    let line = line.child(draw.line(named, TextSize::Micro, Weight::Regular, palette.text_muted));
                    let line = line.child(arrow(is_open, 10.0, palette.text_muted)).press_on_return();
                    let line = line.on_press(fold(draw, &key, !is_open));
                    col().mt(6.0).child(row().child(line)).children(is_open.then(|| written(words)))
                });
                let ways = (!self.ways.is_empty()).then(|| {
                    row().flex_wrap().items_center().gap(12.0).mt(6.0).children(self.links(draw, TextSize::Small))
                });
                let inside = col()
                    .shrink()
                    .min_w(0.0)
                    .child(words)
                    .children(detail)
                    .children(code)
                    .children(ways)
                    .children(behind);
                let card = notice.max_w(ANSWER).items_start().gap(10.0).px(15.0).py(12.0).radius(radius::LG);
                let card = card.fill(palette.danger.surface.color()).border(1.0, palette.danger.foreground.color());
                card.child(sign(&WRONG, 13.0, palette.danger.foreground).mt(3.0)).child(inside)
            }
            TurnEnd::Empty => {
                let fact =
                    draw.words(draw.say(&self.words), TextSize::Label, Weight::Medium, palette.danger.on_surface);
                let why = self.detail.as_ref().map(|words| {
                    draw.words(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_secondary)
                });
                let ways = self.ways.iter().map(|(key, words, press)| {
                    Button::new(key.clone(), words.clone()).xs().drawn(draw, Some(draw.press(*press))).shrink_by(0.0)
                });
                let words = col().grow(1.0).shrink().min_w(200.0).gap(2.0).child(fact).children(why);
                let card = notice.max_w(ANSWER).flex_wrap().items_center().gaps(6.0, 12.0).px(13.0).py(9.0);
                let card = card.radius(radius::MD).fill(palette.danger.surface.color());
                outlined(card, palette.border_faint)
                    .child(sign(&WRONG, 14.0, palette.danger.on_surface))
                    .child(words)
                    .children(ways)
            }
        }
    }
}

static COMPACTED: Icon = stroked!(
    "history-compacted",
    "1.7",
    r#"<path d="M4 8V5a1 1 0 0 1 1-1h3M16 4h3a1 1 0 0 1 1 1v3M20 16v3a1 1 0 0 1-1 1h-3M8 20H5a1 1 0 0 1-1-1v-3M8 12h8"/>"#
);

/// Where the history before was shortened. A press shows what was kept of it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompactionNote {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub more: ChoiceLabel,
    /// What was kept, a [`Markdown`].
    pub kept: Vec<Node>,
}

impl CompactionNote {
    /// `label` says that it was shortened, `more` what a press shows. Without anything `kept` there is nothing
    /// to press.
    pub fn new(
        key: impl Into<NodeKey>,
        label: impl Into<ChoiceLabel>,
        more: impl Into<ChoiceLabel>,
        kept: Option<Markdown>,
    ) -> CompactionNote {
        let kept = kept.into_iter().map(|kept| kept.quiet().into()).collect();
        CompactionNote { key: key.into(), label: label.into(), more: more.into(), kept }
    }
}

impl Part for CompactionNote {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn nodes(&self) -> &[Node] {
        &self.kept
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.kept
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
        tell(Fact::Words(Some(&self.more)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let key = &*self.key;
        let is_open = !self.kept.is_empty() && draw.memory.is_unfolded(key, false);
        let quiet = |words: &ChoiceLabel| {
            draw.line(draw.say(words), TextSize::Caption, Weight::Regular, palette.text_muted).shrink_by(0.0)
        };
        let sign = rune::icon(&COMPACTED, 16.0).color(palette.text_muted.color()).a11y_hidden();
        let pill = row().key(key).items_center().gap(8.0).px(13.0).py(5.0).radius(radius::FULL);
        let pill = pill.fill(palette.muted_background.color()).border(1.0, palette.border_faint.color());
        let pill = pill.child(sign).child(quiet(&self.label));
        let pill = if self.kept.is_empty() {
            pill.role("note").label(draw.say(&self.label))
        } else {
            let said = format!("{} · {}", draw.say(&self.label), draw.say(&self.more));
            let dot = draw.line("·", TextSize::Caption, Weight::Regular, palette.text_muted).shrink_by(0.0);
            let pill = pill.child(dot).child(quiet(&self.more)).child(arrow(is_open, 12.0, palette.text_muted));
            let pill = pill.role(Role::Button.aria()).label(said).focusable(true).expanded(is_open);
            step_ring(pill, palette).press_on_return().on_press(fold(draw, key, !is_open))
        };
        let kept = is_open.then(|| {
            let body = col().w_full().max_w(720.0).mt(8.0).px(12.0).py(10.0).radius(radius::MD);
            let body = body.fill(palette.subtle_background.color()).border(1.0, palette.border_faint.color());
            col().w_full().items_center().px(12.0).child(body.children(draw.nodes(&self.kept)))
        });
        around(key, col().w_full().items_center().child(pill).children(kept))
    }
}

static PRODUCED: Icon = stroked!(
    "produced-file",
    "1.7",
    r#"<path d="M14 3H6a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V9z"/><path d="M14 3v6h6"/>"#
);

/// The widest a file under an answer gets.
const PRODUCED_WIDEST: f32 = 280.0;
/// The place its picture has where it was handed over, and the widest it gets there.
const HANDED_PICTURE: (f32, f32) = (76.0, 52.0);
const HANDED_WIDEST: f32 = 360.0;

/// A file that was made or changed in a turn, or handed over, under its answer. A press opens it beside the chat.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProducedFile {
    pub key: NodeKey,
    pub name: String,
    /// What a press on it is called, where that is more than its name.
    pub label: Option<String>,
    /// How large it is, in words.
    pub size: Option<String>,
    /// How many lines came and went.
    pub lines: Option<(u32, u32)>,
    /// What kind of file was handed over, in a word, and what it looks like small, as far as there is something to see.
    pub handed: Option<(String, Option<Picture>)>,
    pub press: Option<UiIntent>,
}

impl ProducedFile {
    pub fn new(key: impl Into<NodeKey>, name: impl Into<String>) -> ProducedFile {
        let (label, size, lines) = (None, None, None);
        ProducedFile { key: key.into(), name: name.into(), label, size, lines, handed: None, press: None }
    }

    with! {
        fn label(label: impl Into<String>) => label = Some(label.into());
        fn size(size: impl Into<String>) => size = Some(size.into());
        fn lines(lines: (u32, u32)) => lines = Some(lines);
        /// What a press sends. Without one the file only is named.
        fn press(intent: impl Into<UiIntent>) => press = Some(intent.into());
    }

    /// The assistant handed it over: it stands larger, with its `picture` or a sign before its name, and what `kind` of
    /// file it is.
    #[must_use]
    pub fn handed(mut self, kind: impl Into<String>, picture: Option<Picture>) -> ProducedFile {
        self.handed = Some((kind.into(), picture));
        self
    }

    /// What stands in it where it was handed over: its picture, its name and its `kind`.
    fn handed_over(&self, file: El, draw: &Draw<'_>, (kind, picture): &(String, Option<Picture>)) -> El {
        let palette = draw.palette();
        let place = row().size(HANDED_PICTURE.0, HANDED_PICTURE.1).shrink_by(0.0).center().radius(radius::MD);
        let place = place.border(1.0, palette.border.color()).fill(palette.accent_subtle.color()).a11y_hidden();
        let place = match picture {
            Some(Picture { width, height, rgba }) => {
                place.pixels_fit(&raster_pixels(*width, *height, rgba), SurfaceFit::Fill)
            }
            None => place.child(rune::icon(&PRODUCED, 17.0).color(palette.accent.color())),
        };
        let name = draw.line(self.name.clone(), TextSize::Small, Weight::Medium, palette.text_primary);
        let kind = draw.line(kind.clone(), TextSize::Micro, Weight::Regular, palette.text_muted);
        // The 7 and 12 of the style sheet, and its border: what is drawn here counts that as part of the inside.
        let file = file.max_w(HANDED_WIDEST).items_center().gap(11.0).py(8.0).pl(8.0).pr(13.0).radius(radius::LG);
        file.child(place).child(col().shrink().min_w(0.0).child(name).child(kind))
    }
}

impl Part for ProducedFile {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Button
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Sends(self.press));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let ink = if self.press.is_some() { palette.text_primary } else { palette.text_secondary };
        let file = row().key(&*self.key).fill(palette.panel_background.color());
        let file = file.label(self.label.clone().unwrap_or_else(|| self.name.clone()));
        let file = if let Some(handed) = &self.handed {
            outlined(self.handed_over(file, draw, handed), palette.border_faint)
        } else {
            let file = outlined(file, palette.border).max_w(PRODUCED_WIDEST).h(36.0).items_center().gap(8.0);
            let sign = rune::icon(&PRODUCED, 16.0).color(palette.text_muted.color());
            let file = file.pr(10.0).pl(8.0).radius(radius::MD).child(sign.shrink_by(0.0).a11y_hidden());
            let file = file.child(draw.line(self.name.clone(), TextSize::Small, Weight::Regular, ink));
            let size = self.size.as_ref().map(|size| {
                let words = draw.label(size.clone(), TextSize::Caption, Weight::Regular, palette.text_muted);
                words.nowrap().shrink_by(0.0).font_features([(*b"tnum", 1)])
            });
            let lines = self.lines.map(|(came, went)| counts(draw, TextSize::Caption, came, went));
            file.children(size).children(lines)
        };
        let Some(press) = self.press else { return file.role("none") };
        let file = file.role(Role::Button.aria()).focusable(true).hover_fill(palette.muted_background.color());
        step_ring(file, palette).press_on_return().on_press(draw.press(press))
    }
}
