# The desktop application

A window is one frame with named places. The shell draws the frame and whatever stands in its places; a page hangs itself
in and needs no change of the shell. The look and the measures are those of the released client
(`packages/ui-mac/src/renderer/design-system/spatial/app-shell.tsx`).

| Place (`Place::…`) | Where it is | What stands there |
| --- | --- | --- |
| `Page` | the middle | the page of the window (`Surface`): chat, extensions, automations, and the pages of the settings |
| `Sidebar` | left of the page | where the mode leads: chats, the parts of the center with its packages, automations, or the sections of the settings (`bindings/sidebar.rs` and its folder) |
| `Account` | foot of the narrow bar | the picture of the account with its menu |
| `Rail` | right of the chat | files, changes, terminal and preview: the page `Surface::Workspace` |
| `Tools` | right end of the title bar | what needs a look or offers an action: an update, open problems |
| `Notices` | lower right corner | why a press, or the work it started, failed |
| `Approval` | bottom centre, over every page but the chat, which has it above its composer | the one request the project of the window waits for the user for (`ApprovalsView::shown_in`) |
| `Dialog` | above everything | one question that has to be answered first |
| `Palette` | above that | the search over chats, files, settings, extensions and commands |
| `Toasts` | above everything, for a moment | that something went well |

## Hanging a page in

Everything is in `src/application/pages.rs`:

1. `HostCore::draw` has one arm per place, and `draw_page` one per page. An arm returns the `Node` tree of the feature
   crate, or `None` to leave the place out of the window. Fill in yours.
2. `DesktopHost::take` has one arm per place, and `take_on_page` one per page. Send the press to the use case of your page.
   A refusal comes back as `HostError`, and the window says it in `Notices`.

A new page is a new `Surface` in `src/navigation.rs` with its key, its name and its mode; the compiler then asks for the two
arms. What leads to it is an entry of the sidebar (`src/bindings/sidebar.rs`: a `NavEntry` with its `SidebarTarget`).

- Every key is unique in the window, not only on its page: several pages are drawn at once.
- Whether a window shows a page is `WindowState::shows(surface)`, never a comparison with `summary.surface`: the rail stands
  beside the chat.
- What is typed goes to the field that has the focus on any page that is shown (`WindowState::page_text`).
- The page scrolls by itself and is at most 1040 points wide; the frame gives it its margins.
- A column that does not fit folds by the rules in `codepuppy-ui/src/columns.rs`. A page never asks for it.

## A page of the settings

The entries of the settings, in their four groups, are the table `SETTINGS` in `src/bindings/sidebar.rs`. An entry leads to a
page of its own (`Surface::Account`, `Surface::Models`: the crates `features/account` and `features/models`) or to a section
of `Surface::Settings`. The entry of `Surface::Models` and links lead to `feature_models::providers`
(`HostCore::enter_page`); the page with the picker, in the same place, has only its command until the composer has the picker.
Every section is one file in `features/settings/src/sections/`:

| Section | File |
| --- | --- |
| 常规 | `general.rs` |
| 外观 | `appearance.rs` |
| 通知 | `notifications.rs` |
| 快捷键 | `shortcuts.rs` |
| 工具与网络 | `tools.rs` |
| 存储与记忆 | `memory.rs` |
| 运行环境 | `runtimes.rs` |
| 诊断与恢复 | `diagnostics.rs` |

A section has four functions: `cards` draws it, `command` and `choose` say what a press asks for, and `contents` names what the
search of the window finds in it. What a section shows is a field of `ViewProps`, filled in `src/bindings/settings.rs`; what
it asks for is a `FeatureAction`, carried out by `DesktopHost::settings_action`. A section that reads something of its own when
it is opened says so in `HostCore::open_section`; links and presses both come through there.

The parts are those of `codepuppy-ui` (`components/settings.rs` and `components/page.rs`):

- `PageScaffold::new(key, title).centered()`: the title and the 720 points under it. `view` of the settings draws it; a page of
  its own draws it itself. Cards stand 24 points apart: `Stack::column(key).gap(24)`.
- `SettingGroup::new(key, title)`: a card with its title. `.children(rows)`; `.padded()` for a form, `.bare()` for a table;
  `.actions(buttons)` after the title.
- `SettingRow::new(key, title)`: name and `.description(..)` at the left, `.control(nodes)` or `.value(words)` at the right;
  `.status(..)`, `.error(..)` and `.retry(..)` say how the last change went. `SettingRow::switch(key, title, is_on, press)` is
  the row of a switch.

A row that says how its change went takes three lines. `FeatureAction::saving_row` gives the key of its control for the action,
`saving_rows` of the section names the same key, and the row is drawn through `props.saving(key, row)`. The host does the
rest (`src/application/settings/rows.rs`): the change shows at once, the row says 保存中 and 已保存, and one that was not
saved stays there with the reason and 重试. An action without a row is answered at the top of the page.
