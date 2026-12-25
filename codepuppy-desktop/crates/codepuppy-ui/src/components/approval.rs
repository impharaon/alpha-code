//! `ApprovalDockCard`: the engine asks before it does something. The card stands over the place where one
//! writes and holds nothing up. For a permission nothing goes on without, see
//! [`ConsentDialog`](super::ConsentDialog).

use rune::{El, col, row};

use super::badge::drawn_risk;
use super::draw::{Draw, Mark, around, outlined, raised_clipped, rest, wrapping_row};
use super::layout::{TextSize, Weight};
use super::{
    Button, ButtonLook, ChoiceLabel, Fact, Node, NodeKey, OptionalLabel, Part, Places, Risk, Role, UiIntent, Width,
};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::render::approval_part_key;
use crate::tokens::{leading, radius};

/// The three answers to a question of the engine, by the same names everywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ApprovalDecision {
    Deny,
    AllowOnce,
    AllowAlways,
}

impl ApprovalDecision {
    /// In the order of the buttons.
    pub const ALL: [ApprovalDecision; 3] = [Self::Deny, Self::AllowOnce, Self::AllowAlways];

    /// The key of its button is `{key}:{part}`.
    pub const fn part(self) -> &'static str {
        match self {
            Self::Deny => "deny",
            Self::AllowOnce => "allow-once",
            Self::AllowAlways => "allow-always",
        }
    }

    const fn word(self) -> Message {
        match self {
            Self::Deny => Message::ApprovalDeny,
            Self::AllowOnce => Message::ApprovalAllowOnce,
            Self::AllowAlways => Message::ApprovalAllowAlways,
        }
    }

    const fn look(self) -> ButtonLook {
        match self {
            Self::Deny => ButtonLook::Ghost,
            Self::AllowOnce => ButtonLook::Primary,
            Self::AllowAlways => ButtonLook::Secondary,
        }
    }

    const fn at(self) -> usize {
        self as usize
    }
}

/// What of an answer is on its way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Pending {
    #[default]
    None,
    /// The whole card waits.
    All,
    /// This one was pressed: its button turns, and the others wait.
    One(ApprovalDecision),
}

/// One answer on the card.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Decision {
    pub press: Option<UiIntent>,
    pub label: Option<ChoiceLabel>,
    pub is_held: bool,
}

/// What the engine asks: the title and how much it could harm, what it is about, and the answers. An answer
/// without anything to send has no button.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApprovalDockCard {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    pub icon: Option<IconName>,
    pub risk: Option<Risk>,
    pub risk_label: Option<ChoiceLabel>,
    pub decisions: [Decision; 3],
    pub pending: Pending,
    pub note: Option<ChoiceLabel>,
    pub is_first: bool,
    pub places: Places<5>,
}

impl ApprovalDockCard {
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>) -> ApprovalDockCard {
        let key = key.into();
        let places = Places::new(&key);
        ApprovalDockCard {
            key,
            title: title.into(),
            icon: None,
            risk: None,
            risk_label: None,
            decisions: Default::default(),
            pending: Pending::default(),
            note: None,
            is_first: false,
            places,
        }
    }

    with! {
        fn icon(name: IconName) => icon = Some(name);
        /// How much it could harm.
        fn risk(risk: impl Into<Risk>) => risk = Some(risk.into());
        /// Other words for the risk than its own.
        fn risk_label(words: impl Into<OptionalLabel>) => risk_label = words.into().0;
        /// Which answer is on its way.
        fn pending(pending: Pending) => pending = pending;
        /// What is said at the left of the buttons.
        fn note(words: impl Into<OptionalLabel>) => note = words.into().0;
        /// 「允许一次」 has the keyboard when the card appears: only where the card was called for.
        fn first() => is_first = true;
    }
    places! {
        /// A picture before the title, in place of the icon.
        fn lead => 0;
        /// What it is about, mostly an [`ApprovalTarget`].
        fn children => 1;
        /// How it is doing, at the right of the title.
        fn status => 2;
        /// Who asks: an [`ApprovalProvenance`].
        fn provenance => 3;
        /// What stands at the foot when the card has no answers: the buttons of a form.
        fn footer => 4;
    }

    /// 「拒绝」 sends this.
    #[must_use]
    pub fn deny(self, intent: impl Into<UiIntent>) -> ApprovalDockCard {
        self.answer(ApprovalDecision::Deny, intent)
    }

    /// 「允许一次」 sends this.
    #[must_use]
    pub fn allow_once(self, intent: impl Into<UiIntent>) -> ApprovalDockCard {
        self.answer(ApprovalDecision::AllowOnce, intent)
    }

    /// 「始终允许」 sends this. What has to be asked every time goes without it.
    #[must_use]
    pub fn allow_always(self, intent: impl Into<UiIntent>) -> ApprovalDockCard {
        self.answer(ApprovalDecision::AllowAlways, intent)
    }

    fn answer(mut self, decision: ApprovalDecision, intent: impl Into<UiIntent>) -> ApprovalDockCard {
        self.decisions[decision.at()].press = Some(intent.into());
        self
    }

    /// Other words for one answer.
    #[must_use]
    pub fn label(mut self, decision: ApprovalDecision, words: impl Into<ChoiceLabel>) -> ApprovalDockCard {
        self.decisions[decision.at()].label = Some(words.into());
        self
    }

    /// One answer cannot be given yet: what it is about is still being looked up.
    #[must_use]
    pub fn hold(mut self, decision: ApprovalDecision, is_held: bool) -> ApprovalDockCard {
        self.decisions[decision.at()].is_held = is_held;
        self
    }

    /// The buttons of the answers that can be given.
    fn buttons(&self, draw: &Draw<'_>) -> Vec<El> {
        let drawn = ApprovalDecision::ALL.into_iter().filter_map(|decision| {
            let answer = &self.decisions[decision.at()];
            let press = answer.press?;
            let label = answer.label.clone().unwrap_or_else(|| decision.word().into());
            let mut button = Button::new(approval_part_key(&self.key, decision.part()), label).sm();
            button = button.look(decision.look());
            button = match self.pending {
                Pending::One(pressed) if pressed == decision => button.busy(true),
                Pending::None => button.enabled(!answer.is_held),
                _ => button.enabled(false),
            };
            Some(button.drawn(draw, Some(draw.press(press))))
        });
        drawn.collect()
    }
}

impl Part for ApprovalDockCard {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Region
    }

    fn nodes(&self) -> &[Node] {
        &self.places.0
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.places.0
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.title)));
        tell(Fact::Words(self.risk_label.as_ref()));
        tell(Fact::Words(self.note.as_ref()));
        for decision in &self.decisions {
            tell(Fact::Words(decision.label.as_ref()));
            tell(Fact::Sends(decision.press));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let lead = self.places.at(0);
        let lead = if lead.is_empty() {
            self.icon.map(|name| icon(name, 16.0, palette.text_secondary)).into_iter().collect()
        } else {
            draw.nodes(lead)
        };
        let title = draw.heading(&self.title, TextSize::Label, 3).key(approval_part_key(&self.key, "title"));
        let risk = self.risk.map(|risk| {
            let words = self.risk_label.as_ref().map(|words| draw.say(words));
            drawn_risk(draw, risk, words).key(approval_part_key(&self.key, "risk"))
        });
        let head = wrapping_row()
            .gap(8.0)
            .pt(12.0)
            .px(14.0)
            .pb(8.0)
            .children(lead)
            .child(title)
            .children(risk)
            .child(rest(8.0))
            .children(draw.nodes(self.places.at(2)))
            .children(draw.nodes(self.places.at(3)));
        let body = col().gap(8.0).px(14.0).pb(12.0).children(draw.in_column(self.places.at(1)));
        let buttons = self.buttons(draw);
        let foot = if buttons.is_empty() {
            draw.in_column(self.places.at(4))
        } else {
            let note = self
                .note
                .as_ref()
                .map(|note| draw.words(draw.say(note), TextSize::Label, Weight::Regular, palette.text_muted));
            let foot = wrapping_row()
                .key(approval_part_key(&self.key, "actions"))
                .justify_end()
                .gap(8.0)
                .px(14.0)
                .pt(11.0)
                .pb(10.0)
                .fill(palette.subtle_background.color())
                .border_sides([1.0, 0.0, 0.0, 0.0], palette.border_faint.color());
            vec![foot.child(draw.beside_buttons(row()).children(note)).children(buttons)]
        };
        let card = col().key(&*self.key).role(Role::Region.aria()).label(draw.say(&self.title));
        let card = card.padding(1.0).child(head).child(body).children(foot);
        let raised = |card| around(&self.key, raised_clipped(card, palette, draw.theme.shadows.md));
        if !self.is_first {
            return raised(card);
        }
        let first = approval_part_key(&self.key, ApprovalDecision::AllowOnce.part());
        // It is 8 points over the composer, and what else stands there 10.
        raised(card.on_mount_any(move |tx| tx.focus(first.clone(), true))).mb(-2.0)
    }
}

/// What an [`ApprovalDockCard`] is about: words, and the whole of the file, the address or the command. It
/// is never cut off.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApprovalTarget {
    pub key: NodeKey,
    pub what: Option<ChoiceLabel>,
    pub target: Option<String>,
    pub badge: Vec<Node>,
}

impl ApprovalTarget {
    /// The file, the address or the command.
    pub fn new(key: impl Into<NodeKey>, target: impl Into<String>) -> ApprovalTarget {
        ApprovalTarget { key: key.into(), what: None, target: Some(target.into()), badge: Vec::new() }
    }

    /// Only words.
    pub fn words(key: impl Into<NodeKey>, what: impl Into<ChoiceLabel>) -> ApprovalTarget {
        ApprovalTarget { key: key.into(), what: Some(what.into()), target: None, badge: Vec::new() }
    }

    with! {
        /// What is done with it, before it.
        fn what(words: impl Into<OptionalLabel>) => what = words.into().0;
        /// Badges after it.
        fn badge(nodes: Vec<Node>) => badge = nodes;
    }
}

impl Part for ApprovalTarget {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn nodes(&self) -> &[Node] {
        &self.badge
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut self.badge
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.what.as_ref()));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let what = self
            .what
            .as_ref()
            .map(|what| draw.words(draw.say(what), TextSize::Label, Weight::Regular, palette.text_primary));
        let target = self.target.as_ref().map(|target| {
            let style = draw.theme.typography.code(TextSize::Caption.points(&draw.theme.typography));
            let line = style.size * leading::NORMAL;
            let words = rune::text(target.clone()).font(style.lh(line)).color(palette.text_primary.color());
            let ground = row().min_h(30.0).items_center().max_w_full().px(10.0).py(5.0).radius(radius::MD);
            let ground = outlined(ground.fill(palette.code_background.color()), palette.border_faint);
            ground.shrink().child(words.shrink().wrap())
        });
        let line = wrapping_row().key(&*self.key).gap(8.0);
        line.children(what).children(target).children(draw.nodes(&self.badge))
    }
}

/// Where a question comes from: this Mac, the cloud, the name of a connector.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApprovalProvenance {
    pub key: NodeKey,
    pub label: ChoiceLabel,
    pub mark: Option<Mark>,
}

impl ApprovalProvenance {
    pub fn new(key: impl Into<NodeKey>, label: impl Into<ChoiceLabel>) -> ApprovalProvenance {
        ApprovalProvenance { key: key.into(), label: label.into(), mark: None }
    }

    with! {
        /// An icon, or the mark of a product.
        fn mark(mark: impl Into<Mark>) => mark = Some(mark.into());
    }
}

impl Part for ApprovalProvenance {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Text
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(Some(&self.label)));
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let words = draw.say(&self.label);
        row()
            .key(&*self.key)
            .role(Role::Text.aria())
            .label(words.clone())
            .items_center()
            .gap(4.0)
            .px(6.0)
            .py(draw.inset(18.0, TextSize::Micro))
            .radius(radius::XS)
            .max_w_full()
            .fill(palette.muted_background.color())
            .children(self.mark.as_ref().map(|mark| draw.mark(mark, 12.0, palette.text_secondary)))
            .child(draw.label(words, TextSize::Micro, Weight::Medium, palette.text_secondary))
    }
}
