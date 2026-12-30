//! The components of the design system, by its names, with its values and states
//! (`packages/ui-mac/src/renderer/design-system`). Each is inert data a page puts in its [`Node`] tree
//! (`Button::new(..).into()`, [`nodes!`](crate::nodes)); drawing it is this crate's alone.
//!
//! What a page gives and gets is the same for all of them:
//!
//! - a **key** (`domain/control`), a `&'static str` or, for one of many, a `String`;
//! - **words** ([`ChoiceLabel`]): a [`Message`], or a `String` that is shown as is;
//! - a **press** ([`UiIntent`]): a [`Command`], the id of a command of the page, or `(list, index)`;
//! - a control over a **choice** (tabs, select, radio …) is made with the static key of its list and
//!   reports [`UiIntent::Choose`] with that key and the index.
//!
//! The README of the crate lists them with a line of use each.

use std::borrow::Cow;

use rune::El;

use crate::commands::Command;
use crate::i18n::Message;
use crate::render::UiIntent;
use crate::{ChoiceLabel, Node, Role};

/// Builder methods: each takes the component and gives it back with one field set.
macro_rules! with {
    ($($(#[$doc:meta])* fn $name:ident($($arg:ident: $ty:ty),*) => $field:ident = $value:expr;)+) => {
        $(
            $(#[$doc])*
            #[must_use]
            pub fn $name(mut self $(, $arg: $ty)*) -> Self {
                self.$field = $value;
                self
            }
        )+
    };
}

/// Whether a control can be used now, and why not, on a component with the field `gate`.
macro_rules! gated {
    () => {
        /// Whether it can be used now.
        #[must_use]
        pub fn enabled(mut self, enabled: bool) -> Self {
            self.gate.is_enabled = enabled;
            self
        }

        /// Why it cannot be used now: a lock before it, and the reason as its tooltip. Without a reason
        /// (`None`) it can.
        #[must_use]
        pub fn blocked(mut self, reason: impl Into<$crate::components::OptionalLabel>) -> Self {
            self.gate.reason = reason.into().0;
            self
        }

        /// Whether a press on it does something.
        pub fn is_usable(&self) -> bool {
            self.gate.is_usable()
        }
    };
}

/// The builder methods of a component with more than one place for nodes of the page, on the field `places`.
macro_rules! places {
    ($($(#[$doc:meta])* fn $name:ident => $at:literal;)+) => {
        $(
            $(#[$doc])*
            #[must_use]
            pub fn $name(mut self, nodes: Vec<$crate::Node>) -> Self {
                self.places.put($at, nodes);
                self
            }
        )+
    };
}

pub(crate) mod clock;
pub(crate) mod draw;
pub mod drawings;
pub(crate) mod keys;
pub(crate) mod memory;

mod approval;
mod avatar;
mod badge;
mod button;
mod catalog;
mod changes;
mod chart;
mod chat;
mod code;
mod comment;
mod data;
mod dialog;
mod field;
mod form;
mod guide;
mod item;
mod layout;
mod markdown;
mod menu;
mod notice;
mod page;
mod palette;
mod popup;
mod preview;
mod process;
mod range;
mod select;
mod settings;
mod status;
mod tabbed;
mod table;
mod tabs;
mod toast;
mod toggle;
mod tree;

pub use approval::{ApprovalDecision, ApprovalDockCard, ApprovalProvenance, ApprovalTarget, Decision, Pending};
pub use avatar::Avatar;
pub use badge::{Badge, BadgeLook, Risk, RiskTag};
pub use button::{Button, ButtonLook, IconButton, Pressable, Size};
pub use catalog::{
    CatalogCard, DirectoryRow, EntityDetailHeader, KeyValueCard, KeyValueList, KeyValues, Rows, open_key,
};
pub use changes::{ChangesHead, all_files_key};
pub use chart::{BarChart, BarSeries, Sparkline};
use chat::ChatScroll;
pub use chat::{
    AnswerFoot, AttachedPicture, AttachmentChip, AttachmentState, CallLook, ChatNotice, ChatPage, ChoiceEntry,
    ChoiceMark, ChoiceMenu, ChoiceRow, CompactionNote, ComposerChip, ComposerFold, ComposerIcon, ComposerNotice,
    ComposerPanel, ComposerSurface, ComposerTray, DockLine, ExtensionCard, ModeDot, NoticeLook, OfferGroup, OfferIcon,
    OfferList, OfferLook, OfferRow, OptionPills, PanelNotice, PanelSide, PictureCard, PicturePlace, PictureRoute,
    PictureSign, PictureTray, ProducedFile, QuestionBubble, QuestionCall, QuestionCard, QuestionPart, QueuedInput,
    QueuedInputsBar, SendButton, SendState, StepDetail, StepIcon, StepsNow, TaskList, TierLook, TurnEnd, TurnNotice,
    TurnStep, TurnStepState, TurnSteps, offer_row_key, queued_menu_key,
};
pub use code::CodeView;
pub use comment::{CommentCard, LineComment};
pub use data::{JsonRow, JsonView, JsonWords, TableView, json_row_key};
pub use dialog::{AlertDialog, ConsentDialog, ConsentItem, Dialog, DialogSize, PictureDialog, Sheet};
pub use draw::{Mark, Picture, overlay_layer};
pub use field::{InlineEdit, SearchField, TextArea, TextField, clear_key};
pub use form::{Fieldset, Form, FormField};
pub use guide::{Guide, GuideStep, GuideStepState, guide_card_key, guide_step_key};
pub use item::{Chosen, Item, ListKey};
pub use keys::{KeyHints, ShortcutField, shortcut_word};
pub use layout::{Align, Divider, Glyph, Ink, Justify, LogoSize, Spacer, Stack, Text, TextSize, Weight};
pub use markdown::{Markdown, MarkdownFile, markdown_block, markdown_link, markdown_pictures, markdown_table};
pub use menu::{ContextMenu, Menu, MenuEntry, MenuItem, menu_item_key};
pub use notice::{Banner, EmptyState, FilterBar, FilterChip, InlineNotice, Phase, async_boundary};
pub use page::{Breadcrumb, Crumb, PageScaffold};
pub use palette::rank::{PaletteGroup, PaletteItem, moved, ranked};
pub use palette::{CommandPalette, PaletteSends, PaletteState, palette_row_key};
pub use popup::{Place, Popover, Tooltip, Trigger, popup_key};
pub use preview::{
    FileAction, PreviewCard, PreviewFrame, PreviewLoading, PreviewPicture, RailEmpty, RailPage, cancel_key, file_menu,
};
pub use process::{CollapsibleGroup, ProcessStep, StepProcessRow, StepState, fold_key};
pub use range::{NumberStepper, Slider};
pub use select::Select;
pub use settings::{SaveStatus, SettingGroup, SettingGroupBody, SettingRow};
pub use status::{
    ChatStatus, Figure, Loader, Meter, MeterLook, MeterPart, Skeleton, StackedMeter, Status, StatusLook, StatusMark,
    UploadRing,
};
pub use tabbed::{TabbedPage, TerminalTabs, panel_key};
pub use table::{DataCell, DataColumn, DataTable, SortBy};
pub use tabs::{Segmented, Tabs, close_key};
pub use toast::{Toast, ToastLook, Toasts};
pub use toggle::{Checkbox, Checked, RadioGroup, RadioLook, Switch};
pub use tree::{Tree, TreeRow, tree_row_key};

pub(crate) use changes::diff_rows;
pub(crate) use draw::{Draw, Host, measured};
pub(crate) use field::field_frame;
pub(crate) use memory::Memory;
pub(crate) use select::listbox_option;
pub(crate) use tabbed::run_dot;

/// The key of a component: written in the page, or put together for one of many.
pub type NodeKey = Cow<'static, str>;

impl From<Message> for ChoiceLabel {
    fn from(message: Message) -> ChoiceLabel {
        ChoiceLabel::Message(message.key())
    }
}

impl From<String> for ChoiceLabel {
    fn from(text: String) -> ChoiceLabel {
        ChoiceLabel::Text(text)
    }
}

/// Words that may be missing: a [`Message`], a `String`, a [`ChoiceLabel`], or an `Option` of one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OptionalLabel(pub(crate) Option<ChoiceLabel>);

macro_rules! optional_labels {
    ($($words:ty),+) => {
        $(
            impl From<$words> for OptionalLabel {
                fn from(words: $words) -> OptionalLabel {
                    OptionalLabel(Some(words.into()))
                }
            }

            impl From<Option<$words>> for OptionalLabel {
                fn from(words: Option<$words>) -> OptionalLabel {
                    OptionalLabel(words.map(Into::into))
                }
            }
        )+
    };
}
optional_labels!(Message, String, ChoiceLabel);

impl From<Command> for UiIntent {
    fn from(command: Command) -> UiIntent {
        UiIntent::Command(command.id_str())
    }
}

impl From<&'static str> for UiIntent {
    /// The command with this id.
    fn from(command: &'static str) -> UiIntent {
        UiIntent::Command(command)
    }
}

impl From<(&'static str, usize)> for UiIntent {
    /// The choice at an index of a list.
    fn from((listbox, index): (&'static str, usize)) -> UiIntent {
        UiIntent::Choose { listbox, index }
    }
}

/// Whether a control can be used, and if not, why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Gate {
    pub is_enabled: bool,
    pub reason: Option<ChoiceLabel>,
}

impl Default for Gate {
    fn default() -> Gate {
        Gate { is_enabled: true, reason: None }
    }
}

impl Gate {
    pub fn is_usable(&self) -> bool {
        self.is_enabled && self.reason.is_none()
    }

    pub fn facts(&self, tell: &mut dyn FnMut(Fact<'_>)) {
        tell(Fact::Words(self.reason.as_ref()));
    }
}

/// Something a component says of itself that a check of the whole tree looks at.
pub(crate) enum Fact<'a> {
    /// The words are shown.
    Words(Option<&'a ChoiceLabel>),
    /// A press sends this.
    Sends(Option<UiIntent>),
}

/// How wide a component is among others.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Width {
    /// As wide as what it says, also in a column.
    Own,
    /// As wide as the column; in a row as wide as it needs.
    Full,
    /// As wide as the column; in a row it takes the width its neighbours leave, as a text field does.
    Rest,
}

/// The places of a component that has more than one for nodes of the page, one [`Stack`] each, so that a walk
/// over the page finds them all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Places<const N: usize>([Node; N]);

impl<const N: usize> Places<N> {
    pub(crate) fn new(key: &str) -> Places<N> {
        Places(std::array::from_fn(|at| Stack::column(format!("{key}:place{at}")).into()))
    }

    pub(crate) fn put(&mut self, at: usize, nodes: Vec<Node>) {
        let key = self.0[at].key().to_owned();
        self.0[at] = Stack::column(key).children(nodes).into();
    }

    /// The nodes of the place `at`.
    pub fn at(&self, at: usize) -> &[Node] {
        self.0[at].children()
    }
}

/// What every component can do.
pub(crate) trait Part {
    fn key(&self) -> &str;

    fn role(&self) -> Role;

    /// The nodes of the page inside it.
    fn nodes(&self) -> &[Node] {
        &[]
    }

    fn nodes_mut(&mut self) -> &mut [Node] {
        &mut []
    }

    /// Shows the input method's open composition, if text is typed in it.
    fn compose(&mut self, _text: &str) {}

    /// Tells its words and what its presses send.
    fn facts(&self, _tell: &mut dyn FnMut(Fact<'_>)) {}

    fn width(&self) -> Width {
        Width::Full
    }

    fn draw(&self, draw: &Draw<'_>) -> El;
}

macro_rules! components {
    ($($name:ident),+ $(,)?) => {
        /// A component in the tree of a page. A page makes the component itself and turns it into a
        /// [`Node`]; [`Node::component`] gets it back.
        #[derive(Clone, Debug, PartialEq, Eq)]
        pub enum Component {
            $($name(Box<$name>)),+
        }

        impl Component {
            pub(crate) fn part(&self) -> &dyn Part {
                match self {
                    $(Self::$name(part) => part.as_ref()),+
                }
            }

            pub(crate) fn part_mut(&mut self) -> &mut dyn Part {
                match self {
                    $(Self::$name(part) => part.as_mut()),+
                }
            }
        }

        $(
            impl From<$name> for Node {
                fn from(part: $name) -> Node {
                    Node::Component(Component::$name(Box::new(part)))
                }
            }

            impl<'a> TryFrom<&'a Node> for &'a $name {
                type Error = OtherNode;

                fn try_from(node: &'a Node) -> Result<&'a $name, OtherNode> {
                    match node {
                        Node::Component(Component::$name(part)) => Ok(part),
                        _ => Err(OtherNode),
                    }
                }
            }
        )+
    };
}

/// A node that is not the component it was taken for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OtherNode;

components! {
    AlertDialog, AnswerFoot, ApprovalDockCard, ApprovalProvenance, ApprovalTarget, AttachedPicture, AttachmentChip,
    Avatar, Badge,
    Banner, BarChart, Breadcrumb, Button, CatalogCard, ChangesHead, ChatNotice, ChatPage, ChatStatus, Checkbox,
    ChoiceMenu, CodeView, CollapsibleGroup, CommandPalette, CommentCard, CompactionNote, ComposerChip, ComposerFold,
    ComposerNotice, ComposerPanel, ComposerSurface, ComposerTray, ConsentDialog, ContextMenu, DataTable, Dialog,
    DirectoryRow, Divider, DockLine, EmptyState, EntityDetailHeader, ExtensionCard, Fieldset, Figure, FilterBar, FilterChip, Form, FormField, Glyph, Guide, IconButton, InlineEdit, InlineNotice, JsonView, KeyHints, KeyValueCard, KeyValueList, LineComment, Loader, Markdown, Menu, Meter, NumberStepper, OfferList, OptionPills, PageScaffold, PanelNotice, PictureCard, PictureDialog, Popover, Pressable, PreviewCard,
    PreviewFrame, PreviewLoading, PreviewPicture, ProducedFile, QuestionBubble, QuestionCard, QuestionPart,
    QueuedInputsBar, RadioGroup, RailEmpty, RiskTag, SearchField, Segmented, Select, SendButton, SettingGroup,
    SettingRow, Sheet, ShortcutField, Skeleton, Slider, Spacer, Sparkline, Stack, StackedMeter, StatusMark,
    StepProcessRow, Switch, TabbedPage, TableView, Tabs, TaskList, TerminalTabs, Text, TextArea, TextField, Toasts, Tooltip,
    Tree, TurnNotice, TurnStep, TurnSteps, UploadRing,
}

/// Nodes of a page from components and nodes alike: `nodes![Text::new(..), Button::new(..)]`.
#[macro_export]
macro_rules! nodes {
    ($($node:expr),* $(,)?) => {
        vec![$($crate::Node::from($node)),*]
    };
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
