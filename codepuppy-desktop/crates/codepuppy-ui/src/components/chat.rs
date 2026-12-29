//! The chat: its page and the first one (`ChatPage`), what stands in it (`QuestionBubble`, `TurnSteps`,
//! `ExtensionCard`, `AnswerFoot`), what a message is written in (`ComposerSurface`, `ComposerTray`, `AttachmentChip`,
//! `QueuedInputsBar`), what is chosen for it there and what waits over it (`QuestionCard`, `DockLine`).
//!
//! The measures and colours are those of `packages/ui-mac/src/renderer/codepuppy-ui/codepuppy-composer.css`,
//! `composer-shell.css`, `home.css`, `attachment-cards.css`, `session-timeline/session-timeline.css`,
//! `session-timeline/cards/cards.css` and `session-workspace/session-workspace.css`.

mod attachments;
mod choices;
mod composer;
mod dock;
mod extension;
mod messages;
mod offers;
mod page;
mod picture;
mod queue;
mod results;
mod steps;

pub use attachments::{AttachedPicture, AttachmentChip, AttachmentState, PicturePlace, PictureRoute};
pub use choices::{ChoiceEntry, ChoiceMark, ChoiceMenu, ChoiceRow, ComposerPanel, PanelNotice, PanelSide};
pub use composer::{
    ComposerChip, ComposerFold, ComposerIcon, ComposerNotice, ComposerSurface, ComposerTray, NoticeLook, SendButton,
    SendState, TierLook,
};
pub use dock::{DockLine, OptionPills, QuestionCard, QuestionPart, TaskList};
pub use extension::ExtensionCard;
pub use messages::{
    AnswerFoot, CallLook, CompactionNote, ModeDot, ProducedFile, QuestionBubble, QuestionCall, TurnEnd, TurnNotice,
};
pub use offers::{OfferGroup, OfferIcon, OfferList, OfferLook, OfferRow, offer_row_key};
pub(super) use page::ChatScroll;
pub use page::{ChatNotice, ChatPage};
pub use picture::{PictureCard, PictureSign, PictureTray};
pub use queue::{QueuedInput, QueuedInputsBar, queued_menu_key};
pub use steps::{StepDetail, StepIcon, StepsNow, TurnStep, TurnStepState, TurnSteps};
