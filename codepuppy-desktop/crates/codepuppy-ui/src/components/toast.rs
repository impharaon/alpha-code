//! `Toasts`: what came of something, in the corner of the window.

use rune::{El, LiveRegion, Transition, col, row};

use super::draw::{Draw, over_window, popup_surface};
use super::layout::{TextSize, Weight};
use super::{Button, ChoiceLabel, Fact, NodeKey, OptionalLabel, Part, Role, UiIntent, Width};
use crate::icons::{IconName, icon};

/// What a toast tells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToastLook {
    /// Words only.
    #[default]
    Plain,
    Success,
    Error,
    Warning,
    Info,
    /// It is still going on.
    Busy,
}

/// One result, in one sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Toast {
    pub key: NodeKey,
    pub look: ToastLook,
    pub title: ChoiceLabel,
    pub detail: Option<ChoiceLabel>,
    pub action: Option<(ChoiceLabel, UiIntent)>,
}

impl Toast {
    pub fn new(key: impl Into<NodeKey>, look: ToastLook, title: impl Into<ChoiceLabel>) -> Toast {
        Toast { key: key.into(), look, title: title.into(), detail: None, action: None }
    }

    with! {
        /// A second line.
        fn detail(words: impl Into<OptionalLabel>) => detail = words.into().0;
    }

    /// A button at its end: undo, try again.
    #[must_use]
    pub fn action(mut self, label: impl Into<ChoiceLabel>, intent: impl Into<UiIntent>) -> Toast {
        self.action = Some((label.into(), intent.into()));
        self
    }

    /// How long the page shows it, in seconds: 4, or until the user answers a failure with an action.
    pub fn seconds(&self) -> Option<u32> {
        let stays = self.look == ToastLook::Busy || self.look == ToastLook::Error && self.action.is_some();
        (!stays).then_some(4)
    }

    fn drawn(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let mark = match self.look {
            ToastLook::Plain => None,
            ToastLook::Success => Some(icon(IconName::CircleCheck, 16.0, palette.success.foreground)),
            ToastLook::Error => Some(icon(IconName::CircleX, 16.0, palette.danger.foreground)),
            ToastLook::Warning => Some(icon(IconName::CircleAlert, 16.0, palette.text_primary)),
            ToastLook::Info => Some(icon(IconName::Info, 16.0, palette.text_primary)),
            ToastLook::Busy => Some(draw.loader(16.0, palette.text_primary)),
        };
        let words = |words: &ChoiceLabel, size, weight, ink| draw.words(draw.say(words), size, weight, ink);
        let title = words(&self.title, TextSize::Label, Weight::Medium, palette.text_primary);
        let detail =
            self.detail.as_ref().map(|detail| words(detail, TextSize::Caption, Weight::Regular, palette.text_muted));
        let action = self.action.as_ref().map(|(label, intent)| {
            let button = Button::new(format!("{}:action", self.key), label.clone()).sm();
            button.drawn(draw, Some(draw.press(*intent)))
        });
        let from_below = Transition::asymmetric(Transition::offset(0.0, 16.0), Transition::opacity());
        popup_surface(row(), draw.theme)
            .key(&*self.key)
            .role(Role::Status.aria())
            .label(draw.say(&self.title))
            .live_region(LiveRegion::Polite)
            .hit()
            .transition(from_below)
            .items_center()
            .gap(10.0)
            .pt(12.0)
            .pr(12.0)
            .pb(12.0)
            .pl(14.0)
            .w(340.0)
            .max_w_full()
            .children(mark)
            .child(col().grow(1.0).shrink().child(title).children(detail))
            .children(action)
    }
}

/// The results shown now, the newest last, in the lower right corner over everything else: at most four. A
/// window has one, last in its tree. The page takes a toast away after [`Toast::seconds`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Toasts {
    pub key: NodeKey,
    pub toasts: Vec<Toast>,
}

impl Toasts {
    pub fn new(key: impl Into<NodeKey>, toasts: Vec<Toast>) -> Toasts {
        Toasts { key: key.into(), toasts }
    }
}

impl Part for Toasts {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Group
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        for toast in &self.toasts {
            tell(Fact::Words(Some(&toast.title)));
            tell(Fact::Words(toast.detail.as_ref()));
            if let Some((label, intent)) = &toast.action {
                tell(Fact::Words(Some(label)));
                tell(Fact::Sends(Some(*intent)));
            }
        }
    }

    fn width(&self) -> Width {
        Width::Own
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let first = self.toasts.len().saturating_sub(4);
        let list = col()
            .key(&*self.key)
            .pin(None, None, Some(24.0), Some(24.0))
            .items_end()
            .gap(14.0)
            .animated_changes()
            .modal_exempt(true)
            .children(self.toasts[first..].iter().map(|toast| toast.drawn(draw)));
        over_window(&self.key, [list])
    }
}
