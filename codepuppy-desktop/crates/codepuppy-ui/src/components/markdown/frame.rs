//! The frame of a drawing in an answer (`DiagramFrame` of the released client): what it is, how large it is
//! drawn, and the buttons for it.

use rune::{El, TxHandler, col, row};

use crate::Role;
use crate::components::IconButton;
use crate::components::code::copy_button;
use crate::components::draw::{Draw, outlined, ringed};
use crate::components::layout::{TextSize, Weight};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::render::UiIntent;
use crate::tokens::radius;

/// How large a drawing can be drawn, and the steps between, in hundredths of its size.
const LEAST: u16 = 50;
const MOST: u16 = 300;
const STEP: u16 = 25;

/// The room around the drawing.
const ROOM: f32 = 16.0;

pub(super) struct Frame<'a> {
    pub key: &'a str,
    pub icon: IconName,
    pub title: String,
    pub source: &'a str,
    /// What the button that saves the numbers behind the drawing sends, and the one that opens the drawing by
    /// itself.
    pub save: Option<UiIntent>,
    pub open: Option<UiIntent>,
}

impl Frame<'_> {
    /// The frame around what `inside` draws in a width, so many times as large.
    pub fn drawn(&self, draw: &Draw<'_>, inside: impl FnOnce(f32, f32) -> El) -> El {
        let palette = draw.palette();
        let zoom = draw.memory.zoom_of(self.key);
        let body = format!("{}:inside", self.key);
        let width = match draw.memory.width_of(&body) {
            width if width > 0.0 => width,
            _ => super::WIDEST,
        };
        let inside = inside((width - 2.0 * ROOM).max(1.0), f32::from(zoom) / 100.0);
        let place = row().items_start().padding(ROOM).child(inside);
        let scroller = col().key(body.clone()).w_full().scroll_x().child(place);
        let body = draw.measured(&body, scroller).fill(palette.subtle_background.color());

        let frame = col().key(self.key.to_owned()).role("figure").label(&*self.title).w_full().padding(1.0);
        let frame = frame.radius(radius::LG).clip_rounded(radius::LG).fill(palette.panel_background.color());
        outlined(frame, palette.border).child(self.bar(draw, zoom)).child(body)
    }

    fn bar(&self, draw: &Draw<'_>, zoom: u16) -> El {
        let palette = draw.palette();
        let name = draw.line(&*self.title, TextSize::Label, Weight::Medium, palette.text_primary);
        let name = row()
            .min_w(0.0)
            .grow(1.0)
            .shrink()
            .items_center()
            .gap(6.0)
            .child(icon(self.icon, 14.0, palette.text_primary).shrink_by(0.0))
            .child(row().min_w(0.0).shrink().child(name));
        let button = |part: &str, icon, name: Message| IconButton::new(format!("{}:{part}", self.key), icon, name).sm();
        let sized = |part, icon, name, next: Option<u16>| {
            let button = button(part, icon, name).enabled(next.is_some());
            button.drawn(draw, next.map(|next| self.resized(draw, next)))
        };
        let smaller = zoom.checked_sub(STEP).filter(|next| *next >= LEAST);
        let larger = Some(zoom + STEP).filter(|next| *next <= MOST);
        let sent = |part, icon, name, press: Option<UiIntent>| {
            let press = draw.press(press?);
            Some(button(part, icon, name).drawn(draw, Some(press)))
        };
        let bar = row().w_full().h(36.0).shrink_by(0.0).items_center().gap(2.0).pl(10.0).pr(4.0);
        let bar = bar.border_sides([0.0, 0.0, 1.0, 0.0], palette.border_faint.color());
        bar.child(name)
            .child(sized("smaller", IconName::MagnifierMinus, Message::WorkspacePreviewZoomOut, smaller))
            .child(self.actual(draw, zoom))
            .child(sized("larger", IconName::MagnifierPlus, Message::WorkspacePreviewZoomIn, larger))
            .children(sent("save", IconName::Download, Message::AnswerChartSave, self.save))
            .child(copy_button(draw, format!("{}:copy", self.key), Message::AnswerCopySource, self.source))
            .children(sent("open", IconName::Maximize, Message::AnswerOpenBlock, self.open))
    }

    /// Says how large the drawing is, and draws it in its own size again.
    fn actual(&self, draw: &Draw<'_>, zoom: u16) -> El {
        let palette = draw.palette();
        let words = draw.line(format!("{zoom}%"), TextSize::Caption, Weight::Regular, palette.text_muted);
        let words = words.font_features([(*b"tnum", 1)]).group_color(palette.text_primary.color());
        let name = draw.word(Message::AnswerActualSize);
        let button = row().key(format!("{}:actual", self.key)).role(Role::Button.aria()).label(name).help(name);
        let button = button.min_w(40.0).h(24.0).shrink_by(0.0).items_center().justify_center().radius(radius::SM);
        let button = button.focusable(true).hover_group_pointer().child(words);
        ringed(button, palette).press_on_return().on_press(self.resized(draw, 100))
    }

    fn resized(&self, draw: &Draw<'_>, hundredths: u16) -> TxHandler {
        let (memory, key) = (draw.memory.clone(), self.key.to_owned());
        TxHandler::any(move |_| memory.zoom(&key, hundredths))
    }
}
