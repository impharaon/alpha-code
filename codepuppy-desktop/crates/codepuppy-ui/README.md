# codepuppy-ui

The design system of the native client: the look of the released client in Rust. `packages/ui-mac/src/renderer/codepuppy-ui/tokens.css` decides every value (a test compares them one by one with the copy in `tests/samples/look`, and one beside the released client compares the copy with the file of today) and `packages/ui-mac/src/renderer/design-system` every component and state. Nothing is designed here; what differs from the released client is a defect.

## A page

A page is a tree of `Node`s, made anew from the state of its feature. It does no I/O, keeps nothing and names no colour.

```rust
use codepuppy_ui::components::{Button, InlineNotice, PageScaffold, SaveStatus, SettingGroup, SettingRow, Switch};
use codepuppy_ui::{IconName, Message, Node, Tone, nodes};

struct Saving {
    is_on: bool,
    status: SaveStatus,
    failure: Option<String>,
}

fn page(saving: &Saving) -> Node {
    let row = SettingRow::switch("settings/save", Message::SettingsReleaseNotes, saving.is_on, "settings.save-toggle");
    let mut children = nodes![SettingGroup::new("settings/chat", None::<Message>).children(nodes![row.status(saving.status)])];
    if let Some(why) = &saving.failure {
        children.insert(0, InlineNotice::new("settings/failure", Tone::Danger, why.clone()).into());
    }
    PageScaffold::new("settings/page", Message::SettingsTabGeneral)
        .actions(nodes![Button::new("settings/again", Message::CommonRetry).icon(IconName::Refresh).press("settings.load")])
        .children(children)
        .into()
}

let page = page(&Saving { is_on: true, status: SaveStatus::Idle, failure: None });
assert_eq!(page.validate(), Ok(()));
assert_eq!(page.component::<Switch>("settings/save").map(|switch| switch.is_on), Some(true));
```

| What | How |
| --- | --- |
| Key | The first argument, `area/control`, once in a window. A `&'static str`, or a `String` for one of many. A control over a choice takes a static key, or `("models/effort", row)` in a list. |
| Words | A `Message`, or a `String` for names and numbers. Words that may be missing also take an `Option`. |
| Press | `.press(..)`, `.close(..)`, `.submit(..)` take a `Command`, a command id, or `("list", index)`, which arrives as `UiIntent::Choose`. Without one there is nothing to press. |
| Choice | `Select`, `Segmented`, `Tabs`, `RadioGroup`, `Slider`, `NumberStepper` send `UiIntent::Choose { listbox: key, index }`. For the last two the index is the value less the smallest one. |
| Off | `.enabled(false)`, or `.blocked(reason)`: it cannot be used, but the keyboard and a reader get to it and learn why. |
| Waiting, failed | `.busy(true)`, `.error(words)`, `.status(SaveStatus::..)`. |
| Typed text | The page gives a field its text as `value`. The application edits the text of the field that has the keyboard, by its key. |
| Popups | Menus, lists, popovers and tooltips open and close by themselves; `.on_open(intent)` tells the page. |
| Dialogs, sheets, toasts | They are open while they are in the tree. `.close(intent)` is Escape, the cross and a press outside. |
| Places | `.children(nodes![..])`, `.actions(..)`, `.lead(..)`, `.badge(..)`, `.meta(..)`, `.footer(..)`, `.control(..)` take nodes: components, or the plain nodes (`Node::Text { .. }`), which look like the components. |

Buttons stand at the right, the main one last. A screen has at most one `Button::primary`. State is one line.

A page does not do hover, pressed, the ring of the keyboard, folding, the arrow keys, the name and the role for a reader: the components do. Read `page.component::<Button>("settings/again")` in a test of a page; every field of a component is public.

## Components

`use codepuppy_ui::components::*;`. The name in brackets is that of the design system where it differs. All builder methods are documented where they are defined.

### Words and layout

| Component | Use |
| --- | --- |
| `Stack::row(key)`, `Stack::column(key)` | Children beside or under one another: `.children(..) .gap(8) .padding([top, right, bottom, left]) .align(..) .justify(Justify::Between) .grow() .one_line() .max_width(..) .scrolls_at(..)`. A row wraps unless it is `.one_line()`. |
| `Text::new(key, words)` | Words, 13 points: `.size(TextSize::Caption) .medium() .strong() .secondary() .muted() .ink(Ink::Tone(..)) .code() .digits() .one_line() .heading(2)`. |
| `Glyph::new(key, mark)` | An icon, or the mark of a product or a vendor, alone or in a frame: `.size(16) .ink(..) .framed(LogoSize::Medium) .quiet()`. `.quiet()` is the frame of the customize centre: grey, without a line, 34 and 44 points. |
| `Divider::new(key)`, `Spacer::new(key)` | A line between two parts, with `.label(..)` a few small words in its middle; the empty room between two groups of a row. |

A mark is an `IconName`, a `BrandName` (GitHub, Notion, …), `Mark::Provider(id)` for the vendor of a model, `Mark::Letters(name)` for what has no picture, or a `Picture`.

### Buttons

| Component | Use |
| --- | --- |
| `Button::new(key, label)` | The secondary button. `Button::primary`, `::ghost`, `::danger`; `.look(ButtonLook::DangerGhost)`. `.sm() .xs() .size(Size::Lg) .wide() .icon(..) .trailing(..) .pill() .busy(..)`. |
| `IconButton::new(key, icon, label)` | A button that is an icon; the label is its tooltip. `.sm() .bordered() .on(..) .busy(..) .keys("Mod+B")`. |
| `Pressable::new(key, label, children)` | Nodes of the page pressed as one: the picture and the name of an account. |

### Fields

| Component | Use |
| --- | --- |
| `TextField::new(key, label, value)` (`Input`) | One line of text, the label above it: `.placeholder(..) .hint(..) .error(..) .icon(..) .suffix(..) .required() .code() .small() .read_only(..) .label_hidden() .label_aside()`. Return sends `.submit(..)`; Return and leaving it send `.commit(..)`. |
| `TextArea::new(key, label, value)` (`Textarea`) | Text of several lines that grows: `.rows(4) .most(2000) .code() .commit(..)`. |
| `SearchField::new(key, label, value)` (`SearchInput`) | Searches a list or a page: `.placeholder(..) .keys("Mod+F") .clear(..) .pill()`; at the head of a panel `.in_panel()`. |
| `Select::new(key, label, items, chosen)` | One of many, in a list under the control: `.sm() .width(160) .label_hidden() .placeholder(..) .hint(..) .error(..)`. |
| `InlineEdit::new(key, label, value)` | A name changed where it stands: `.editing(..) .press(..) .commit(..) .cancel(..)`. |
| `ShortcutField::new(key, label, combo)` (`ShortcutRecorder`) | Records a shortcut: `.recording(..) .held(..) .conflict(..)`. |

### Choices

| Component | Use |
| --- | --- |
| `Switch::new(key, label, is_on)` | On or off at once. `Switch::bare(key, name, is_on)` stands at the end of a row that says its name. |
| `Checkbox::new(key, label, is_ticked)` | One of several that can be ticked; `Checked::Mixed` for some of them. `.bare()` in a table. |
| `RadioGroup::new(key, label, items).chosen(index)` | One of a few, all in sight: `.cards()` with a line of detail, `.horizontal()`. |
| `Segmented::new(key, label, items, chosen)` (`SegmentedControl`) | How the same things are shown: two to four words in one frame. `.sm() .wide()`. |
| `Tabs::new(key, label, items, chosen)` | The panels of a page; the page puts the chosen panel under them. `.actions(..)`, `.gap(8)`. `Item::keyed(..)` gives a tab a key that stays while others come and go. |
| `TabbedPage::new(key, label, tabs)` | `Tabs` with the panel of the chosen one, which fills the rest of the page and scrolls with `.scrolls()`. `panel_key(key)`. |
| `TerminalTabs::new(key, label, items, chosen, add)` | One tab for each terminal and the button for another. `Item::closes(..)` gives a tab its ×; `.leaves_to(key)` names what has the keyboard once the last one is closed. |
| `Slider::new(key, label, value, 0..=100)`, `NumberStepper::new(..)` | A number found by trying; a number between minus and plus that can be typed. `.by(5) .unit(..)`. |

`items` are words, or `Item::new(words)` with `.detail(..) .icon(..) .mark(..) .count(..) .running(..) .closes(..) .enabled(..) .blocked(..)`.

### Over the page

| Component | Use |
| --- | --- |
| `Menu::new(button)` (`DropdownMenu`) | What can be done, behind a button: `.item(MenuItem::new("改名").icon(..).keys("Mod+R").press(..)) .separator() .label(..)`; `MenuItem` also has `.danger() .on(..) .blocked(..)`, and `.asks(dialog)` for an `AlertDialog` of the page that asks first. |
| `ContextMenu::new(key, label, child)` | The same on a right click on `child`. |
| `Popover::new(button)` | A panel beside its control: `.title(..) .children(..) .width(300) .padding(0) .place(..) .closes_on_press()`; a page that holds it open itself says `.open(is_open, toggle)`. |
| `Tooltip::new(child, words)` | A few words about what has none. An `IconButton` and a blocked control have theirs already. |
| `Dialog::new(key, title)` | Something to fill in or to read: `.size(DialogSize::Large) .description(..) .children(..) .footer(nodes![ghost, primary]) .close(..)`. |
| `PictureDialog::new(key, name, pixels, size)` | A picture as large as it is and the window lets it be, always whole: `.caption(..) .close(..)`. |
| `AlertDialog::new(key, title, description)` | Asks before what cannot be undone: `.danger() .confirm(label, intent) .cancel(intent) .busy(..) .error(..)`. |
| `ConsentDialog::new(key, title, items)` | What someone else wants to be allowed, `ConsentItem` by `ConsentItem`: `.allow(..) .deny(..)`. |
| `Sheet::new(key, title)` | Details from the right edge: `.children(..) .footer(..) .close(..)`. |
| `Toasts::new(key, toasts)` | Results in the lower right corner; `Toast::new(key, ToastLook::Success, words).detail(..).action(label, intent)`. A window has one `Toasts`, last in its tree, and takes a toast out after `toast.seconds()`. |

### State

| Component | Use |
| --- | --- |
| `Badge::new(key, words)`, `Badge::count(key, 3)` | A word or a number beside a name: `.tone(Tone::Success) .look(BadgeLook::Outline) .square()`. |
| `RiskTag::new(key, Risk::High)` | How much an action could harm; also from a `RiskClassification`. |
| `StatusMark::new(key, Status::Running)` (`StatusIndicator`) | A dot and a word: `.label(..) .pill() .only()`. |
| `ChatStatus::new(key, words)` | What a chat is at, for the title of its window: `.since(began)` with its time, `.waiting()` for the user. |
| `Loader::new(key, words)` (`Spinner`) | Something is going on. |
| `Skeleton::new(key)` | The outline of what is being loaded: `.lines(3)`. |
| `async_boundary(key, phase, ready)` (`AsyncBoundary`) | `Phase::Loading`, `Failed(why, again)`, `Empty(EmptyState)` or `Ready`, in one place of a page. |
| `Meter::new(key, label, used, total)` (`QuotaMeter`) | How much is used, as a bar or a `.ring()`; it warns from 80 percent and is red from 95. `.value(..) .note(..) .foot(..)`, or as a thin bar without words `.slim()`. |
| `StackedMeter::new(key, label, total)` | What it is used for: `.part(label, value, shown) .rest(label, shown)`. |
| `BarChart::new(key, label, bars)` (`Chart`) | Amounts of money day by day, one bar a day, in as many parts as it has `.series(name, fen)`: `.height(170) .total(label)`. The bar under the pointer says its sum. |
| `Sparkline::new(key, label, values)` | How a number went, as a small line beside it. |
| `UploadRing::new(key, label, percent)` | How far a file is. |
| `Avatar::new(key, letter, name)` | Who somebody is, as the first letter of the name in a circle: `.large()`. |
| `Figure::new(key, label, value)` | A number of a page: `.up(..) .down(..)`. |
| `KeyHints::new(key, "Mod+Shift+K")` (`KbdCombo`) | The keys of a shortcut. |

### Patterns

| Component | Use |
| --- | --- |
| `PageScaffold::new(key, title)` | The title with its buttons, and the page: `.actions(..) .children(..) .breadcrumb(..) .centered() .sticky()`. |
| `Breadcrumb::new(key)` | `.to(label, press) .here(label)`. |
| `SettingGroup::new(key, title)` | Settings that belong together: `.children(rows) .actions(..) .padded() .bare()`. |
| `SettingRow::new(key, title)` | One setting: `.description(..) .icon(..) .control(..) .value(..) .status(..) .error(..) .retry(..) .nested()`. `SettingRow::switch(key, title, is_on, press)` is the row of a switch. |
| `Form::new(key, children)` | Fields and their two buttons: `.submit(..) .cancel(..) .submit_label(..) .busy(..) .error(..) .two_columns()`. |
| `FormField::new(key, label, control)` | Label, hint and error of a control that has none of its own. `Fieldset::new(key, legend, children)` for fields that belong together. |
| `InlineNotice::new(key, tone, words)` | Something to know, beside what it is about: `.title(..) .actions(..)`. |
| `Banner::new(key, tone, words)` | The state of the whole page in one line at its top: `.icon(..) .detail(..) .actions(..)`. |
| `EmptyState::new(key, title)` | Nothing is here yet: `.icon(..) .description(..) .actions(..)`. |
| `FilterBar::new(key, label, children)`, `FilterChip::new(key, label, is_on)` | The conditions of a list. A chip `.value(..)` opens a `Menu` or a `Popover`; `.dashed()` adds a condition. |
| `CatalogCard::new(key, label, rows)`, `DirectoryRow::new(key, name)` | Things to pick from, in two columns: `.lead(..) .description(..) .badge(..) .meta(..) .actions(..) .open(..)`, `.dimmed(..)` for one that is out of use. |
| `EntityDetailHeader::new(key, title)` | The head of the page of one thing: `.lead(..) .badge(..) .meta(..) .actions(..)`. |
| `KeyValueCard::new(key)`, `KeyValueList::new(key)` | Three or four numbers side by side; names with their values one under another: `.item(label, words) .item_with(label, words, nodes)`; a list in a frame of its own is `.framed()`. |
| `DataTable::new(key, label, columns)` | Rows under heads that sort them: `DataColumn::new(head).sortable().end().muted().digits()`, `.row([DataCell::new(words).sort_by(1200), DataCell::nodes(..)]) .group(..) .dense() .title(..) .actions(..) .footer(..)`. Words are sorted as they are read, Chinese by pinyin; numbers among words are words. `csv_file(heads, rows)` makes the same a file a spreadsheet opens. |
| `StepProcessRow::new(key, summary, steps)` | What was done, folded to one line: `ProcessStep::new(words, StepState::Done).code(..).time(..)`. |
| `CollapsibleGroup::new(key, title)` | Anything folded under one line: `.detail(..) .meta(..) .children(..) .open_at_first()`; `.section()` for a part of a page. |
| `ApprovalDockCard::new(key, title)` | What the engine asks: `.risk(..) .children(nodes![ApprovalTarget::new(key, target)]) .deny(..) .allow_once(..) .allow_always(..) .pending(..) .provenance(nodes![ApprovalProvenance::new(..)])`. |

### Answers

`Markdown::new(key, text)` draws what a model wrote: paragraphs, headings, lists, quotes, tables, links, pictures, and code in colours with a button that copies it. A selection goes over all of it and is copied as text, with the marks of lists and tabs between cells, and as HTML. A spreadsheet takes a copied table as cells, the empty ones too.

```rust
use codepuppy_ui::components::{Markdown, markdown_link};
use codepuppy_ui::{Node, UiIntent, nodes};

const ANSWER: &str = "chat/answer";

fn answer(text: &str, is_streaming: bool) -> Node {
    Markdown::new(ANSWER, text).streaming(is_streaming).into()
}

/// The address of the link that was pressed.
fn link(text: &str, intent: &UiIntent) -> Option<String> {
    match intent {
        UiIntent::Choose { listbox: ANSWER, index } => markdown_link(text, *index),
        _ => None,
    }
}

let text = "See [the theme](src/theme.rs) or https://example.com.";
assert_eq!(answer(text, true).validate(), Ok(()));
let pressed = UiIntent::Choose { listbox: ANSWER, index: 0 };
assert_eq!(link(text, &pressed).as_deref(), Some("src/theme.rs"));
```

- While `.streaming(true)` the page hands over the longer text and only the last block is made again; the blocks before it keep their place. An answer that did not change is not made again, so a page may hand over all it shows on every run. It is still laid out with the page: a page of many long answers hands over those in sight.
- The page decides where a link leads: an address of the web, a `mailto:`, a file of the project (`docs/plan.md`, `src/main.rs:12`) or a place in the answer (`#..`).
- It is at most 760 points wide, brings its room above and below, and is cut at 60 000 letters.
- `.opens(FIGURES)` gives the blocks `mermaid`, `chart` and `datatable` a button that opens them by themselves. A press arrives as `UiIntent::Choose { listbox: FIGURES, index }`, and `markdown_block(text, index)` tells the language and the text of the block. One that is still being written has none.
- `Markdown::of_file(key, file)` sets a file as a page to read, 656 points wide, with its notes (`> [!TIP]`), the language over its code, and its HTML as it is written; a picture is a link to its file. `MarkdownFile::read(text)` takes the longer the more there is to read and belongs on another thread; `file.link(number)` tells an address.
- A block of code in the language `datatable` is a table written as data, in the form of the released client (`packages/ui-mac/src/shared/rich-block-manifest.ts`). It is a `DataTable` as soon as its end is there. One with a mistake stays as it was written, and under it stands what is wrong.
- One in the language `chart` is drawn as bars, lines, areas or a ring, and one in the language `callout` as a note. A chart stands in a frame with its title, which makes it larger and smaller, copies its source and opens it by itself.
- A formula (`$..$`, `$$..$$`, a block in the language `math`) and a diagram (`mermaid`, in the frame of a chart) are drawn by whoever does that for the window: `NativeSlots::draw_with(drawings)`, a `components::drawings::Drawings`. The text says which it shows and how near they are to being seen, and only those are drawn. Until one is there, and in a window nobody draws for, its source stands in its place. The source is also what is copied and read out. One with a mistake stays as it was written, with what is wrong.
- `.export(TABLES)` gives each table and each chart a button that saves its numbers. A press arrives as `UiIntent::Choose { listbox: TABLES, index }`, and `markdown_table(text, index)` is the name and the content of the file, the rows of a table as they are sorted on the screen. The released client asks where to save it and proposes the title of the chart, or `数据表.csv` (`Message::AnswerTable`). Without `.export(..)` there is no button.
- `.pictures(SAVED)` shows the pictures. Whoever draws the formulas of the window loads them (`DrawingKind::Picture`, whose source is the address), without asking, as the released client does, as soon as somebody is near to seeing them. `https:` is loaded from the web, and every step of a redirect has to be `https:` too; `data:` is the picture itself. Nothing stands in the place of one that is on its way. One that cannot be shown is a mark and its words, and so is one with any other address (`http:`, the path of a file), which is never loaded.
- A picture stands in its line, a point for each pixel or as large as `<img width height>` says. In a link it is pressed as the link. A right click copies it, or saves its file: that arrives as `UiIntent::Choose { listbox: SAVED, index }`, and `markdown_pictures(text)[index]` is the address. The released client asks where to save it and proposes the name of the file.
- `.times(TIMES)` makes the times between the words (`[12:30]`, `[1:02:03]`) links, for as long as there is a recording that plays from there. A press arrives as `UiIntent::Choose { listbox: TIMES, index }`, whose index is the second. In code, in a formula and in a link there is none. Without `.times(..)` they are words. The released client draws them as links at all times, and a press does nothing while no recording is open.

Other than in the released client, on purpose: links have the colour they have in documents and not the blue of the browser; code has colours and a button that copies it; the boxes of tasks (`[x]`) and what a footnote says are shown as they were written, where the released client loses them. A picture wider than the answer is made as wide as the answer, where the released client cuts it at the edge of the window; what `align="center"` says of one is not followed. Tab goes to the links among the words of a paragraph before the pictures in it that are links. A table written as data looks as `DataTable` does; there it stands in the frame of a plain table as well, and does not fill its card. A copied row that begins with an empty cell keeps it; there it moves to the left. Missing: see the end.

### The composer

One block with the text, what goes along with it, and its controls. The page gives every part; what a control opens hangs on the block, so each panel gets the key of the composer.

| Component | Use |
| --- | --- |
| `ComposerSurface::new(key, label, text)` | The text and what stands around it: `.placeholder(..) .preedit(..) .queue(..) .attachments(label, files) .route(PictureRoute::Seen, words) .comments(label, chips) .notice(..) .tools(..) .tools_end(..) .tray(..) .list(..)`. `.active(offer_row_key(LIST, 2))` names the row the keys are on while the keyboard stays in the text. `.first()` on the first page. |
| `ComposerTray::new(key, children)` | The strip under it: `ComposerChip`s `.in_tray()`. |
| `ComposerChip::new(key, label)` | A control of the bar: `.icon(ComposerIcon::Folder) .vendor(mark) .name(..) .tip(..) .arrow() .muted(..) .press(..)`; `ComposerChip::tier(key, TierLook::Ask, label)` for the permission, `::icon_only(..)` for the plus, `::ring(key, 40, label)` for how full something is. |
| `SendButton::new(key, label, SendState::Ready)` | The round button that sends, or stops while an answer is written. |
| `ComposerFold::wide(key, composer, children)`, `::narrow(..)` | What is there only while the composer is wide, or only while it is narrow. |
| `ComposerPanel::new(chip, composer)` | What a chip opens: `.head(..) .children(..) .foot(..) .side(PanelSide::End) .under(is_first_page)`, as wide as `.least(360)` or more, or `.wide(340)` whatever is in it. `.marks_first()` when Return is to take the first row at once, `.open(is_open, toggle)` when the page keeps that itself. |
| `ChoiceMenu::new(key, label, entries, chosen)` | Rows of which one is chosen, in a panel: `ChoiceRow::new(label).mark(..).detail(..).note(..).aside(..)`, `ChoiceEntry::Title(..)`, `::Separator`, `::Note(..)`; `::Lacking(title, notice)` over rows that are not all there and `::Empty(title, words)` in place of rows still to come. A row `.asks(dialog)` opens an `AlertDialog` first. One that cannot be chosen yet is `.muted(true)`, and its `.press(..)` helps to get it. |
| `PanelNotice::new(key, tone, words)` | A line in a panel with at most one button, `.action(key, label, press)`: how things stand, in its `.head(..)`, or what there is to know of the list, `.foot()`, in its `.foot(..)`. |
| `OfferList::new(key, label, composer, groups, marked)` | What a `/` or an `@` offers: `OfferGroup::new(title, rows)`, `OfferRow::new(OfferIcon::File, name, OfferLook::Path).detail(..).tag(..)`. |
| `AttachmentChip::new(key, name)` | A file that goes along: `.state(AttachmentState::Busy) .size(..) .detail(..) .remove(key, label, press)`; `.press(key, intent)` when it opens something. In a message it is `.sent()`, and says what became of it with a sign before the words, `.mark(Some(Tone::Success))`, and what helps after them, `.way(key, label, press)`. `.small(icon)` is the low one of a comment on a line. |
| `AttachedPicture::new(key, name)` | A picture that goes along: `.picture(pixels, size)` as soon as it is read, `.place(PicturePlace::Alone)` in a message, `.route(..)` for how the model gets it, `.open(key, label, press) .remove(key, label, press)`. |
| `QueuedInputsBar::new(key, label, rows)` | What waits for its turn: `QueuedInput::new(text).steering(..).items(menu).removes(item)`. `.clear(press)` takes all of it back, once there are two. |
| `ComposerNotice::new(key, words)` | What became of a message: `.look(NoticeLook::Failed) .detail(..) .busy() .since(began) .action(key, label, press)`. |
| `QuestionCard::new(key, label, questions)` | What the assistant asks, over the composer: `QuestionPart::new(key, words, answers).kicker(..).help(..)` for each question. Its buttons `.submit(button)` and `.dismiss(button)` stay in view while a long one scrolls. `.error(key, words)` when the answer did not arrive. |
| `OptionPills::new(LIST, label, options, picked)` | The answers of a question to pick from: one of them, or with `.multiple(true)` several. The page keeps which. |
| `DockLine::new(key, words)` | Where the chat stands, with a way back: `.detail(key, words) .action(Button)`. |

### A chat

`ChatPage::chat(key, id, label)` is the whole page of a chat and `ChatPage::first(key, greeting)` the page a chat begins on. The composer keeps its text and the keyboard from one to the other. The page takes the whole place of a page (`PageSlot { fills: true, .. }` of the frame), and its messages scroll in it.

It is given the turns around those in sight, not a whole long chat: `.more(before, after)` says what is left out. When it needs others, `.around(TURNS)` sends the number of the turn that is first in sight, and what the reader sees stays where it is; `.latest(press)` is sent when the reader is at the end again. At the end it follows what is written. `.newest(question)` takes it there when another question was asked.

| Component | Use |
| --- | --- |
| `QuestionBubble::new(key, text)` | What the user wrote: `.pictures(..) .files(..) .comments(label, cards) .edit(key, label, press)`, and under it as what, with which model and when: `.meta(..) .dot(ModeDot::Tier(look))`. |
| `CommentCard::new(key, comment)` | A comment on a line of the changes that went with a message: its place, the line, all of what was written. |
| `TurnSteps::new(key, words)` | What was done for an answer, folded behind one line: `.failed(..) .took(..)`, and while it goes on `.running(StepsNow::Doing { .. }, status) .answering(is_answering) .since(began)`. |
| `TurnStep::new(key)` | One of them: `.icon(StepIcon::Read) .verb(..) .object(..) .code(..) .state(..) .since(began) .end(..) .detail(vec![StepDetail::Command { line, wrote }]) .steps(..)`. |
| `AnswerFoot::new(key, answer)` | The line under a finished answer, with the button that copies it: `.provider(..) .agent(..) .model(..) .kept((level, words)) .used(..)`. |
| `TurnNotice::new(key, TurnEnd::Failed, words)` | How a turn ended without an answer: `.detail(..) .code(..) .way(key, label, press)`. |
| `CompactionNote::new(key, label, more, summary)` | Where a chat was summed up. |
| `ProducedFile::new(key, name).size(..).press(..)` | A file a turn made or changed. `.handed(kind, picture)` for one the assistant hands over: larger, with its picture small. |
| `ExtensionCard::new(key, icon, does, name)` | An extension the assistant looked for or installed: `.meta(..)` at the end of its head, and below that `.lead(..) .title(..) .about(..) .lines(..) .state(..) .actions(..)`. |
| `ChatNotice::new(key, words)` | A chat that is read, cannot be read or is empty: `.busy() .hint(..) .retry(..)`. |

### Files

| Component | Use |
| --- | --- |
| `Tree::new(key, label, rows, chosen)` | What lies in a folder, a `TreeRow` for every line in sight: `TreeRow::new(name).depth(1).meta("12 KB")`, `.folder(is_open)`, `.change("M", Tone::Warning)`. A press sends the index of the row; a folder is opened by the page, which then gives the rows in it. `.list()` for files without folders. |
| `CodeView::new(key, label, code)` | A file with the numbers of its lines and a button that copies it: `.language("rs")`. It makes only the lines in sight. |
| `ChangesHead::new(key, files, additions, deletions)` | The head over what a turn changed: `.sides(list, is_split, has_room) .all(press, is_open)`. |
| `Node::Diff { key, label_message, rows }` | The changed files with their lines, under each other or in pairs beside each other: `DiffRow` by `DiffRow`, as the page has unfolded them. It sends `UiIntent::Diff { diff, row, press }`, and `UiIntent::Placed` with its width, by which the page offers the pairs. |
| `PreviewFrame::new(key, title)` | The place of a file: `.status(Status::Success, "已校验") .isolated() .note(..) .children(..)`. |
| `PreviewPicture::new(key, words, picture)` | A picture as a whole, never larger than it is. `.open(..)` is sent by a double press. |
| `PreviewLoading::new(key)`, `PreviewCard::new(key, title)` | A file is being read: `.read(..) .cancel(..)`. Why it is not shown and what can be done: `.tone(..) .detail(..) .fact(..) .actions(buttons)`. |
| `file_menu(key, [(FileAction::ZoomIn, press), ..])` | What can be done with the file, behind 「⋯」 in the row of the tabs: before and after it, its size, copying, opening elsewhere. `None` for a press says that it is at its end. |
| `RailEmpty::new(key, RailPage::Changes, title)` | A page of the rail that has nothing to show: `.description(..) .actions(..)`. It stands at 30 % of the height the page has. |

The preview has no bar for its size, its pages or a search, as in the released client: a document is drawn without the bar of its viewer, and its size is in the menu of the file. A frame, a card and `RailEmpty` fill the height of their place, so the page gives them one.

### Keys of the parts

| Key | Of |
| --- | --- |
| `popup_key(key)`, `menu_item_key(key, index)` | What a control opens, and an entry of its menu. |
| `open_key(key)` | What opens a `DirectoryRow`. |
| `fold_key(key)` | The line that folds a `CollapsibleGroup` or a `StepProcessRow`. |
| `clear_key(key)`, `close_key(key, index)` | The cross of a `SearchField` and of a tab. |
| `approval_part_key(key, "deny")` | `title`, `risk`, `deny`, `allow-once`, `allow-always` of an `ApprovalDockCard`. |
| `{key}:row`, `{key}:row:retry` | The row of `SettingRow::switch` and its retry button. |
| `{key}:cancel`, `{key}:submit`, `{key}:error` | The parts of a `Form`. |
| `{key}:loading`, `{key}:failed`, `{key}:retry` | The phases of `async_boundary`. |
| `{key}#{row}`, `{key}:head{column}` | A row and a head of a `DataTable`. |
| `{key}:block{n}`, `{key}:block{n}:copy`, `{key}:link{n}`, `{key}:image{n}`, `{key}:time{n}@{second}` | A block of a `Markdown`, the button that copies its code, a link, a picture and a time by their numbers. A picture that is all there is of a link has the key of the link. A table written as data has the key of its block; `{key}:block{n}:export` saves it. |
| `tree_row_key(key, "src/lib.rs")` | A row of a `Tree`. |
| `{key}#{row}`, `diff_part_key(key, row, press)` | A row of a `Node::Diff`, and what is pressed on it. |
| `offer_row_key(key, index)`, `queued_menu_key(key, index)` | A row of an `OfferList`; the button of a row of a `QueuedInputsBar` that opens its menu. |
| `{key}:log`, `{key}:log:jump`, `{key}:greeting` | The messages of a `ChatPage`, the button that goes to their end, the words of the first page. |
| `{key}:all`, `{key}:copy`, `{key}:body` | The line of `TurnSteps` that shows the earlier ones; the button that copies a question or an answer; the words of a question. |
| `all_files_key(key)`, `cancel_key(key)`, `{key}:copy` | The button for all files of a `ChangesHead`, the one that gives up a `PreviewLoading`, the one that copies a `CodeView`. |

## Colours and sizes

A page says what a thing is: `Tone`, `Ink`, `Risk`, `TextSize`. Only the frame of the window and what paints by itself take values: `theme.palette.<name>`, `theme.palette.tone(..)`, `theme.shadows`, `theme.typography` and the constants of `tokens` (`space`, `radius`, `leading`, `weight`, `motion`, `focus`, `layer`, `frame`). `src/tokens.rs` has every colour beside its name in `tokens.css`; those with another name are:

| `tokens.css` | `Palette` |
| --- | --- |
| `bg-chrome`, `bg-canvas`, `bg-subtle`, `bg-muted`, `bg-inset` | `window_background`, `canvas`, `subtle_background`, `muted_background`, `inset_background` |
| `surface`, `surface-raised` | `panel_background`, `raised_background` |
| `text`, `text-tertiary` | `text_primary`, `text_muted` |
| `primary-fg`, `ring`, `error-solid`, `error` | `on_primary`, `focus_ring`, `danger_solid`, `danger` |

## The window

What the application does once for each window:

1. `dress_app(App::new(spec))` opens it: letters as thin and as wide as in the released client, and Tab stops at every control.
2. The view calls `theme.dress(cx)` on every run: the ring of the keyboard, the pointer, tooltips.
3. The page is drawn with `render_node_in(&page, context, WindowParts { selected, slots: Some(&slots) }, dispatch)`. The `NativeSlots` of the window remember what is open, folded and sorted.
4. `components::overlay_layer()` is the last child of the root. Without it no menu, dialog or toast is seen.
5. `page.show_composition(field, text)` shows what the input method composes.
6. What says how long something goes on (`.since(began)`) goes on by itself, whole seconds at a time: `slots.redrawn(cx.unix_ms())` before the page is drawn, `slots.go_on(tx)` in the poll of the window. A window has one clock for all of them. It runs only while something goes on in a window that is seen, and nothing is drawn or laid out for it but the words themselves.

The title says the folder of a chat, its name and its `ChatStatus` under `TITLE_WITHIN_KEY`, `TITLE_KEY` and `TITLE_STATUS_KEY`. A window of `NARROW_WINDOW` points or less has no room for the last one.

The frame gives a page its width (at most 1040 points), its room at the sides and its scrolling: `PageRoom::Column`. With `Width` it only scrolls it, and with `Whole` the page has the place to itself.

## Pictures

```sh
cargo build -p codepuppy-ui --example gallery --features rune/tooling --locked --offline
"$CARGO_TARGET_DIR/debug/examples/gallery" --snap out.png --scene settings --settle --size 760x1000 --scale 2 --theme dark
```

No window opens. Build it anew after `cargo test`, which leaves one without the feature `rune/tooling`: that one says so and ends. The scenes are the pages of `examples/gallery/scenes.rs`: `buttons`, `status`, `choices`, `fields`, `popups`, `ranges`, `dialog`, `alert`, `consent`, `sheet`, `notices`, `settings`, `form`, `catalog`, `process`, `approval`, `page`, `table`, `answer`, `edges`, `written`, `data`, `pictures`, `nodes`, `changes`, `split`, `tree`, `code`, `excerpt`, `cards`, `picture`, `empty`, `palette`, `composer`, `add`, `tiers`, `models`, `offers`, `first`, `chat`, `running`, `waiting`, `begins`.

## Not here

| In the design system | State |
| --- | --- |
| Of an answer: a picture a diagram names (`A@{ img: .. }`) | Missing. What draws a diagram has no network: one that needs a picture is shown as it was written. |
| Of pictures: moving ones, dragging one out of the window, and those of a Markdown file | Missing. A `Picture` is one frame. In a file the words of a picture are a link to it. |
| Of an answer: lines of a paragraph evened out (`text-wrap: pretty`) | Missing. Rune evens out all texts of a window or none. |
| The letters of `codepuppy-ui/base.css`: digits of one width, straight sixes and nines, PingFang's slanted comma | Only in answers. The released client has them on all its older pages: chat, home, composer, extensions. |
| `ToolCallCard`, `TerminalView`, `ProvenanceBadge` | Missing. A chat of the released client says it in `TurnStep`s. |
| `AppShell`, `ContextualSidebar`, `ResizableRail`, `SplitPane`, `StartupScreen` | The frame of the window. |
| `MediaPlayer` | Missing. The preview of sound and film uses it. |
| `Chart`: lines and side by side bars, `DiagramFrame` | Parts of `Markdown`: only an answer has them. |
| `SchemaForm` | `Form` and the fields draw it. Reading a schema and checking what was typed belongs to the feature that asks. |
| `Combobox`, `HoverCard`, `DropZone`, `DiffViewer`, `Timestamp` | Missing. No page of the released client uses them; what a turn changed is `Node::Diff`. |
| `DataTable`: rows that unfold | Missing. No page unfolds rows. |
