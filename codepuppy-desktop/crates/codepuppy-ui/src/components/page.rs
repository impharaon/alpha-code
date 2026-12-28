//! `PageScaffold` and `Breadcrumb`: the head of a page and the column under it. The frame of the window
//! scrolls the page and keeps it from the edges.

use rune::{El, col, row};

use super::draw::{Draw, ringed, soft, wrapping_row};
use super::layout::{TextSize, Weight};
use super::{ChoiceLabel, Fact, Node, NodeKey, Part, Places, Role, UiIntent};
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::tokens::radius;

/// A page: its title with the buttons at the right, and what is on it.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PageScaffold {
    pub key: NodeKey,
    pub title: ChoiceLabel,
    pub is_centered: bool,
    pub is_sticky: bool,
    pub places: Places<3>,
}

impl PageScaffold {
    /// As wide as the window allows, up to 1040 points.
    pub fn new(key: impl Into<NodeKey>, title: impl Into<ChoiceLabel>) -> PageScaffold {
        let key = key.into();
        let places = Places::new(&key);
        PageScaffold { key, title: title.into(), is_centered: false, is_sticky: false, places }
    }

    with! {
        /// A page to read or to set something: 720 points in the middle.
        fn centered() => is_centered = true;
        /// A long list: the title and its buttons stay at the top while the page scrolls under them. The
        /// page is on the grey ground of the settings.
        fn sticky() => is_sticky = true;
    }
    places! {
        fn children => 0;
        /// The buttons at the right of the title.
        fn actions => 1;
        /// Where the page is, over the title: a [`Breadcrumb`].
        fn breadcrumb => 2;
    }
}

/// How wide a page to read is.
const CENTERED: f32 = 720.0;

impl Part for PageScaffold {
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
        tell(Fact::Words(Some(&self.title)));
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let actions = self.places.at(1);
        let actions = (!actions.is_empty())
            .then(|| row().items_center().gap(8.0).flex_wrap().max_w_full().children(draw.nodes(actions)));
        let title = draw.beside_buttons(col()).child(draw.heading(&self.title, TextSize::Display, 1));
        let head = wrapping_row().key(format!("{}:head", self.key)).role("none").gap(12.0).min_h(36.0);
        let head = head.child(title).children(actions);
        let head = if self.is_sticky {
            // It reaches over the room the frame leaves above a page, so that it is as far from the edge when it stays.
            let head = head.mt(-32.0).pt(24.0).pb(12.0).mb(8.0).fill(draw.palette().subtle_background.color());
            head.sticky_top(0.0)
        } else {
            head.mb(24.0)
        };
        let page = col().key(&*self.key).w_full().children(draw.nodes(self.places.at(2))).child(head);
        let page = page.children(draw.in_column(self.places.at(0)));
        if self.is_centered { page.max_w(CENTERED).self_center() } else { page }
    }
}

/// One place on the way to a page.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Crumb {
    pub label: ChoiceLabel,
    /// What a press on it sends; the last one, where one is, has none.
    pub press: Option<UiIntent>,
}

/// The way to where one is, each place but the last a button that leads back there.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Breadcrumb {
    pub key: NodeKey,
    pub crumbs: Vec<Crumb>,
}

impl Breadcrumb {
    pub fn new(key: impl Into<NodeKey>) -> Breadcrumb {
        Breadcrumb { key: key.into(), crumbs: Vec::new() }
    }

    /// One more place that a press leads to.
    #[must_use]
    pub fn to(mut self, label: impl Into<ChoiceLabel>, press: impl Into<UiIntent>) -> Breadcrumb {
        self.crumbs.push(Crumb { label: label.into(), press: Some(press.into()) });
        self
    }

    /// Where one is.
    #[must_use]
    pub fn here(mut self, label: impl Into<ChoiceLabel>) -> Breadcrumb {
        self.crumbs.push(Crumb { label: label.into(), press: None });
        self
    }
}

impl Part for Breadcrumb {
    fn key(&self) -> &str {
        &self.key
    }

    fn role(&self) -> Role {
        Role::Navigation
    }

    fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        for crumb in &self.crumbs {
            tell(Fact::Words(Some(&crumb.label)));
            tell(Fact::Sends(crumb.press));
        }
    }

    fn draw(&self, draw: &Draw<'_>) -> El {
        let palette = draw.palette();
        let crumbs = self.crumbs.iter().enumerate().flat_map(|(index, crumb)| {
            let before = (index > 0).then(|| icon(IconName::ChevronRight, 12.0, palette.text_disabled));
            let words = draw.say(&crumb.label);
            let place = row().px(4.0).py(2.0).radius(radius::XS).max_w_full();
            let place = match crumb.press {
                Some(press) => {
                    let ink = palette.text_muted;
                    let label = draw.label(words.clone(), TextSize::Small, Weight::Regular, ink);
                    let place = place
                        .key(super::item::item_key(&self.key, index))
                        .role("link")
                        .label(words)
                        .focusable(true)
                        .hover_group_pointer()
                        .hover_fill(palette.overlay_hover.color())
                        .child(label.group_color(palette.text_primary.color()));
                    ringed(soft(place), palette).press_on_return().on_press(draw.press(press))
                }
                None => {
                    let words = draw.words(words, TextSize::Small, Weight::Medium, palette.text_primary);
                    let style = draw.style(TextSize::Small, Weight::Medium);
                    place.child(words.font(style.lh(style.size * crate::tokens::leading::SNUG)))
                }
            };
            before.into_iter().chain([place])
        });
        let path = wrapping_row().key(&*self.key).role(Role::Navigation.aria());
        path.label(draw.word(Message::CommonLocation)).gap(4.0).children(crumbs)
    }
}
