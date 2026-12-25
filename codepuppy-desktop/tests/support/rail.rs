//! The rail beside the chat as its user has it: its tabs, the files of the folder it is in, and its menus.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use codepuppy_desktop::WindowShell;
use codepuppy_preview::{PreviewBody, PreviewStatus};
use codepuppy_ui::components::{CodeView, Tree, menu_item_key, popup_key, tree_row_key};
use codepuppy_ui::host::{Key, Mods, Runtime};
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Locale, Message};
use feature_workspace::{FILE_MENU_KEY, FILES_KEY, FOLDER_MENU_KEY, MARKDOWN_KEY, WAY_KEY, WorkspaceTab};

use crate::entrypoints::{drawn, id_of, node, until};
use crate::support::{a11y_node, element, host_of, key, label_of, press, refresh};

/// Shows the page under `tab`.
pub fn turn_to(rt: &mut Runtime<WindowShell>, tab: WorkspaceTab) {
    press(rt, tab.key());
    let is_there = a11y_node(rt, tab.key()).and_then(|node| node.is_selected());
    assert_eq!(is_there, Some(true), "{tab:?}: {:?}", drawn(rt));
}

/// Whether the folder the window is in lists `name`.
pub fn lists(rt: &Runtime<WindowShell>, name: &str) -> bool {
    let page = node(rt, FILES_KEY);
    let list = page.as_ref().and_then(|node| <&Tree>::try_from(node).ok());
    let is_it = |label: &ChoiceLabel| matches!(label, ChoiceLabel::Text(label) if label == name);
    list.is_some_and(|list| list.rows.iter().any(|row| is_it(&row.label)))
}

/// Goes to the files and waits until `name` is among them.
pub fn finds(rt: &mut Runtime<WindowShell>, name: &str) {
    turn_to(rt, WorkspaceTab::Files);
    until(rt, name, |rt| lists(rt, name));
}

/// Opens the file or folder `name` of the folder the window is in.
pub fn enter(rt: &mut Runtime<WindowShell>, name: &str) {
    finds(rt, name);
    press(rt, &file(name));
}

/// The key of `name` in the list of the folder the window is in.
pub fn file(name: &str) -> String {
    tree_row_key(FILES_KEY, name)
}

/// What the text says that is open: as it is written, or one in Markdown as it reads.
pub fn reads(rt: &Runtime<WindowShell>) -> Option<String> {
    if let Some(page) = node(rt, "workspace/preview-text") {
        return Some(<&CodeView>::try_from(&page).unwrap().code.to_string());
    }
    node(rt, MARKDOWN_KEY)?;
    let PreviewStatus::Ready(shown) = host_of(rt).preview_pane(id_of(rt))?.status else { return None };
    if let PreviewBody::Text { text, .. } = shown.body { Some(text.to_string()) } else { None }
}

/// Goes back to the folder that is open.
pub fn back_to_the_first(rt: &mut Runtime<WindowShell>) {
    turn_to(rt, WorkspaceTab::Files);
    press(rt, &codepuppy_ui::list_item_key(WAY_KEY, 0));
}

/// The entries of the menu keyed `menu`, which this opens: the words and the key of each that can be pressed.
fn entries(rt: &mut Runtime<WindowShell>, menu: &str) -> Vec<(String, String)> {
    // What the last wait saw may not be on the window yet, and a press is about what was drawn.
    refresh(rt);
    if menu == FOLDER_MENU_KEY {
        if element(rt, menu).is_none() {
            turn_to(rt, WorkspaceTab::Files);
        }
        let (x, y) = rt.find(menu).unwrap_or_else(|| panic!("{menu} not drawn: {:?}", drawn(rt)));
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        rt.frame(1.0 / 60.0);
        rt.settle_all();
        rt.frame(0.0);
    } else {
        press(rt, menu);
    }
    assert!(
        element(rt, &popup_key(menu)).is_some() || element(rt, &menu_item_key(menu, 0)).is_some(),
        "{menu}: {:?}",
        drawn(rt)
    );
    let keys = (0..20).map(|index| menu_item_key(menu, index));
    let keys = keys.filter(|key| element(rt, key).is_some_and(|entry| !entry.disabled));
    // A line between two groups has no words.
    keys.filter_map(|key| Some((label_of(rt, &key)?, key))).collect()
}

fn says(words: Message) -> [&'static str; 2] {
    [Locale::ZhCn, Locale::EnUs].map(|locale| I18nCatalog::new(locale).text(words))
}

/// Presses `words` in the menu keyed `menu`.
pub fn press_in(rt: &mut Runtime<WindowShell>, menu: &str, words: Message) {
    let entries = entries(rt, menu);
    let entry = entries.iter().find(|(label, _)| says(words).contains(&label.as_str()));
    press(rt, &entry.unwrap_or_else(|| panic!("{menu} has no {words:?}: {entries:?}")).1);
}

/// Presses `words` in the menu of the file that is open.
pub fn of_file(rt: &mut Runtime<WindowShell>, words: Message) {
    press_in(rt, FILE_MENU_KEY, words);
}

/// Presses `words` in the menu of the folder that is open.
pub fn of_folder(rt: &mut Runtime<WindowShell>, words: Message) {
    press_in(rt, FOLDER_MENU_KEY, words);
}

/// Whether the menu keyed `menu` can be asked for `words` now. It is closed again.
pub fn offers_in(rt: &mut Runtime<WindowShell>, menu: &str, words: Message) -> bool {
    let is_there = entries(rt, menu).iter().any(|(label, _)| says(words).contains(&label.as_str()));
    key(rt, Key::Escape, Mods::NONE);
    is_there
}
