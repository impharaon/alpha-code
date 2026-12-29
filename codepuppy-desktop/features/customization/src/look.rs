//! What a window has chosen and typed on the page: the list, what of it is shown, the dialog, and the text of the fields.
//! It is the window's own. Nothing of it is installed, saved or asked for by itself, and an answer that comes later finds
//! here whether what it was for is still there.

use std::collections::BTreeMap;

use codepuppy_contracts::primitives::Redacted;

use crate::{
    BUILTIN_TEXT_KEY, CustomizationChannel, IMPORT_INPUT_KEY, ItemRef, OptionKind, OptionRow, OptionValue,
    OwnConnectorField, PageDialog, PageTab, SOURCE_ADDRESS_KEY, Shown, Written, option_field,
};

/// What a window looks for among the tools of the package it shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolsLook {
    /// The user turned to them or to the calls of them, which are told by the same names.
    is_open: bool,
    pub query: String,
    /// The id of the connector whose tools are shown alone.
    pub only: Option<String>,
}

/// A dialog that was opened. An answer is for the one its press was made in, and not for one that was opened since.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opened(Option<u64>);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageLook {
    channel: CustomizationChannel,
    shown: Shown,
    /// The tab of the page that is shown.
    tab: PageTab,
    pub tools: ToolsLook,
    /// What the window searches for.
    search: String,
    dialog: Option<PageDialog>,
    /// How many dialogs were opened so far.
    opened: u64,
    /// What was typed for the options of the package that is shown and is not saved, by option.
    option_drafts: BTreeMap<String, Redacted<String>>,
    /// The path of a file to import.
    import_input: String,
    /// What is in the field for the words of an ability of the engine.
    builtin_text: String,
}

impl PageDialog {
    /// Whether the field keyed `key` is in it.
    pub fn has(self, key: &str) -> bool {
        match self {
            Self::Options => option_field(key).is_some(),
            Self::Import => key == IMPORT_INPUT_KEY,
            Self::OwnConnector => OwnConnectorField::from_key(key).is_some(),
            Self::Rewrite(_) => key == BUILTIN_TEXT_KEY,
            Self::Source => key == SOURCE_ADDRESS_KEY,
            Self::DisableDefault | Self::Defaults => false,
        }
    }
}

impl PageLook {
    pub const fn channel(&self) -> CustomizationChannel {
        self.channel
    }

    pub const fn shown(&self) -> &Shown {
        &self.shown
    }

    /// The installed package that is shown, or a part of it.
    pub const fn selected(&self) -> Option<&ItemRef> {
        match &self.shown {
            Shown::Package(item) | Shown::Part { item, .. } => Some(item),
            Shown::List | Shown::Offer { .. } | Shown::Written(_) => None,
        }
    }

    pub const fn tab(&self) -> PageTab {
        self.tab
    }

    pub fn search(&self) -> &str {
        &self.search
    }

    pub fn import_input(&self) -> &str {
        &self.import_input
    }

    pub fn builtin_text(&self) -> &str {
        &self.builtin_text
    }

    pub const fn dialog(&self) -> Option<PageDialog> {
        self.dialog
    }

    // ── where the user goes ──────────────────────────────────────────────────────────────────

    /// Shows `shown`, as if nobody had been there. What was typed for the options of another package is gone.
    pub fn show(&mut self, shown: Shown) {
        let before = self.selected().cloned();
        (self.shown, self.tab, self.dialog) = (shown, PageTab::default(), None);
        self.tools = ToolsLook::default();
        if self.selected() != before.as_ref() {
            self.option_drafts.clear();
        }
    }

    /// Shows `shown` from outside the list the user was in, on `channel` where one is named: what was searched for there
    /// is not searched for any more.
    pub fn go_to(&mut self, channel: Option<CustomizationChannel>, shown: Shown) {
        self.channel = channel.unwrap_or(self.channel);
        self.search.clear();
        self.show(shown);
    }

    /// Turns the page that is shown to `tab`.
    pub fn turn_to(&mut self, tab: PageTab) {
        self.tab = tab;
        self.tools.is_open |= matches!(tab, PageTab::Tools | PageTab::Calls);
    }

    /// The user typed `text` into the search. What it finds is in the list.
    pub fn type_search(&mut self, text: String) {
        self.search = text;
        self.show(Shown::List);
    }

    pub fn clear_search(&mut self) {
        self.search.clear();
    }

    /// Where the page goes now that the package `item` is installed: from what the catalog has of it to what is
    /// installed. `None` where it stays.
    pub fn once_installed(&self, item: &ItemRef) -> Option<Shown> {
        let is_offered = matches!(&self.shown, Shown::Offer { package, .. } if *package == item.id);
        is_offered.then(|| Shown::Package(item.clone()))
    }

    /// Where the page goes now that the package `item` is gone.
    pub fn once_removed(&self, item: &ItemRef) -> Option<Shown> {
        (self.selected() == Some(item)).then_some(Shown::List)
    }

    /// Where it goes now that `entry` is gone from the user's own configuration. A connector there has no page.
    pub fn once_unwritten(&self, entry: &Written) -> Option<Shown> {
        let is_shown = matches!((&self.shown, entry), (Shown::Written(shown), Written::Agent(gone)) if shown == gone);
        is_shown.then_some(Shown::List)
    }

    /// The package that is shown, where the tools of its connectors are to be known: once the user turned to them, and at
    /// once while somebody `is_there` to tell them.
    pub fn wants_tools(&self, is_there: bool) -> Option<&ItemRef> {
        let Shown::Package(item) = &self.shown else { return None };
        (self.tools.is_open || is_there).then_some(item)
    }

    // ── the dialogs ──────────────────────────────────────────────────────────────────────────

    /// The user opens `dialog`. That for a source stands with what is added there.
    pub fn open(&mut self, dialog: PageDialog) {
        if dialog != PageDialog::Source {
            self.dialog = Some(dialog);
        }
        self.opened += 1;
    }

    /// The dialog that is open, for [`Self::close`].
    pub fn opened(&self) -> Opened {
        Opened(self.dialog.map(|_| self.opened))
    }

    /// Closes the dialog `one`, unless another one is open by now.
    pub fn close(&mut self, one: Opened) {
        if one == self.opened() {
            self.dialog = None;
        }
    }

    /// The user is done with the dialog, whichever is open. What was typed there for options is not saved any more.
    pub fn close_dialog(&mut self) {
        self.dialog = None;
        self.option_drafts.clear();
    }

    // ── what is typed ────────────────────────────────────────────────────────────────────────

    pub fn type_import(&mut self, text: String) {
        self.import_input = text;
    }

    /// The file at `typed` was read, which the user asked for in the dialog `one`.
    pub fn imported(&mut self, typed: &str, one: Opened) {
        if self.import_input == typed {
            self.import_input.clear();
            self.close(one);
        }
    }

    pub fn type_builtin(&mut self, text: String) {
        self.builtin_text = text;
    }

    /// The words `typed` are the ability's now, which the user asked for in the dialog `one`.
    pub fn saved_builtin(&mut self, typed: &str, one: Opened) {
        if self.builtin_text == typed {
            self.close(one);
        }
    }

    /// What was typed for `option` and is not saved.
    pub fn option_draft(&self, option: &str) -> Option<&Redacted<String>> {
        self.option_drafts.get(option)
    }

    /// All that was typed for the options of the package that is shown and is not saved.
    pub const fn option_drafts(&self) -> &BTreeMap<String, Redacted<String>> {
        &self.option_drafts
    }

    /// The option of `rows` whose field is keyed `key`, with its place and the text typing goes on from: what is not
    /// shown is typed anew. A switch is not typed.
    pub fn option_text<'a>(&self, rows: &'a [OptionRow], key: &str) -> Option<(usize, &'a OptionRow, String)> {
        let field = option_field(key)?;
        let row = rows.get(field).filter(|row| row.kind != OptionKind::Switch)?;
        let text = match (self.option_drafts.get(&row.key), &row.value) {
            (Some(draft), _) => draft.expose_secret().clone(),
            (None, OptionValue::Shown(value)) => value.clone(),
            (None, OptionValue::Hidden | OptionValue::Unset) => String::new(),
        };
        Some((field, row, text))
    }

    /// The user set `option` to `text`, which counts once it is saved.
    pub fn type_option(&mut self, option: String, text: String) {
        self.option_drafts.insert(option, Redacted::new(text));
    }

    /// What was typed for `item` is `saved`, which the user asked for in the dialog `one`. What they typed since is not,
    /// and the dialog stays for it.
    pub fn saved_options(&mut self, item: &ItemRef, saved: &BTreeMap<String, Redacted<String>>, one: Opened) {
        if self.selected() != Some(item) {
            return;
        }
        self.option_drafts.retain(|option, typed| saved.get(option) != Some(typed));
        if self.option_drafts.is_empty() {
            self.close(one);
        }
    }

    // ── a clear that did not happen ──────────────────────────────────────────────────────────

    /// The page is as it was `left` before, unless the user went somewhere since: what was typed is of what was shown.
    /// Returns whether it is.
    pub fn take_back(&mut self, left: Self) -> bool {
        let put_back = |now: &mut String, left| {
            if now.is_empty() {
                *now = left;
            }
        };
        put_back(&mut self.import_input, left.import_input);
        let is_untouched = self.shown == Shown::List && self.channel == CustomizationChannel::default();
        if is_untouched {
            put_back(&mut self.search, left.search);
            (self.channel, self.shown, self.tab, self.tools) = (left.channel, left.shown, left.tab, left.tools);
            (self.dialog, self.opened, self.option_drafts) = (left.dialog, left.opened, left.option_drafts);
            self.builtin_text = left.builtin_text;
        }
        is_untouched
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{InstallScope, PackageId};

    use super::*;

    fn item(id: &str) -> ItemRef {
        ItemRef { id: PackageId::new(id).unwrap(), scope: InstallScope::Global }
    }

    fn part(item: &ItemRef) -> Shown {
        Shown::Part { item: item.clone(), part: String::from("mcp:notes"), from_package: true }
    }

    fn row(key: &str, kind: OptionKind, value: OptionValue) -> OptionRow {
        OptionRow {
            key: key.to_owned(),
            title: key.to_owned(),
            help: String::new(),
            kind,
            value,
            draft: None,
            sensitive: false,
            required: false,
        }
    }

    /// The page of `item` with something chosen and typed everywhere.
    fn at(item: &ItemRef) -> PageLook {
        let mut look = PageLook::default();
        look.go_to(Some(CustomizationChannel::Packages), Shown::Package(item.clone()));
        look.search = String::from("no");
        look.turn_to(PageTab::Tools);
        look.tools.query = String::from("find");
        look.open(PageDialog::Options);
        look.type_option(String::from("region"), String::from("cn"));
        look.type_import(String::from("a.md"));
        look.type_builtin(String::from("be kind"));
        look
    }

    #[test]
    fn a_page_is_shown_as_if_nobody_had_been_there_with_what_was_typed_for_the_same_package() {
        let notes = item("package:notes");
        let mut look = at(&notes);
        look.show(part(&notes));
        assert_eq!((look.tab(), look.dialog(), &look.tools), (PageTab::default(), None, &ToolsLook::default()));
        assert!(look.option_draft("region").is_some(), "it is a part of the same package");
        assert_eq!((look.channel(), look.search()), (CustomizationChannel::Packages, "no"));
        look.show(Shown::Package(item("package:other")));
        assert!(look.option_draft("region").is_none());
        let mut look = at(&notes);
        look.go_to(None, Shown::List);
        assert_eq!((look.channel(), look.search()), (CustomizationChannel::Packages, ""));
        look.go_to(Some(CustomizationChannel::Skills), Shown::List);
        assert_eq!(look.channel(), CustomizationChannel::Skills);
        let mut look = at(&notes);
        look.type_search(String::from("mail"));
        assert_eq!((look.shown(), look.search()), (&Shown::List, "mail"), "what it finds is in the list");
        look.clear_search();
        assert_eq!(look.search(), "");
    }

    #[test]
    fn the_page_goes_with_what_it_shows() {
        let (notes, other) = (item("package:notes"), item("package:other"));
        let of = |shown: Shown| PageLook { shown, ..PageLook::default() };
        let offer = of(Shown::Offer { package: notes.id.clone(), part: None });
        assert_eq!(offer.once_installed(&notes), Some(Shown::Package(notes.clone())));
        assert_eq!((offer.once_installed(&other), offer.once_removed(&notes)), (None, None));
        for shown in [Shown::Package(notes.clone()), part(&notes)] {
            let page = of(shown);
            assert_eq!(page.once_removed(&notes), Some(Shown::List));
            assert_eq!((page.once_removed(&other), page.once_installed(&notes)), (None, None));
        }
        let agent = |name: &str| Written::Agent(name.to_owned());
        let written = of(Shown::Written(String::from("mine")));
        assert_eq!(written.once_unwritten(&agent("mine")), Some(Shown::List));
        assert_eq!(written.once_unwritten(&agent("other")), None);
        assert_eq!(written.once_unwritten(&Written::Connector(String::from("mine"))), None, "that has no page");
    }

    #[test]
    fn the_tools_are_wanted_once_somebody_turned_to_them_or_can_tell_them() {
        let notes = item("package:notes");
        let mut look = PageLook { shown: Shown::Package(notes.clone()), ..PageLook::default() };
        assert_eq!((look.wants_tools(false), look.wants_tools(true)), (None, Some(&notes)));
        look.turn_to(PageTab::At(1));
        assert_eq!(look.wants_tools(false), None);
        for tab in [PageTab::Tools, PageTab::Calls] {
            let mut look = look.clone();
            look.turn_to(tab);
            look.turn_to(PageTab::At(0));
            assert_eq!(look.wants_tools(false), Some(&notes), "they stay known");
        }
        look.show(part(&notes));
        look.turn_to(PageTab::Tools);
        assert_eq!(look.wants_tools(true), None, "the page of a part has none");
    }

    #[test]
    fn an_answer_closes_only_the_dialog_it_was_asked_in() {
        let mut look = PageLook::default();
        look.open(PageDialog::Import);
        let first = look.opened();
        look.close(first);
        assert_eq!(look.dialog(), None);
        look.open(PageDialog::Import);
        look.close(first);
        assert_eq!(look.dialog(), Some(PageDialog::Import), "it was opened again");
        // One for a source is not among them, and one that was open before is not it any more.
        let second = look.opened();
        look.open(PageDialog::Source);
        assert_eq!(look.dialog(), Some(PageDialog::Import));
        look.close(second);
        assert_eq!(look.dialog(), Some(PageDialog::Import));
        look.type_option(String::from("region"), String::from("cn"));
        look.close_dialog();
        assert_eq!((look.dialog(), look.option_drafts().len()), (None, 0));
    }

    #[test]
    fn a_field_is_found_in_its_dialog_alone() {
        let fields = [
            (PageDialog::Options, crate::option_input(0)),
            (PageDialog::Import, IMPORT_INPUT_KEY),
            (PageDialog::OwnConnector, OwnConnectorField::ALL[0].key()),
            (PageDialog::Rewrite(3), BUILTIN_TEXT_KEY),
            (PageDialog::Source, SOURCE_ADDRESS_KEY),
        ];
        let others = [PageDialog::DisableDefault, PageDialog::Defaults].into_iter();
        for dialog in fields.map(|(dialog, _)| dialog).into_iter().chain(others) {
            for (own, key) in fields {
                assert_eq!(dialog.has(key), dialog == own, "{key} in {dialog:?}");
            }
        }
    }

    #[test]
    fn typing_goes_on_from_what_an_option_shows() {
        let mut look = PageLook::default();
        let rows = [
            row("region", OptionKind::Text, OptionValue::Shown(String::from("eu"))),
            row("key", OptionKind::Text, OptionValue::Hidden),
            row("is-on", OptionKind::Switch, OptionValue::Shown(String::from("true"))),
        ];
        let text = |look: &PageLook, at: usize| {
            let found = look.option_text(&rows, crate::option_input(at));
            found.map(|(field, row, text)| (field, row.key.clone(), text))
        };
        assert_eq!(text(&look, 0), Some((0, String::from("region"), String::from("eu"))));
        assert_eq!(text(&look, 1), Some((1, String::from("key"), String::new())), "it is typed anew");
        assert_eq!((text(&look, 2), text(&look, 3)), (None, None));
        look.type_option(String::from("region"), String::from("cn"));
        assert_eq!(text(&look, 0).unwrap().2, "cn");
        assert_eq!(look.option_text(&rows, "customization/search"), None);
    }

    #[test]
    fn what_was_typed_since_it_was_saved_stays_and_the_dialog_with_it() {
        let notes = item("package:notes");
        let mut look = at(&notes);
        let (saved, one) = (look.option_drafts().clone(), look.opened());
        look.saved_options(&item("package:other"), &saved, one);
        assert!(look.option_draft("region").is_some(), "another package was saved");
        look.type_option(String::from("region"), String::from("us"));
        look.saved_options(&notes, &saved, one);
        assert_eq!((look.option_drafts().len(), look.dialog()), (1, Some(PageDialog::Options)));
        let saved = look.option_drafts().clone();
        look.saved_options(&notes, &saved, one);
        assert_eq!((look.option_drafts().len(), look.dialog()), (0, None));
    }

    #[test]
    fn a_file_and_words_that_were_taken_leave_what_was_typed_since() {
        let mut look = PageLook::default();
        look.open(PageDialog::Import);
        look.type_import(String::from("b.md"));
        look.imported("a.md", look.opened());
        assert_eq!((look.import_input(), look.dialog()), ("b.md", Some(PageDialog::Import)));
        look.imported("b.md", look.opened());
        assert_eq!((look.import_input(), look.dialog()), ("", None));
        look.open(PageDialog::Rewrite(0));
        look.type_builtin(String::from("be kind"));
        look.saved_builtin("be", look.opened());
        assert_eq!(look.dialog(), Some(PageDialog::Rewrite(0)));
        look.saved_builtin("be kind", look.opened());
        assert_eq!((look.builtin_text(), look.dialog()), ("be kind", None));
    }

    #[test]
    fn a_window_that_went_nowhere_since_is_as_it_was_and_another_keeps_what_it_has() {
        let left = at(&item("package:notes"));
        let mut look = PageLook::default();
        assert!(look.take_back(left.clone()));
        assert_eq!(look, left);
        let mut look = PageLook::default();
        look.type_search(String::from("mail"));
        look.type_import(String::from("b.md"));
        assert!(look.take_back(left.clone()));
        assert_eq!((look.search(), look.import_input(), look.shown()), ("mail", "b.md", left.shown()));
        let mut look = PageLook::default();
        look.go_to(Some(CustomizationChannel::Skills), Shown::List);
        assert!(!look.take_back(left));
        assert_eq!((look.shown(), look.dialog(), look.option_drafts().len()), (&Shown::List, None, 0));
        assert_eq!(look.import_input(), "a.md", "the path of a file is of no package");
    }
}
