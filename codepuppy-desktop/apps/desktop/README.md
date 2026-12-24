# The desktop application

A window is one frame with named places. The shell draws the frame and whatever stands in its places; a page hangs itself
in and needs no change of the shell. The look and the measures are those of the released client
(`packages/ui-mac/src/renderer/design-system/spatial/app-shell.tsx`).

| Place (`Place::…`) | Where it is | What stands there |
| --- | --- | --- |
| `Page` | the middle | the page of the window (`Surface`): chat, extensions, automations, and the pages of the settings |
| `Sidebar` | left of the page | where the mode leads: chats, the parts of the center with its packages, automations, or the sections of the settings (`bindings/sidebar.rs` and its folder) |
| `Rail` | right of the chat | files, changes, terminal and preview: the page `Surface::Workspace` |
| `Tools` | right end of the title bar | what needs a look or offers an action: an update, open problems |
| `Notices` | lower right corner | why a press, or the work it started, failed |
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
