//! CodePuppy design system (design §6.1, D2, E4).
//!
//! Features describe pages as a declarative tree of [`Node`]s carrying stable accessibility
//! keys (`domain/control`), typed message keys and command identifiers. The tree is inert
//! data: it performs no I/O and can be inspected headlessly in tests. Keyboard behaviour
//! follows Rune's headless WAI-ARIA primitives; rendering the tree with Rune is this crate's
//! job alone (T02). Features never depend on Rune directly.
//!
//! - [`tokens`]: the design tokens of the released client, held to its file by a test.
//! - [`theme`]: the CodePuppy [`DesktopTheme`]: the tokens of one look and the type scale.
//! - [`icons`]: the line icons and the marks of other products and of vendors.
//! - [`i18n`]: the typed [`I18nCatalog`] over the closed [`Message`] set.
//! - [`commands`]: the closed [`Command`] set and its keyboard shortcuts.
//! - [`timeline`]: the six-milestone [`StartupTimeline`].
//! - [`components`]: the components of the design system, which pages are made of.
//! - [`widgets`]: accessible keyed Rune controls; [`render`] turns [`Node`] trees into them.
//! - [`frame`]: the frame of a window with its named places; [`columns`]: which of them fit.
//! - [`native_slot`]: where a window has the views the operating system draws.
//! - [`system`]: starting at login, sleep and lock, and what else only Rune has of the system.
#![forbid(unsafe_code)]

pub mod columns;
pub mod commands;
pub mod components;
pub mod csv;
mod diff;
pub mod frame;
pub mod i18n;
pub mod icons;
pub mod native_slot;
pub mod render;
pub mod sidebar;
pub mod system;
pub mod terminal;
pub mod theme;
pub mod timeline;
pub mod tokens;
pub mod widgets;

/// Rune host surface for the composition root. The design system is the only crate that
/// depends on Rune (D2); the application drives its windows and headless frames through these
/// re-exports and never names Rune itself.
pub mod host {
    pub use rune::rune_a11y::{Node as A11yNode, Role as A11yRole};
    pub use rune::{
        App, AppSpec, Cx, El, ElementInfo, Env, Ime, Key, KeyEvent, KeyPlatform, Mods, PhysicalInput, PhysicalKeyCode,
        Runtime, Tx, WheelEvent,
    };
    // Windows, links, later launches and menus of the operating system.
    /// The first statement of a `main` that may run a window: the helper of an update that opened this
    /// process hears that it runs, and with its first frame that it is up.
    pub use rune::handoff::init as announce_start;
    pub use rune::{
        AppHandle, CloseResponse, LaunchArgs, MenuItem, MenuItemAction, MenuLocation, NativeView, StandardEditAction,
        WindowHandle, WindowSpec, open_window, run_windows, single_instance, system_languages, url_schemes,
    };
    // Draws a runtime without a window into a picture, for the tools that compare pages.
    pub use rune::render::{Gpu, OFFSCREEN_FORMAT, Offscreen, Renderer, write_png};
    // The clipboard, dialogs, the share sheet and the events `system` puts into words.
    pub use rune::{
        AboutPanel, ClipboardContent, ClipboardImage, CopyError, FileDialogError, FileDialogKind, FileDialogOptions,
        PasteContentHandler, PowerEvent, Share,
    };
    // What the frame of a window is put together from.
    pub use rune::{Chrome, Titlebar, col};
}

pub use columns::{Column, Columns};
pub use commands::{
    Command, CommandRegistry, DesktopMenu, EditChord, ShortcutReport, ShortcutRow, held_modifiers, key_in_place,
    name_menus, recorded_chord, same_chord,
};
pub use diff::{DiffFile, DiffLine, DiffLineTint, DiffPress, DiffRow, diff_count, diff_line_path, diff_part_key};
pub use frame::{
    ColumnSlot, FrameIntent, ModeButton, NoticeSlot, PageSlot, RailToggle, WindowFrame, page_window, window_frame,
};
pub use i18n::{I18nCatalog, Locale, Message, format_change, format_money, grouped, yuan};
pub use icons::{BrandName, IconName, ProviderMark};
pub use native_slot::{NativeSlot, NativeSlots};
pub use render::{
    RenderContext, UiIntent, WindowParts, action_list_key, approval_part_key, choice_text, list_item_key, option_key,
    render_node, render_node_in, section_title_key,
};
pub use sidebar::{ContextualSidebar, SideButton, SideLevel, SideMark, SidePart, SideRow, SideSearch, SideSection};
pub use terminal::{
    HeldKeys, TerminalAct, TerminalFoot, TerminalPlace, stage_key, terminal_cursor_key, terminal_foot_key,
};
pub use theme::{ColorMode, DesktopTheme, Palette, Shadows, Swatch, ThemeChoice, Tone, ToneColors, Typography};
pub use theme::{dress_app, risk_tone};
pub use timeline::{DiagnosticLabel, StartupTimeline, TimelineEntry, TimelineError, validate_records};
pub use widgets::{
    BannerRole, action_button, choice_pill, info_banner, press_scope, status_badge, switch_control, text_preview_box,
};

use codepuppy_contracts::entities::{A11yNodeKey, CommandId, I18nKey, IdError, RiskClassification};
use components::{Component, Fact, NodeKey};
use rune_headless::list_nav::{NavAction, NavPolicy};
use rune_headless::{RovingFocus, RovingOutcome};

/// WAI-ARIA role of an interactive or structural node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Group,
    Heading,
    Text,
    Button,
    Switch,
    Listbox,
    Option,
    Textbox,
    Status,
    Alert,
    Radio,
    Tab,
    TabList,
    TabPanel,
    List,
    ListItem,
    Img,
    Checkbox,
    RadioGroup,
    Slider,
    Combobox,
    Menu,
    MenuItem,
    SpinButton,
    Table,
    Dialog,
    AlertDialog,
    Region,
    Form,
    /// The way to a page.
    Navigation,
    Meter,
    Progressbar,
    Separator,
    Tree,
    TreeItem,
    /// Only room or a line: not read.
    Presentation,
    Terminal,
}

impl Role {
    /// WAI-ARIA role name given to the rendered element.
    pub const fn aria(self) -> &'static str {
        match self {
            Self::Group => "group",
            Self::Heading => "heading",
            Self::Text => "text",
            Self::Button => "button",
            Self::Switch => "switch",
            Self::Listbox => "listbox",
            Self::Option => "option",
            Self::Textbox => "textbox",
            Self::Status => "status",
            Self::Alert => "alert",
            Self::Radio => "radio",
            Self::Tab => "tab",
            Self::TabList => "tablist",
            Self::TabPanel => "tabpanel",
            Self::List => "list",
            Self::ListItem => "listitem",
            Self::Img => "img",
            Self::Checkbox => "checkbox",
            Self::RadioGroup => "radiogroup",
            Self::Slider => "slider",
            Self::Combobox => "combobox",
            Self::Menu => "menu",
            Self::MenuItem => "menuitem",
            Self::SpinButton => "spinbutton",
            Self::Table => "table",
            Self::Dialog => "dialog",
            Self::AlertDialog => "alertdialog",
            Self::Region => "region",
            Self::Form => "form",
            Self::Navigation => "navigation",
            Self::Meter => "meter",
            Self::Progressbar => "progressbar",
            Self::Separator => "separator",
            Self::Tree => "tree",
            Self::TreeItem => "treeitem",
            Self::Presentation => "presentation",
            Self::Terminal => "terminal",
        }
    }
}

/// What a choice shows: a translated message, or text that is shown as is (model names,
/// numbers, identifiers).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChoiceLabel {
    Message(&'static str),
    Text(String),
}

impl ChoiceLabel {
    /// The message key of a translated label.
    pub const fn message_key(&self) -> Option<&'static str> {
        match self {
            Self::Message(message) => Some(message),
            Self::Text(_) => None,
        }
    }
}

/// One choice of a selection list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub key: &'static str,
    pub label: ChoiceLabel,
    pub selected: bool,
    pub enabled: bool,
}

impl Choice {
    /// A choice labelled with the message keyed `message`.
    pub const fn message(key: &'static str, message: &'static str, selected: bool, enabled: bool) -> Choice {
        Choice { key, label: ChoiceLabel::Message(message), selected, enabled }
    }

    /// A choice labelled with `text` as is.
    pub fn text(key: &'static str, text: impl Into<String>, selected: bool, enabled: bool) -> Choice {
        Choice { key, label: ChoiceLabel::Text(text.into()), selected, enabled }
    }

    /// The message key of a translated label.
    pub const fn message_key(&self) -> Option<&'static str> {
        self.label.message_key()
    }
}

/// Which of the user's fixed-width fonts a [`Node::Code`] is set in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodeFace {
    /// The code font: file contents and diffs.
    Code,
    /// The terminal font: what a terminal or a command printed.
    Terminal,
}

/// Declarative view node. Keys are `&'static str` in `domain/control` form; message keys
/// are resolved by the catalog at render time. [`Node::validate`] checks every key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Column {
        key: &'static str,
        children: Vec<Node>,
    },
    Heading {
        key: &'static str,
        message: &'static str,
    },
    Text {
        key: &'static str,
        text: String,
    },
    Notice {
        key: &'static str,
        message: &'static str,
    },
    /// A refusal or failure announced at once (`role="alert"`).
    Alert {
        key: &'static str,
        message: &'static str,
    },
    Button {
        key: &'static str,
        message: &'static str,
        command: &'static str,
        enabled: bool,
    },
    Switch {
        key: &'static str,
        message: &'static str,
        on: bool,
        command: &'static str,
    },
    Listbox {
        key: &'static str,
        message: &'static str,
        choices: Vec<Choice>,
    },
    /// An editable text box. `value` is the committed text; `preedit` is the input method's
    /// open composition, shown after it and not yet part of it.
    Textbox {
        key: &'static str,
        message: &'static str,
        value: String,
        preedit: Option<String>,
    },
    /// Children laid out side by side.
    Row {
        key: &'static str,
        children: Vec<Node>,
    },
    /// A titled group (`role="group"` named by its heading).
    Section {
        key: &'static str,
        title_message: &'static str,
        children: Vec<Node>,
    },
    /// A tab list (`role="tablist"`) of `tabs`; Left/Right move between enabled tabs and pick
    /// them. A pick arrives as [`UiIntent::Choose`] with this node's key and the tab's index.
    Tabs {
        key: &'static str,
        label_message: &'static str,
        tabs: Vec<Choice>,
    },
    /// A short status label in a tone (`role="status"`), such as a risk or provenance badge.
    Badge {
        key: &'static str,
        tone: theme::Tone,
        label: ChoiceLabel,
    },
    /// A single text field (`role="textbox"`). Read-only unless `editable`; the application owns
    /// the edits of an editable one. An empty `value` shows the placeholder.
    TextInput {
        key: &'static str,
        label_message: &'static str,
        value: String,
        placeholder_message: &'static str,
        editable: bool,
    },
    /// The non-modal approval bar anchored under the conversation (#1478). It never traps focus
    /// or makes the page inert, so the timeline, files and tabs stay usable while it is shown.
    /// It carries the request's risk badge (#1314) and the answer buttons; a press arrives as the
    /// named command. Escape is decided by [`handle_approval_escape`].
    ApprovalBanner {
        key: &'static str,
        title: String,
        /// Whose request it is, where that is not plain from where the card stands.
        source: Option<String>,
        scope_detail: String,
        risk: RiskClassification,
        allow_once_cmd: &'static str,
        allow_always_cmd: Option<&'static str>,
        deny_cmd: &'static str,
    },
    /// The mounted window of a long list (`role="list"`). `items` are the rows from
    /// `viewport_start` on; each row announces its place among `total_count`.
    VirtualList {
        key: &'static str,
        label_message: &'static str,
        total_count: usize,
        viewport_start: usize,
        items: Vec<Node>,
    },
    /// Entries of text, each with the same buttons of its own (`role="list"` of `listitem`s named
    /// by their text). A press on button `button` of entry `entry` arrives as
    /// [`UiIntent::Choose`] with this node's key and the index `entry * buttons.len() + button`.
    ActionList {
        key: &'static str,
        label_message: &'static str,
        buttons: Vec<ActionListButton>,
        entries: Vec<String>,
        /// Whether the buttons can be pressed now.
        enabled: bool,
    },
    /// What stands left of a page.
    Sidebar(Box<ContextualSidebar>),
    /// Code, a diff or terminal output, in the user's font for it, line breaks as they are.
    Code {
        key: &'static str,
        face: CodeFace,
        text: String,
    },
    /// Changed files with their lines (`role="list"`), of any length: only the rows in view are drawn, as
    /// the page around them scrolls. A press on a row arrives as [`UiIntent::Diff`] with this node's key,
    /// and the room the rows have as [`UiIntent::Placed`].
    Diff {
        key: &'static str,
        label_message: &'static str,
        rows: std::sync::Arc<[DiffRow]>,
        /// What the rows say is written under the lines. With it, though it is empty, every line can be
        /// commented on.
        notes: Option<Vec<Node>>,
    },
    /// A picture (`role="img"`) read as `alt`: straight-alpha sRGB RGBA8 pixels, rows top first. It is
    /// drawn a point per pixel, or as wide as there is room, in its own shape. Pass the same `Arc`
    /// while the picture stays the same: its bytes then go to the graphics card once, not every frame.
    /// `open` is what a double press asks for.
    RasterImage {
        open: Option<&'static str>,
        key: &'static str,
        alt: String,
        width: u32,
        height: u32,
        rgba: std::sync::Arc<[u8]>,
    },
    /// The screen of a terminal, on a stage of its own that fills the room it has. Its keys arrive at the
    /// window under this node's key, and what the pointer does as [`UiIntent::Terminal`].
    Terminal {
        key: &'static str,
        /// What the terminal is called.
        label: String,
        view: std::sync::Arc<codepuppy_contracts::terminal::TerminalView>,
        /// What the input method composes and has not written.
        preedit: Option<String>,
        /// Whether it has the keyboard.
        has_focus: bool,
        foot: TerminalFoot,
    },
    /// The place of a view the operating system draws: as wide as there is room, and empty here. Where the
    /// layout has it arrives as [`UiIntent::Placed`], again whenever it moved.
    NativeRegion {
        key: &'static str,
    },
    /// A [`Self::NativeRegion`] that is all there is: as high as there is room as well.
    NativePage {
        key: &'static str,
    },
    /// A component of the design system: `Button::new(..).into()`.
    Component(Component),
}

/// Bytes of a `width` by `height` RGBA8 picture; `None` for one without pixels or too large to hold.
fn rgba_bytes(width: u32, height: u32) -> Option<usize> {
    let pixels = usize::try_from(width).ok()?.checked_mul(usize::try_from(height).ok()?)?;
    pixels.checked_mul(4).filter(|bytes| *bytes > 0)
}

/// One button every entry of a [`Node::ActionList`] carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActionListButton {
    /// Last part of the button's key: `<list key>#<entry>:<part>`.
    pub part: &'static str,
    pub message: &'static str,
}

/// Which key of a node failed validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidKey {
    pub key: NodeKey,
    pub error: IdError,
}

impl Node {
    /// Stable accessibility key of this node.
    pub fn key(&self) -> &str {
        match self {
            Self::Column { key, .. }
            | Self::Heading { key, .. }
            | Self::Text { key, .. }
            | Self::Notice { key, .. }
            | Self::Alert { key, .. }
            | Self::Button { key, .. }
            | Self::Switch { key, .. }
            | Self::Listbox { key, .. }
            | Self::Textbox { key, .. }
            | Self::Row { key, .. }
            | Self::Section { key, .. }
            | Self::Tabs { key, .. }
            | Self::Badge { key, .. }
            | Self::TextInput { key, .. }
            | Self::ApprovalBanner { key, .. }
            | Self::VirtualList { key, .. }
            | Self::ActionList { key, .. }
            | Self::Code { key, .. }
            | Self::Diff { key, .. }
            | Self::RasterImage { key, .. }
            | Self::Terminal { key, .. }
            | Self::NativeRegion { key }
            | Self::NativePage { key } => key,
            Self::Sidebar(sidebar) => sidebar.key,
            Self::Component(component) => component.part().key(),
        }
    }

    /// Accessibility role of this node.
    pub fn role(&self) -> Role {
        match self {
            Self::Column { .. } => Role::Group,
            Self::Heading { .. } => Role::Heading,
            Self::Text { .. } | Self::Code { .. } => Role::Text,
            Self::Notice { .. } => Role::Status,
            Self::Alert { .. } => Role::Alert,
            Self::Button { .. } => Role::Button,
            Self::Switch { .. } => Role::Switch,
            Self::Listbox { .. } => Role::Listbox,
            Self::Textbox { .. } | Self::TextInput { .. } => Role::Textbox,
            Self::Row { .. }
            | Self::Section { .. }
            | Self::Sidebar(_)
            | Self::ApprovalBanner { .. }
            | Self::NativeRegion { .. }
            | Self::NativePage { .. } => Role::Group,
            Self::Tabs { .. } => Role::TabList,
            Self::Badge { .. } => Role::Status,
            Self::VirtualList { .. } | Self::ActionList { .. } | Self::Diff { .. } => Role::List,
            Self::RasterImage { .. } => Role::Img,
            Self::Component(component) => component.part().role(),
            Self::Terminal { .. } => Role::Terminal,
        }
    }

    /// The nodes this node contains, in order.
    pub fn children(&self) -> &[Node] {
        match self {
            Self::Column { children, .. } | Self::Row { children, .. } | Self::Section { children, .. } => children,
            Self::VirtualList { items, .. } => items,
            Self::Diff { notes, .. } => notes.as_deref().unwrap_or_default(),
            Self::Component(component) => component.part().nodes(),
            _ => &[],
        }
    }

    /// The nodes this node contains, in order, to change them.
    pub fn children_mut(&mut self) -> &mut [Node] {
        match self {
            Self::Column { children, .. } | Self::Row { children, .. } | Self::Section { children, .. } => children,
            Self::VirtualList { items, .. } => items,
            Self::Diff { notes, .. } => notes.as_deref_mut().unwrap_or_default(),
            Self::Component(component) => component.part_mut().nodes_mut(),
            _ => &mut [],
        }
    }

    /// Depth-first search by accessibility key.
    pub fn find(&self, key: &str) -> Option<&Node> {
        if self.key() == key {
            return Some(self);
        }
        if let Self::Sidebar(sidebar) = self {
            return sidebar.nodes().into_iter().find_map(|node| node.find(key));
        }
        self.children().iter().find_map(|child| child.find(key))
    }

    /// The component keyed `key`, if it is a `C`: `page.component::<Button>("settings/save")`.
    pub fn component<'a, C>(&'a self, key: &str) -> Option<&'a C>
    where
        &'a C: TryFrom<&'a Node>,
    {
        self.find(key).and_then(|node| node.try_into().ok())
    }

    /// Shows what the input method is composing after the text of the editable field keyed `field`.
    pub fn show_composition(&mut self, field: &str, composition: &str) {
        if self.key() != field {
            if let Self::Sidebar(sidebar) = self {
                return sidebar.nodes_mut().into_iter().for_each(|node| node.show_composition(field, composition));
            }
            return self.children_mut().iter_mut().for_each(|child| child.show_composition(field, composition));
        }
        match self {
            Self::Textbox { preedit, .. } | Self::Terminal { preedit, .. } => *preedit = Some(composition.to_owned()),
            // A field that shows a placeholder has no place for a composition, so it is drawn as the text box
            // it is while something is typed.
            Self::TextInput { key, label_message, value, editable: true, .. } => {
                let (key, message, value) = (*key, *label_message, std::mem::take(value));
                *self = Self::Textbox { key, message, value, preedit: Some(composition.to_owned()) };
            }
            Self::Component(component) => component.part_mut().compose(composition),
            _ => {}
        }
    }

    /// Checks every accessibility key, message key and command id in the tree, that accessibility
    /// keys are unique and that a picture has the bytes of its pixels.
    pub fn validate(&self) -> Result<(), InvalidKey> {
        let mut seen = std::collections::BTreeSet::new();
        self.validate_into(&mut seen)
    }

    fn validate_into<'a>(&'a self, seen: &mut std::collections::BTreeSet<&'a str>) -> Result<(), InvalidKey> {
        let invalid = |key: &str, error| InvalidKey { key: NodeKey::Owned(key.to_owned()), error };
        let key = self.key();
        A11yNodeKey::new(key).map_err(|error| invalid(key, error))?;
        if !seen.insert(key) {
            return Err(invalid(key, IdError::Malformed));
        }
        let check_message =
            |message: &'static str| I18nKey::new(message).map(|_| ()).map_err(|error| invalid(message, error));
        let check_command =
            |command: &'static str| CommandId::new(command).map(|_| ()).map_err(|error| invalid(command, error));
        let check_label = |label: &ChoiceLabel| label.message_key().map_or(Ok(()), check_message);
        let check_choices = |choices: &[Choice]| {
            choices.iter().try_for_each(|choice| {
                A11yNodeKey::new(choice.key).map_err(|error| invalid(choice.key, error))?;
                choice.message_key().map_or(Ok(()), check_message)
            })
        };
        let check_children = |children: &'a [Node], seen: &mut std::collections::BTreeSet<&'a str>| {
            children.iter().try_for_each(|child| child.validate_into(seen))
        };
        match self {
            Self::Column { children, .. } | Self::Row { children, .. } => check_children(children, seen),
            Self::Section { title_message, children, .. } => {
                check_message(title_message)?;
                check_children(children, seen)
            }
            Self::Heading { message, .. }
            | Self::Notice { message, .. }
            | Self::Alert { message, .. }
            | Self::Textbox { message, .. } => check_message(message),
            Self::Text { .. } | Self::Code { .. } => Ok(()),
            Self::Button { message, command, .. } | Self::Switch { message, command, .. } => {
                check_message(message)?;
                check_command(command)
            }
            Self::Listbox { message, choices, .. } => {
                check_message(message)?;
                check_choices(choices)
            }
            Self::Tabs { label_message, tabs, .. } => {
                check_message(label_message)?;
                check_choices(tabs)
            }
            Self::Badge { label, .. } => check_label(label),
            Self::Sidebar(sidebar) => {
                if !sidebar.has_keys_of_its_own() {
                    return Err(invalid(key, IdError::Malformed));
                }
                sidebar.messages().into_iter().try_for_each(check_message)?;
                sidebar.nodes().into_iter().try_for_each(|node| node.validate_into(seen))
            }
            Self::TextInput { label_message, placeholder_message, .. } => {
                check_message(label_message)?;
                check_message(placeholder_message)
            }
            Self::ApprovalBanner { allow_once_cmd, allow_always_cmd, deny_cmd, .. } => {
                check_command(allow_once_cmd)?;
                allow_always_cmd.map_or(Ok(()), check_command)?;
                check_command(deny_cmd)
            }
            Self::VirtualList { label_message, total_count, viewport_start, items, .. } => {
                check_message(label_message)?;
                // The mounted window must lie inside the list it claims to be part of.
                let end = viewport_start.checked_add(items.len());
                if end.is_none_or(|end| end > *total_count) {
                    return Err(invalid(key, IdError::Malformed));
                }
                check_children(items, seen)
            }
            Self::ActionList { label_message, buttons, .. } => {
                check_message(label_message)?;
                buttons.iter().try_for_each(|button| check_message(button.message))
            }
            Self::Diff { label_message, rows, .. } => {
                check_message(label_message)?;
                rows.iter().filter_map(DiffRow::message_key).try_for_each(check_message)?;
                check_children(self.children(), seen)
            }
            Self::RasterImage { width, height, rgba, .. } => {
                let fits = rgba_bytes(*width, *height) == Some(rgba.len());
                if fits { Ok(()) } else { Err(invalid(key, IdError::Malformed)) }
            }
            Self::NativeRegion { .. } | Self::NativePage { .. } | Self::Terminal { .. } => Ok(()),
            Self::Component(component) => {
                let mut checked = Ok(());
                component.part().facts(&mut |fact| {
                    let next = match fact {
                        Fact::Words(words) => words.and_then(ChoiceLabel::message_key).map_or(Ok(()), check_message),
                        Fact::Sends(Some(UiIntent::Command(command))) => check_command(command),
                        Fact::Sends(Some(UiIntent::Choose { listbox, .. })) => {
                            A11yNodeKey::new(listbox).map(|_| ()).map_err(|error| invalid(listbox, error))
                        }
                        Fact::Sends(
                            Some(UiIntent::Placed { .. } | UiIntent::Terminal { .. } | UiIntent::Diff { .. }) | None,
                        ) => Ok(()),
                    };
                    if checked.is_ok() {
                        checked = next;
                    }
                });
                checked?;
                check_children(self.children(), seen)
            }
        }
    }
}

/// What a key press asks a focused listbox to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListboxIntent {
    /// Move the highlight to this row (`None` when the list is empty).
    Move(Option<usize>),
    Activate,
    Dismiss,
}

/// Decodes a key press in a single-selection listbox with Rune's WAI-ARIA list policy:
/// arrows, Home/End and Page Up/Down move without wrapping, Enter activates, Escape dismisses.
pub fn listbox_key(event: &rune::KeyEvent, current: Option<usize>, len: usize, page: usize) -> Option<ListboxIntent> {
    match NavPolicy::list(false).decode(event, page)? {
        NavAction::Move { step, .. } => Some(ListboxIntent::Move(step.target(current, len, false))),
        NavAction::Activate => Some(ListboxIntent::Activate),
        NavAction::Escape => Some(ListboxIntent::Dismiss),
        NavAction::SelectAll => None,
    }
}

/// What a key press asks a focused tab list to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabsIntent {
    /// Move to and pick the enabled tab at this index.
    Move(usize),
    /// Activate the tab at this index (Enter).
    Activate(usize),
    Dismiss,
}

/// Decodes a key press in a horizontal tab list with Rune's roving-focus policy: Left/Right
/// step between enabled tabs and wrap, Home/End jump to the first and last enabled tab, Enter
/// activates and Escape dismisses. Disabled tabs are skipped.
pub fn tabs_key(event: &rune::KeyEvent, current: Option<usize>, tabs: &[Choice]) -> Option<TabsIntent> {
    let outcome = RovingFocus::horizontal().wrap(true).type_ahead_enabled(false).active(current).handle_key(
        event,
        rune::Direction::Ltr,
        0.0,
        tabs.len(),
        |_| "",
        |index| tabs.get(index).is_none_or(|tab| !tab.enabled),
    );
    match outcome {
        RovingOutcome::Moved(index) => Some(TabsIntent::Move(index)),
        RovingOutcome::Activate(index) => Some(TabsIntent::Activate(index)),
        RovingOutcome::Escape => Some(TabsIntent::Dismiss),
        RovingOutcome::Ignored => None,
    }
}

/// What Escape does while the approval bar is shown (#1478).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalEscapeOutcome {
    /// Focus was elsewhere (the bar, the timeline, a file): move it back to the composer. The
    /// request stays unanswered and the bar stays shown.
    ReturnFocusToComposer,
    /// Focus was already in the composer: collapse the bar. The request stays unanswered.
    Dismiss,
}

/// Decides Escape while the approval bar is shown. Escape never answers a request.
pub const fn handle_approval_escape(focused_in_composer: bool) -> ApprovalEscapeOutcome {
    if focused_in_composer { ApprovalEscapeOutcome::Dismiss } else { ApprovalEscapeOutcome::ReturnFocusToComposer }
}

/// CodePuppy brand design tokens shared by every page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesignTokens {
    pub body_font_size: u32,
    pub spacing_unit: u32,
    pub corner_radius: u32,
}

impl DesignTokens {
    /// Tokens for a user-chosen body font size.
    pub const fn for_font_size(body_font_size: u32) -> Self {
        Self { body_font_size, spacing_unit: 4, corner_radius: 6 }
    }
}

/// The page in the README is one that compiles.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn sample() -> Node {
        Node::Column {
            key: "sample/root",
            children: vec![
                Node::Heading { key: "sample/title", message: "sample.title" },
                Node::Button { key: "sample/go", message: "sample.go", command: "sample.go", enabled: true },
            ],
        }
    }

    #[test]
    fn nodes_are_found_by_stable_key_with_their_role() {
        let tree = sample();
        assert_eq!(tree.find("sample/go").map(Node::role), Some(Role::Button));
        assert!(tree.find("sample/missing").is_none());
        assert_eq!(tree.validate(), Ok(()));
    }

    #[test]
    fn listbox_keys_follow_the_rune_list_policy_without_wrapping() {
        let key = |key| rune::KeyEvent { key, mods: rune::Mods::NONE };
        assert_eq!(listbox_key(&key(rune::Key::Down), Some(0), 3, 10), Some(ListboxIntent::Move(Some(1))));
        assert_eq!(listbox_key(&key(rune::Key::Down), Some(2), 3, 10), Some(ListboxIntent::Move(Some(2))));
        assert_eq!(listbox_key(&key(rune::Key::End), None, 3, 10), Some(ListboxIntent::Move(Some(2))));
        assert_eq!(listbox_key(&key(rune::Key::Up), None, 0, 10), Some(ListboxIntent::Move(None)));
        assert_eq!(listbox_key(&key(rune::Key::Enter), Some(1), 3, 10), Some(ListboxIntent::Activate));
        assert_eq!(listbox_key(&key(rune::Key::Escape), Some(1), 3, 10), Some(ListboxIntent::Dismiss));
    }

    #[test]
    fn malformed_or_duplicate_keys_fail_validation() {
        let bad = Node::Text { key: "nodomain", text: String::new() };
        assert_eq!(bad.validate().unwrap_err().key, "nodomain");
        let duplicate = Node::Column {
            key: "dup/root",
            children: vec![
                Node::Text { key: "dup/a", text: String::new() },
                Node::Text { key: "dup/a", text: String::new() },
            ],
        };
        assert_eq!(duplicate.validate().unwrap_err(), InvalidKey { key: "dup/a".into(), error: IdError::Malformed });
    }
}
