//! The sidebar of a window, as the released client has it (`ContextualSidebar`, `design-system/spatial`): a
//! head with a search under it, a list that scrolls between them and the foot. It keeps nothing: what is
//! folded and which entry is selected is said by who makes it.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::{Arc, LazyLock};

use rune::{El, ScrollSpec, Shadow, TextStyle, col, el, icon, row, text};

use crate::components::{Badge, KeyHints, Loader, Status, StatusMark};
use crate::frame::{colours, icon_button, medium};
use crate::icons::{BrandName, IconName, brand_icon};
use crate::render::{RenderContext, UiIntent, WindowParts, label_text, raster_pixels, render_with};
use crate::theme::Tone;
use crate::widgets::control_label;
use crate::{ChoiceLabel, Node, Role};

/// Height of a row, of one with a second line and of the name of a section.
const ROW_HEIGHT: f32 = 30.0;
const TALL_ROW_HEIGHT: f32 = 44.0;
const TITLE_HEIGHT: f32 = 28.0;
const ROW_RADIUS: f32 = 8.0;
/// Where a row begins that stands under another.
const NESTED_FROM: f32 = 32.0;

/// What stands left of a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextualSidebar {
    /// Names the sidebar; what scrolls in it keeps its place under this key.
    pub key: &'static str,
    pub title: ChoiceLabel,
    /// The mark of the product stands before the title.
    pub is_branded: bool,
    /// The way back to where this sidebar was opened from, before the title.
    pub back: Option<SideButton>,
    pub buttons: Vec<SideButton>,
    pub search: Option<SideSearch>,
    /// Narrows the list.
    pub filter: Option<Node>,
    pub parts: Vec<SidePart>,
    /// Stays below the list.
    pub foot: Vec<SidePart>,
}

/// A button that is an icon, read as its label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideButton {
    pub key: String,
    pub icon: IconName,
    pub label: ChoiceLabel,
    pub press: UiIntent,
}

/// Opens the search: it looks like the field that comes then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideSearch {
    pub key: &'static str,
    pub label: ChoiceLabel,
    /// Its shortcut, as the user sees it.
    pub keys: String,
    pub press: UiIntent,
}

/// One thing in the list of a sidebar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SidePart {
    Section(SideSection),
    Row(SideRow),
    /// What stands there when there is no list: still loading, failed, nothing yet.
    Page(Node),
}

/// Rows with a name over them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideSection {
    pub key: String,
    pub title: ChoiceLabel,
    /// More about it, under the pointer.
    pub hint: Option<String>,
    /// Whether it is folded, and what a press on its name does then. Without it the name is only that.
    pub fold: Option<(bool, UiIntent)>,
    /// How many there are.
    pub count: Option<String>,
    pub buttons: Vec<SideButton>,
    /// What can be done with it: a [`Menu`](crate::Menu) behind a small button.
    pub menu: Option<Node>,
    pub parts: Vec<SidePart>,
}

/// One entry. A press anywhere on it opens what it is about; its menu shows while the pointer or the
/// keyboard is on it, in the place of what stands at its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SideRow {
    pub key: String,
    pub label: ChoiceLabel,
    pub press: UiIntent,
    pub lead: Option<SideMark>,
    /// The second line.
    pub detail: Option<String>,
    /// What stands at its end, one beside the other.
    pub end: Vec<SideMark>,
    /// What can be done with it: a [`Menu`](crate::Menu) behind a small button.
    pub menu: Option<Node>,
    pub level: SideLevel,
    /// The window shows what it leads to.
    pub is_selected: bool,
}

/// What stands at the beginning or the end of a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SideMark {
    Icon(IconName),
    /// The mark of the product it is for.
    Brand(BrandName),
    /// An icon that says something by itself, read as its label.
    Sign(IconName, ChoiceLabel),
    /// How it is going, as a dot, read as its label.
    Dot(Status, ChoiceLabel),
    /// The same with the label beside the dot.
    Status(Status, ChoiceLabel),
    /// It runs, read as its label.
    Running(ChoiceLabel),
    /// The same with the label beside it.
    Busy(ChoiceLabel),
    /// How many things of it want a look, read as its label.
    Count(usize, ChoiceLabel),
    Words(ChoiceLabel),
}

/// Where a row stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SideLevel {
    #[default]
    Top,
    /// Under the name of its section.
    Nested,
    /// There too, and less than the others: what brings more of them.
    More,
}

impl SideButton {
    pub fn new(key: impl Into<String>, icon: IconName, label: ChoiceLabel, press: UiIntent) -> SideButton {
        SideButton { key: key.into(), icon, label, press }
    }
}

impl SideRow {
    pub fn new(key: impl Into<String>, label: ChoiceLabel, press: UiIntent) -> SideRow {
        SideRow {
            key: key.into(),
            label,
            press,
            lead: None,
            detail: None,
            end: Vec::new(),
            menu: None,
            level: SideLevel::Top,
            is_selected: false,
        }
    }

    pub fn lead(self, mark: SideMark) -> SideRow {
        SideRow { lead: Some(mark), ..self }
    }

    pub fn selected(self, is_selected: bool) -> SideRow {
        SideRow { is_selected, ..self }
    }
}

impl SideSection {
    pub fn new(key: impl Into<String>, title: ChoiceLabel, parts: Vec<SidePart>) -> SideSection {
        SideSection {
            key: key.into(),
            title,
            hint: None,
            fold: None,
            count: None,
            buttons: Vec::new(),
            menu: None,
            parts,
        }
    }
}

impl ContextualSidebar {
    /// One that only has a name.
    pub const fn new(key: &'static str, title: ChoiceLabel) -> ContextualSidebar {
        ContextualSidebar {
            key,
            title,
            is_branded: false,
            back: None,
            buttons: Vec::new(),
            search: None,
            filter: None,
            parts: Vec::new(),
            foot: Vec::new(),
        }
    }

    /// Every section and row of it, folded ones left out.
    pub fn rows(&self) -> Vec<&SideRow> {
        let mut rows = Vec::new();
        self.each_part(&mut |part| {
            if let SidePart::Row(row) = part {
                rows.push(row);
            }
        });
        rows
    }

    /// The row keyed `key`.
    pub fn row(&self, key: &str) -> Option<&SideRow> {
        self.rows().into_iter().find(|row| row.key == key)
    }

    pub fn sections(&self) -> Vec<&SideSection> {
        let mut sections = Vec::new();
        self.each_part(&mut |part| {
            if let SidePart::Section(section) = part {
                sections.push(section);
            }
        });
        sections
    }

    fn each_part<'a>(&'a self, look: &mut dyn FnMut(&'a SidePart)) {
        fn go<'a>(parts: &'a [SidePart], look: &mut dyn FnMut(&'a SidePart)) {
            for part in parts {
                look(part);
                if let SidePart::Section(section) = part {
                    go(&section.parts, look);
                }
            }
        }
        go(&self.parts, look);
        go(&self.foot, look);
    }

    /// The trees in it.
    pub(crate) fn nodes(&self) -> Vec<&Node> {
        let mut nodes: Vec<&Node> = self.filter.iter().collect();
        self.each_part(&mut |part| {
            nodes.extend(match part {
                SidePart::Page(node) => Some(node),
                SidePart::Section(section) => section.menu.as_ref(),
                SidePart::Row(row) => row.menu.as_ref(),
            });
        });
        nodes
    }

    /// The trees in it, to change them.
    pub(crate) fn nodes_mut(&mut self) -> Vec<&mut Node> {
        fn go<'a>(parts: &'a mut [SidePart], nodes: &mut Vec<&'a mut Node>) {
            for part in parts {
                match part {
                    SidePart::Page(node) => nodes.push(node),
                    SidePart::Section(section) => {
                        nodes.extend(&mut section.menu);
                        go(&mut section.parts, nodes);
                    }
                    SidePart::Row(row) => nodes.extend(&mut row.menu),
                }
            }
        }
        let mut nodes: Vec<&mut Node> = self.filter.iter_mut().collect();
        go(&mut self.parts, &mut nodes);
        go(&mut self.foot, &mut nodes);
        nodes
    }

    /// Everything it says, and every key in it.
    fn words_and_keys(&self) -> (Vec<&ChoiceLabel>, Vec<&str>) {
        let mut words: Vec<&ChoiceLabel> = vec![&self.title];
        let mut keys = Vec::new();
        let mut buttons: Vec<&SideButton> = self.back.iter().chain(&self.buttons).collect();
        words.extend(self.search.iter().map(|search| &search.label));
        self.each_part(&mut |part| match part {
            SidePart::Section(section) => {
                keys.push(section.key.as_str());
                words.push(&section.title);
                buttons.extend(&section.buttons);
            }
            SidePart::Row(row) => {
                keys.push(row.key.as_str());
                words.push(&row.label);
                words.extend(row.lead.iter().chain(&row.end).filter_map(SideMark::words));
            }
            SidePart::Page(_) => {}
        });
        for button in buttons {
            keys.push(&button.key);
            words.push(&button.label);
        }
        (words, keys)
    }

    /// The messages it says.
    pub(crate) fn messages(&self) -> Vec<&'static str> {
        self.words_and_keys().0.into_iter().filter_map(ChoiceLabel::message_key).collect()
    }

    /// Whether no two things in it have the same key.
    pub(crate) fn has_keys_of_its_own(&self) -> bool {
        let mut seen = BTreeSet::new();
        self.words_and_keys().1.into_iter().all(|key| seen.insert(key))
    }
}

impl SideMark {
    const fn words(&self) -> Option<&ChoiceLabel> {
        match self {
            Self::Icon(_) | Self::Brand(_) => None,
            Self::Sign(_, words) | Self::Dot(_, words) | Self::Status(_, words) => Some(words),
            Self::Running(words) | Self::Busy(words) | Self::Words(words) | Self::Count(_, words) => Some(words),
        }
    }
}

/// What draws one sidebar.
struct Draw<'a, F> {
    context: &'a RenderContext<'a>,
    parts: WindowParts<'a>,
    dispatch: &'a Rc<F>,
}

/// Draws `sidebar`; presses call `dispatch` with their intent.
pub(crate) fn draw<S, F>(
    sidebar: &ContextualSidebar,
    context: &RenderContext<'_>,
    parts: WindowParts<'_>,
    dispatch: &Rc<F>,
) -> El
where
    S: 'static,
    F: Fn(&mut S, UiIntent) + 'static,
{
    let draw = Draw { context, parts, dispatch };
    let theme = context.theme;
    let whole = col()
        .key(sidebar.key)
        .role(Role::Group.aria())
        .label(draw.say(&sidebar.title))
        .w_full()
        .h_full()
        .child(draw.head::<S>(sidebar))
        .children(sidebar.search.as_ref().map(|search| draw.search::<S>(search)))
        .children(
            sidebar
                .filter
                .as_ref()
                .map(|filter| row().w_full().px(10.0).pb(8.0).child(render_with(filter, context, parts, dispatch))),
        );
    let list = col().w_full().px(8.0).pb(8.0).directional_focus().children(draw.list::<S>(&sidebar.parts, 8.0));
    let scrolled = col().key(list_key(sidebar.key)).w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default());
    let whole = whole.child(scrolled.child(list));
    if sidebar.foot.is_empty() {
        return whole;
    }
    let line = colours(theme).divider.color();
    let foot = col().w_full().padding(8.0).border_sides([1.0, 0.0, 0.0, 0.0], line);
    whole.child(foot.children(draw.list::<S>(&sidebar.foot, 0.0)))
}

/// The mark of the product (`brand-mark.png` of the released client).
fn brand_mark() -> El {
    static MARK: LazyLock<Arc<[u8]>> = LazyLock::new(|| Arc::from(&include_bytes!("../assets/brand-mark-40.rgba")[..]));
    el().size(20.0, 20.0).a11y_hidden().pixels(&raster_pixels(40, 40, &MARK))
}

/// Key of what scrolls in the sidebar keyed `sidebar`.
pub fn list_key(sidebar: &str) -> String {
    format!("{sidebar}/list")
}

impl<F> Draw<'_, F> {
    fn say(&self, words: &ChoiceLabel) -> String {
        label_text(words, self.context.catalog)
    }

    fn sends<S>(&self, intent: UiIntent) -> impl Fn(&mut S) + use<S, F>
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let dispatch = Rc::clone(self.dispatch);
        move |state| dispatch(state, intent)
    }

    fn head<S>(&self, sidebar: &ContextualSidebar) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let theme = self.context.theme;
        let type_scale = &theme.typography;
        let back = sidebar.back.as_ref().map(|back| self.button::<S>(back, 28.0).ml(-6.0));
        let mark = sidebar.is_branded.then(brand_mark);
        row()
            .w_full()
            .h(48.0)
            .items_center()
            .gap(8.0)
            .pl(16.0)
            .pr(10.0)
            .children(back)
            .children(mark)
            .child(
                text(self.say(&sidebar.title))
                    .role(Role::Heading.aria())
                    .font(type_scale.strong(type_scale.title))
                    .color(theme.palette.text_primary.color())
                    .grow(1.0)
                    .min_w(0.0)
                    .single_line()
                    .truncate(),
            )
            .children(sidebar.buttons.iter().map(|button| self.button::<S>(button, 28.0)))
    }

    fn button<S>(&self, button: &SideButton, size: f32) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let label = self.say(&button.label);
        let (theme, sends) = (self.context.theme, self.sends::<S>(button.press));
        icon_button(&button.key, button.icon, &label, theme, sends).size(size, size)
    }

    // LOOK: the field the search opens is `SearchField`; this is only the look of it.
    fn search<S>(&self, search: &SideSearch) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let theme = self.context.theme;
        let (palette, type_scale) = (&theme.palette, &theme.typography);
        let label = self.say(&search.label);
        let keys = (!search.keys.is_empty()).then(|| KeyHints::new(format!("{}:keys", search.key), &*search.keys));
        let field = row()
            .key(search.key)
            .role(Role::Button.aria())
            .label(label.clone())
            .focusable(true)
            .press_on_return()
            .grow(1.0)
            .h(ROW_HEIGHT)
            .items_center()
            .gap(8.0)
            .pl(10.0)
            .pr(8.0)
            .radius(ROW_RADIUS)
            .fill(palette.muted_background.color())
            .child(icon(IconName::Search.drawing(14.0), 14.0).color(palette.text_muted.color()))
            .child(control_label(&label, type_scale.regular(type_scale.label), palette.text_muted).grow(1.0))
            .children(keys.map(|keys| self.node::<S>(&keys.into()).a11y_hidden()))
            .on_press(self.sends::<S>(search.press));
        row().w_full().px(10.0).pb(8.0).child(field)
    }

    /// `node` as it is drawn on a page.
    fn node<S>(&self, node: &Node) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        render_with(node, self.context, self.parts, self.dispatch)
    }

    /// `parts` one under another; `beside` is the room left and right of one that is a page.
    fn list<S>(&self, parts: &[SidePart], beside: f32) -> Vec<El>
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let draw = |part: &SidePart| match part {
            SidePart::Row(row) => self.row::<S>(row),
            SidePart::Section(section) => self.section::<S>(section),
            SidePart::Page(node) => {
                let place = col().key(format!("{}:place", node.key())).w_full().px(beside);
                place.child(self.node::<S>(node))
            }
        };
        parts.iter().map(draw).collect()
    }

    fn section<S>(&self, section: &SideSection) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let theme = self.context.theme;
        let (palette, type_scale) = (&theme.palette, &theme.typography);
        let title = self.say(&section.title);
        let head = row().w_full().h(TITLE_HEIGHT).items_center().gap(4.0).pr(2.0);
        let head = match section.fold {
            None => {
                let name = control_label(&title, medium(theme, type_scale.caption), palette.text_muted);
                head.pl(8.0).child(name.role(Role::Heading.aria()).grow(1.0).min_w(0.0).truncate())
            }
            Some((is_folded, press)) => {
                let drawing = if is_folded { IconName::Folder } else { IconName::FolderOpen };
                let name = control_label(
                    &title,
                    TextStyle::new(12.5, 600.0).family(theme.typography.sans),
                    palette.text_secondary,
                );
                let fold = row()
                    .key(section.key.clone())
                    .role(Role::Button.aria())
                    .label(title.clone())
                    .help(section.hint.clone().unwrap_or_else(|| title.clone()))
                    .focusable(true)
                    .press_on_return()
                    .expanded(!is_folded)
                    .h(24.0)
                    .min_w(0.0)
                    .max_w_full()
                    .items_center()
                    .gap(6.0)
                    .px(6.0)
                    .radius(6.0)
                    .hover_fill(colours(theme).hover.color())
                    .child(icon(drawing.drawing(14.0), 14.0).color(palette.text_secondary.color()))
                    .child(name.min_w(0.0).truncate().a11y_hidden())
                    .on_press(self.sends::<S>(press));
                head.pl(2.0).child(row().grow(1.0).min_w(0.0).child(fold))
            }
        };
        let count = section.count.as_ref();
        let count = count.map(|count| control_label(count, medium(theme, type_scale.caption), palette.text_muted));
        let head = head
            .children(count)
            .children(section.buttons.iter().map(|button| self.button::<S>(button, 24.0)))
            .children(section.menu.as_ref().map(|menu| self.node::<S>(menu)));
        let list = col().key(format!("{}:section", section.key)).role(Role::Group.aria()).label(title);
        let list = list.w_full().child(head);
        if section.fold.is_some_and(|(is_folded, _)| is_folded) {
            return list;
        }
        list.children(self.list::<S>(&section.parts, 8.0))
    }

    fn row<S>(&self, entry: &SideRow) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let theme = self.context.theme;
        let (colours, palette, type_scale) = (colours(theme), &theme.palette, &theme.typography);
        let label = self.say(&entry.label);
        let (size, ink) = match entry.level {
            SideLevel::Top => (type_scale.label, palette.text_primary),
            SideLevel::Nested if entry.is_selected => (type_scale.label, palette.text_primary),
            SideLevel::Nested => (type_scale.label, palette.text_secondary),
            SideLevel::More => (type_scale.caption, palette.text_muted),
        };
        let is_medium = entry.is_selected && entry.level == SideLevel::Top;
        let style = if is_medium { medium(theme, size) } else { type_scale.regular(size) };
        let name = text(label.clone()).font(style).color(ink.color()).single_line().truncate().a11y_hidden();
        let words = match &entry.detail {
            None => name.grow(1.0).min_w(0.0),
            Some(detail) => {
                let detail = control_label(detail, type_scale.regular(type_scale.caption), palette.text_muted);
                col().grow(1.0).min_w(0.0).child(name.w_full()).child(detail.a11y_hidden())
            }
        };
        let hit = row()
            .key(entry.key.clone())
            .role(Role::Button.aria())
            .label(match &entry.detail {
                Some(detail) => format!("{label} {detail}"),
                None => label,
            })
            .focusable(true)
            .press_on_return()
            .a11y_selected(entry.is_selected)
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .items_center()
            .gap(8.0)
            .radius(ROW_RADIUS)
            .children(entry.lead.as_ref().map(|mark| self.mark::<S>(&entry.key, mark, 16.0)))
            .child(words)
            .on_press(self.sends::<S>(entry.press));
        let end = (!entry.end.is_empty()).then(|| {
            let marks = entry.end.iter().map(|mark| self.mark::<S>(&entry.key, mark, 14.0));
            row().gap(6.0).items_center().children(marks)
        });
        // Under a menu it is not pressed: the menu stands there as soon as the pointer comes.
        let (hit, end) = match (&entry.menu, end) {
            (None, Some(end)) => (hit.child(end), None),
            (Some(_), Some(end)) => (hit, Some(end.group_opacity(1.0, 0.0))),
            (_, None) => (hit, None),
        };
        let height = if entry.detail.is_some() { TALL_ROW_HEIGHT } else { ROW_HEIGHT };
        let from = if entry.level == SideLevel::Top { 8.0 } else { NESTED_FROM };
        let whole = row()
            .key(format!("{}:row", entry.key))
            .w_full()
            .h(height)
            .items_center()
            .gap(8.0)
            .pl(from)
            .pr(8.0)
            .radius(ROW_RADIUS)
            .hover_group();
        let whole = match (entry.is_selected, entry.level) {
            (false, _) => whole.hover_fill(colours.hover.color()),
            (true, SideLevel::Top) => whole.fill(colours.selected.color()),
            (true, _) => whole.fill(colours.active.color()),
        };
        let whole = whole.child(hit).children(end);
        let Some(menu) = &entry.menu else { return whole };
        let top = (height - 24.0) / 2.0;
        let shade = Shadow { x: -4.0, y: 0.0, blur: 6.0, spread: 0.0, color: palette.canvas.color(), inset: false };
        let over =
            row().pin(None, Some(top), Some(4.0), None).radius(6.0).fill(palette.canvas.color()).box_shadow(shade);
        whole.child(over.child(self.node::<S>(menu)).group_opacity(0.0, 1.0))
    }

    /// `mark` of the row keyed `row`.
    fn mark<S>(&self, row: &str, mark: &SideMark, size: f32) -> El
    where
        S: 'static,
        F: Fn(&mut S, UiIntent) + 'static,
    {
        let theme = self.context.theme;
        let (palette, type_scale) = (&theme.palette, &theme.typography);
        let drawn = |name: IconName, size: f32| icon(name.drawing(size), size).color(palette.text_secondary.color());
        match mark {
            SideMark::Icon(name) => drawn(*name, size),
            SideMark::Brand(name) => brand_icon(*name, size, palette.text_primary),
            SideMark::Sign(name, words) => {
                drawn(*name, size).color(palette.text_muted.color()).role(Role::Img.aria()).label(self.say(words))
            }
            SideMark::Dot(status, words) => {
                let dot = StatusMark::new(format!("{row}:status"), status.clone()).label(words.clone()).only();
                self.node::<S>(&dot.into())
            }
            SideMark::Status(status, words) => {
                let mark = StatusMark::new(format!("{row}:status"), status.clone()).label(words.clone());
                self.node::<S>(&mark.into())
            }
            SideMark::Running(words) => {
                self.node::<S>(&Loader::new(format!("{row}:running"), words.clone()).only().into())
            }
            SideMark::Busy(words) => self.node::<S>(&Loader::new(format!("{row}:running"), words.clone()).into()),
            SideMark::Count(count, words) => {
                let badge = Badge::count(format!("{row}:count"), *count).tone(Tone::Warning);
                self.node::<S>(&badge.into()).label(self.say(words))
            }
            SideMark::Words(words) => {
                control_label(&self.say(words), type_scale.regular(type_scale.caption), palette.text_muted)
            }
        }
    }
}

#[cfg(test)]
mod tests;
