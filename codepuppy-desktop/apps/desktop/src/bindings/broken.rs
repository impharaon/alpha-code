//! What stands in the place of a page that failed: the words of the released client
//! (`renderer/codepuppy-ui/surface-boundary.tsx`), and the page can be drawn again right there. When what was written
//! down of the failure did not reach the disk it says so and offers to save that again, in the words of
//! `renderer/codepuppy-ui/RecoverySurface.tsx`.

use codepuppy_platform::system::log_files::RecordStanding;
use codepuppy_ui::components::{Button, ButtonLook, EmptyState, InlineNotice, Justify, Stack, Text, TextSize};
use codepuppy_ui::theme::Tone;
use codepuppy_ui::{IconName, Message, Node, UiIntent, nodes};

pub const BROKEN_KEY: &str = "app/broken";
pub const RELOAD_KEY: &str = "app/broken:reload";
pub const HOME_KEY: &str = "app/broken:home";
pub const SAVE_KEY: &str = "app/broken:save";
/// Beside a page.
pub const RAIL_KEY: &str = "app/rail-broken";
pub const RELOAD_RAIL_KEY: &str = "app/rail-broken:reload";
pub const SAVE_RAIL_KEY: &str = "app/rail-broken:save";

/// What the buttons send.
pub const RELOAD: &str = "app.broken.reload";
pub const HOME: &str = "app.broken.home";
pub const SAVE: &str = "app.broken.save";

/// A page of whose failure `record` tells what became of what was written down.
pub fn page(record: RecordStanding) -> Node {
    let home = Button::new(HOME_KEY, Message::ShellGoneHome).press(HOME);
    broken(BROKEN_KEY, nodes![home, reload(RELOAD_KEY, record)], SAVE_KEY, record)
}

/// The rail, which is no page anybody could be sent home from.
pub fn rail(record: RecordStanding) -> Node {
    broken(RAIL_KEY, nodes![reload(RELOAD_RAIL_KEY, record)], SAVE_RAIL_KEY, record)
}

fn reload(key: &'static str, record: RecordStanding) -> Button {
    // A record that is missing goes first, as it does there.
    let look = if record.is_missing() { ButtonLook::Secondary } else { ButtonLook::Primary };
    Button::new(key, Message::ShellBrokenReload).look(look).icon(IconName::Refresh).press(RELOAD)
}

fn broken(key: &'static str, actions: Vec<Node>, save: &'static str, record: RecordStanding) -> Node {
    let (title, detail) = if record.is_missing() {
        (Message::RecoveryRecordTitle, Message::RecoveryRecordSummary)
    } else {
        (Message::ShellBrokenTitle, Message::ShellBrokenDetail)
    };
    let failed = EmptyState::new(key, title).icon(IconName::CircleAlert).description(detail).actions(actions);
    let said = if record.is_missing() {
        missing(format!("{key}:record"), save, record)
    } else if record.is_given_again {
        InlineNotice::new(format!("{key}:record"), Tone::Success, Message::RecoveryCompleted)
    } else {
        return failed.into();
    };
    let said =
        Stack::row(format!("{key}:said")).one_line().justify(Justify::Center).padding([0, 24, 24, 24]).child(said);
    Stack::column(format!("{key}:with-record")).gap(0).children(nodes![failed, said]).into()
}

/// The record of the failure is not where it belongs, and can be saved again.
fn missing(key: String, save: &'static str, record: RecordStanding) -> InlineNotice {
    let is_on_its_way = record.kept.is_none();
    let status = match record.is_given_again {
        true if is_on_its_way => Some(Message::RecoveryRunning),
        true => Some(Message::RecoveryRetryable),
        false => None,
    };
    let status = status.map(|status| Text::new(format!("{key}-status"), status).size(TextSize::Small).secondary());
    let save = Button::primary(save, Message::RecoveryRecordSave).busy(is_on_its_way);
    InlineNotice::new(key, Tone::Warning, Message::RecoveryRecordDetail)
        .title(Message::RecoveryRecordCard)
        .children(status.into_iter().map(Node::from).collect())
        .actions(nodes![save.press(SAVE)])
}

/// Whether `intent` is a press on one of them.
pub fn is_of(intent: &UiIntent) -> bool {
    matches!(intent, UiIntent::Command(RELOAD | HOME | SAVE))
}
