//! Which columns a window shows beside its page, and how wide they are: the rules of the released client.
//!
//! The page of the chat mode keeps [`PAGE_MIN_WIDTH`]. A column that does not fit beside it folds for as
//! long as the window is too narrow and comes back once there is room, whatever the user opened or closed
//! stays as it was. What the user opens by hand opens, and the other column gives way.

/// The narrow bar with the modes, at the left edge of the window.
pub const MODE_BAR_WIDTH: f32 = 48.0;
/// The least width of the sidebar, and what it has until the user drags it.
pub const SIDEBAR_MIN_WIDTH: f32 = 200.0;
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 248.0;
/// The least width of the right rail, and what it has until the user drags it.
pub const RAIL_MIN_WIDTH: f32 = 320.0;
pub const RAIL_DEFAULT_WIDTH: f32 = 400.0;
/// The least width of the page between them.
pub const PAGE_MIN_WIDTH: f32 = 480.0;

/// A column beside the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Column {
    /// Left of the page: where the mode leads.
    Sidebar,
    /// Right of the chat: files, changes, terminal and preview.
    Rail,
}

/// The columns of one window. The rail stands beside the chat alone, so only the chat mode folds a column;
/// `in_chat` says whether the window is in it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Columns {
    /// The width of the window; `None` before its first frame.
    window: Option<f32>,
    sidebar_width: f32,
    rail_width: f32,
    /// What the user chose.
    is_sidebar_closed: bool,
    is_rail_open: bool,
    /// What the window has no room for now.
    is_sidebar_folded: bool,
    is_rail_folded: bool,
}

impl Default for Columns {
    fn default() -> Columns {
        Columns {
            window: None,
            sidebar_width: SIDEBAR_DEFAULT_WIDTH,
            rail_width: RAIL_DEFAULT_WIDTH,
            is_sidebar_closed: false,
            is_rail_open: false,
            is_sidebar_folded: false,
            is_rail_folded: false,
        }
    }
}

impl Columns {
    /// Whether `column` is shown.
    pub const fn shows(&self, column: Column, in_chat: bool) -> bool {
        match column {
            Column::Sidebar => !self.is_sidebar_closed && !(in_chat && self.is_sidebar_folded),
            Column::Rail => in_chat && self.is_rail_open && !self.is_rail_folded,
        }
    }

    /// Whether the user opened the rail, whatever page the window is on.
    pub const fn has_rail(&self) -> bool {
        self.is_rail_open && !self.is_rail_folded
    }

    /// The width `column` has while it is shown.
    pub fn width(&self, column: Column, in_chat: bool) -> f32 {
        let wanted = match column {
            Column::Sidebar => self.sidebar_width,
            Column::Rail => self.rail_width,
        };
        wanted.min(self.most(column, in_chat))
    }

    /// The most the window has room for as the width of `column`.
    pub fn most(&self, column: Column, in_chat: bool) -> f32 {
        let (least, beside) = match column {
            Column::Sidebar => (SIDEBAR_MIN_WIDTH, 0.0),
            Column::Rail if self.shows(Column::Sidebar, in_chat) => (RAIL_MIN_WIDTH, self.sidebar_in(self.room())),
            Column::Rail => (RAIL_MIN_WIDTH, 0.0),
        };
        (self.room() - MODE_BAR_WIDTH - beside - PAGE_MIN_WIDTH).max(least)
    }

    /// Opens or closes `column` by hand. The other one gives way while both do not fit, and comes back once
    /// there is room for it.
    pub fn show(&mut self, column: Column, shown: bool, in_chat: bool) {
        let window = self.room();
        match column {
            Column::Sidebar => {
                self.is_sidebar_folded = false;
                self.is_sidebar_closed = !shown;
                if !in_chat {
                    return;
                }
                if shown && self.has_rail() && !self.rail_fits(true, window) {
                    self.is_rail_folded = true;
                }
                if !shown && self.is_rail_folded && self.rail_fits(false, window) {
                    self.is_rail_folded = false;
                }
            }
            Column::Rail => {
                self.is_rail_folded = false;
                self.is_rail_open = shown;
                if shown && self.shows(Column::Sidebar, true) && !self.rail_fits(true, window) {
                    self.is_sidebar_folded = true;
                }
                if !shown && Self::sidebar_fits(window) {
                    self.is_sidebar_folded = false;
                }
            }
        }
    }

    /// The sidebar is as the user left it the last time: closed or not, and `width` wide if they sized it.
    pub fn arrange_sidebar(&mut self, is_closed: bool, width: Option<f32>) {
        self.is_sidebar_closed = is_closed;
        self.sidebar_width = width.unwrap_or(SIDEBAR_DEFAULT_WIDTH).max(SIDEBAR_MIN_WIDTH);
    }

    /// The user drags `column` to `width`, and gets as much of it as the window has room for. A window made
    /// narrower later shows it narrower and does not change that. Whether the user has it another way now.
    pub fn resize(&mut self, column: Column, width: f32) -> bool {
        // The rail stands beside the chat alone, and what the sidebar can have is the same everywhere.
        let width = width.round().min(self.most(column, true));
        if width == self.width(column, true) {
            // It is that wide, or would be wider than a window this narrow shows.
            return false;
        }
        match column {
            Column::Sidebar => self.sidebar_width = width.max(SIDEBAR_MIN_WIDTH),
            Column::Rail => self.rail_width = width.max(RAIL_MIN_WIDTH),
        }
        true
    }

    /// The window is `width` wide now. A column folds when its room is just gone: one the user opened in a
    /// window that was too narrow already stays until the window gets narrower still.
    pub fn fit(&mut self, width: f32) {
        let before = self.window.replace(width);
        if before == Some(width) {
            return;
        }
        if before.is_none() && self.is_rail_open {
            // It was opened before there was a window to say what it leaves room for.
            return self.show(Column::Rail, true, true);
        }
        let had_room = |fits: &dyn Fn(f32) -> bool| before.is_none_or(fits);
        let mut sidebar = self.shows(Column::Sidebar, true);
        let mut rail = self.has_rail();
        if rail && !self.rail_fits(sidebar, width) && had_room(&|window| self.rail_fits(sidebar, window)) {
            rail = false;
            self.is_rail_folded = true;
        }
        if sidebar && !Self::sidebar_fits(width) && had_room(&Self::sidebar_fits) {
            sidebar = false;
            self.is_sidebar_folded = true;
        }
        if self.is_sidebar_folded
            && !self.is_sidebar_closed
            && Self::sidebar_fits(width)
            && (!rail || self.rail_fits(true, width))
        {
            sidebar = true;
            self.is_sidebar_folded = false;
        }
        if self.is_rail_folded && self.is_rail_open && self.rail_fits(sidebar, width) {
            self.is_rail_folded = false;
        }
    }

    /// The width of the window; before its first frame everything fits.
    fn room(&self) -> f32 {
        self.window.unwrap_or(f32::INFINITY)
    }

    fn sidebar_in(&self, window: f32) -> f32 {
        self.sidebar_width.min((window - MODE_BAR_WIDTH - PAGE_MIN_WIDTH).max(SIDEBAR_MIN_WIDTH))
    }

    fn sidebar_fits(window: f32) -> bool {
        window - MODE_BAR_WIDTH - PAGE_MIN_WIDTH >= SIDEBAR_MIN_WIDTH
    }

    fn rail_fits(&self, beside_sidebar: bool, window: f32) -> bool {
        let sidebar = if beside_sidebar { self.sidebar_in(window) } else { 0.0 };
        window - MODE_BAR_WIDTH - sidebar - PAGE_MIN_WIDTH >= RAIL_MIN_WIDTH
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wide enough for both columns at their first widths: 48 + 248 + 480 + 320.
    const BOTH: f32 = 1096.0;
    /// Wide enough for the sidebar alone at its least width: 48 + 200 + 480.
    const ONE: f32 = 728.0;

    fn columns(window: f32) -> Columns {
        let mut columns = Columns::default();
        columns.fit(window);
        columns
    }

    /// The sidebar and the rail, in the chat mode.
    fn shown(columns: &Columns) -> (bool, bool) {
        (columns.shows(Column::Sidebar, true), columns.shows(Column::Rail, true))
    }

    #[test]
    fn a_window_starts_with_the_sidebar_and_without_the_rail() {
        assert_eq!(shown(&columns(1280.0)), (true, false));
        assert_eq!(shown(&Columns::default()), (true, false), "before the first frame too");
        assert_eq!(columns(1280.0).width(Column::Sidebar, true), SIDEBAR_DEFAULT_WIDTH);
    }

    #[test]
    fn the_rail_opened_by_hand_folds_a_sidebar_there_is_no_room_for_and_closing_it_brings_that_back() {
        let mut narrow = columns(BOTH - 1.0);
        narrow.show(Column::Rail, true, true);
        assert_eq!(shown(&narrow), (false, true));
        assert!(narrow.shows(Column::Sidebar, false), "the other modes are used by their sidebar");
        narrow.show(Column::Rail, false, true);
        assert_eq!(shown(&narrow), (true, false));

        let mut wide = columns(BOTH);
        wide.show(Column::Rail, true, true);
        assert_eq!(shown(&wide), (true, true));
        assert_eq!(wide.width(Column::Rail, true), RAIL_MIN_WIDTH, "the page keeps its least width");
    }

    #[test]
    fn the_sidebar_opened_by_hand_folds_the_rail_and_closing_it_brings_that_back() {
        let mut narrow = columns(BOTH - 1.0);
        narrow.show(Column::Rail, true, true);
        narrow.show(Column::Sidebar, true, true);
        assert_eq!(shown(&narrow), (true, false));
        narrow.show(Column::Sidebar, false, true);
        assert_eq!(shown(&narrow), (false, true));
    }

    #[test]
    fn a_rail_asked_for_before_the_first_frame_is_there_in_a_narrow_window_as_well() {
        let mut opened = Columns::default();
        opened.show(Column::Rail, true, true);
        opened.fit(BOTH - 1.0);
        assert_eq!(shown(&opened), (false, true));
    }

    #[test]
    fn a_window_made_narrower_folds_the_rail_first_and_gives_both_back() {
        let mut window = columns(1280.0);
        window.show(Column::Rail, true, true);
        window.fit(BOTH - 1.0);
        assert_eq!(shown(&window), (true, false));
        window.fit(ONE - 1.0);
        assert_eq!(shown(&window), (false, false));
        window.fit(ONE);
        assert_eq!(shown(&window), (true, false));
        window.fit(1280.0);
        assert_eq!(shown(&window), (true, true));
    }

    #[test]
    fn what_the_user_opened_without_room_stays_until_the_window_crosses_the_line_again() {
        let mut window = columns(ONE - 20.0);
        assert_eq!(shown(&window), (false, false));
        window.show(Column::Sidebar, true, true);
        window.fit(ONE - 40.0);
        assert_eq!(shown(&window), (true, false));
        window.fit(ONE);
        window.fit(ONE - 1.0);
        assert_eq!(shown(&window), (false, false));
    }

    #[test]
    fn a_sidebar_the_user_closed_stays_closed_however_wide_the_window_gets() {
        let mut window = columns(ONE - 1.0);
        window.show(Column::Sidebar, false, true);
        window.fit(1600.0);
        assert_eq!(shown(&window), (false, false));
        assert!(!window.shows(Column::Sidebar, false));
    }

    #[test]
    fn a_dragged_width_is_kept_and_a_narrow_window_only_shows_less_of_it() {
        let mut window = columns(1600.0);
        window.resize(Column::Sidebar, 500.4);
        window.resize(Column::Rail, 10.0);
        assert_eq!(window.width(Column::Sidebar, true), 500.0);
        assert_eq!(window.width(Column::Rail, true), RAIL_MIN_WIDTH);
        window.fit(900.0);
        assert_eq!(window.width(Column::Sidebar, true), 372.0);
        window.resize(Column::Sidebar, 380.0);
        window.fit(1600.0);
        assert_eq!(window.width(Column::Sidebar, true), 500.0, "it was at its most, which is no new width");

        let mut next = columns(900.0);
        next.arrange_sidebar(false, Some(500.0));
        assert_eq!(next.width(Column::Sidebar, true), 372.0);
        next.fit(1600.0);
        assert_eq!(next.width(Column::Sidebar, true), 500.0, "as the user left it the last time");
    }

    #[test]
    fn a_column_is_dragged_no_wider_than_there_is_room_for() {
        let mut window = columns(850.0);
        window.resize(Column::Sidebar, 450.0);
        assert_eq!((window.width(Column::Sidebar, true), window.most(Column::Sidebar, true)), (322.0, 322.0));
        window.fit(1280.0);
        assert_eq!(window.width(Column::Sidebar, true), 322.0, "no more was kept out of sight");

        window.show(Column::Rail, true, true);
        window.resize(Column::Rail, 900.0);
        window.fit(1600.0);
        assert_eq!(window.width(Column::Rail, true), 430.0, "1280 without the modes, the sidebar and the page");
    }
}
