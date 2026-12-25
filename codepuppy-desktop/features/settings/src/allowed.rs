//! What the user allowed for good, and the sites the assistant may connect to: tables with a button in every
//! row that takes it back (`settings-tools.tsx` and `settings-network-egress.tsx` of the released client).

use codepuppy_ui::components::{
    Badge, BadgeLook, Button, DataCell, DataColumn, DataTable, Ink, InlineNotice, SettingGroup, Text, TextSize,
};
use codepuppy_ui::{ChoiceLabel, Message, Node, Tone, UiIntent, nodes};

use crate::full::SavedRuleView;

/// The action of the rule that opens a folder outside the project.
const FOLDER_RULE: &str = "external_directory";
/// What a rule allows, by the number of its row.
pub const ALLOWED_CONTENT: &str = "settings/allowed-content";
/// The buttons that take a rule back.
pub const ALLOWED: &str = "settings/allowed-remove";
/// The buttons that take a site back, by the number of its row.
pub const SITES: &str = "settings/site-remove";
/// Takes the site back that is not yet for good.
pub(crate) const RETRY_SITE: &str = "settings.sites.retry";

/// A moment as the user reads it, and what sorts it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moment {
    pub words: String,
    pub millis: i64,
}

impl Moment {
    fn cell(&self) -> DataCell {
        DataCell::new(self.words.clone()).sort_by(self.millis)
    }
}

/// One call the user allowed for good.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AllowedRule {
    pub rule: SavedRuleView,
    /// A folder, a command or something else.
    pub kind: Message,
    pub content: String,
    /// Where it holds.
    pub scope: ChoiceLabel,
    pub added: Moment,
    /// It is being taken back.
    pub is_going: bool,
}

/// What the user allowed for good where the window works, for the account that is signed in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AllowedView {
    pub rules: Vec<AllowedRule>,
    /// They cannot be read. None of them counts then.
    pub is_unread: bool,
    /// One could not be taken back, for this reason.
    pub failed: Option<(SavedRuleView, Message)>,
}

/// How long a site is allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SiteTerm {
    Always,
    /// Until the engine that runs ends.
    ThisRun,
}

/// One site the user allowed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SiteRow {
    /// Names what is taken back, in the words of whoever keeps the sites.
    pub id: String,
    pub site: String,
    /// It is allowed with every name below it.
    pub is_domain: bool,
    /// It is allowed also where it leads into the local network.
    pub in_local_network: bool,
    pub term: SiteTerm,
    pub allowed: Moment,
    pub is_going: bool,
}

/// One destination chats were let through to without asking, by the tier they are in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassRow {
    pub site: String,
    pub count: usize,
    pub first: Moment,
    pub last: Moment,
}

/// The sites of the network, for every project alike.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SitesView {
    pub sites: Vec<SiteRow>,
    pub passes: Vec<PassRow>,
    /// The [`SiteRow::id`] of one that is taken back, but not for good: that could not be written.
    pub failed: Option<String>,
    /// What is kept of them could not be read or written.
    pub is_unsaved: bool,
}

/// A table of the page with its name and how many rows it has over it.
fn table(key: &'static str, title: Message, count: Option<usize>, columns: Vec<DataColumn>) -> DataTable {
    let mut name = nodes![Text::new(format!("{key}:title"), title).size(TextSize::Small)];
    if let Some(count) = count {
        let count = Text::new(format!("{key}:count"), count.to_string()).size(TextSize::Small).muted().digits();
        name.push(count.into());
    }
    DataTable::new(key, title, columns).dense().title(name)
}

/// The button of the row at `at` of `list`.
fn remove(list: &'static str, at: usize, is_going: bool) -> DataCell {
    let button = Button::ghost(format!("{list}#{at}"), Message::SettingsAllowedRemove).xs().busy(is_going);
    DataCell::nodes(nodes![button.press(UiIntent::Choose { listbox: list, index: at })])
}

/// Says in `words` that something could not be taken back, with the button that does `again`.
fn failed(key: &'static str, words: Message, again: Option<UiIntent>) -> Node {
    let retry = |again| Button::new(format!("{key}:retry"), Message::CommonRetry).sm().press(again).into();
    InlineNotice::new(key, Tone::Danger, words).actions(again.map(retry).into_iter().collect()).into()
}

pub(crate) fn rules(view: &AllowedView) -> Node {
    let mut parts = Vec::new();
    if view.is_unread {
        let words = Message::SettingsAllowedUnread;
        parts.push(InlineNotice::new("settings/allowed-unread", Tone::Warning, words).into());
    }
    if let Some((gone, why)) = &view.failed {
        let at = view.rules.iter().position(|row| row.rule == *gone);
        let again = at.map(|index| UiIntent::Choose { listbox: ALLOWED, index });
        parts.push(failed("settings/allowed-failed", *why, again));
    }
    let columns = vec![
        DataColumn::new(Message::SettingsAllowedKind).muted(),
        DataColumn::new(Message::SettingsAllowedContent),
        DataColumn::new(Message::SettingsAllowedScope),
        DataColumn::new(Message::SettingsAllowedAdded).sortable().muted().digits(),
        DataColumn::new(String::new()).end(),
    ];
    let shown = table("settings/allowed", Message::SettingsAllowedTitle, Some(view.rules.len()), columns);
    let shown = view.rules.iter().enumerate().fold(shown, |shown, (at, row)| {
        let content = Text::new(format!("{ALLOWED_CONTENT}#{at}"), row.content.clone());
        shown.row([
            DataCell::new(row.kind),
            DataCell::nodes(nodes![content.size(TextSize::Small).code().one_line()]),
            DataCell::new(row.scope.clone()),
            row.added.cell(),
            remove(ALLOWED, at, row.is_going),
        ])
    });
    // The fence of the engine that runs still has the folder.
    let has_folder = view.rules.iter().any(|row| row.rule.action == FOLDER_RULE);
    parts.push(shown.footer(has_folder.then_some(Message::SettingsFolderRuleHint)).into());
    SettingGroup::new("settings/allowed-section", None::<Message>).bare().children(parts).into()
}

pub(crate) fn sites(view: &SitesView) -> Node {
    let mut parts = Vec::new();
    if view.failed.is_some() {
        let words = Message::SettingsNetworkNotRevoked;
        parts.push(failed("settings/sites-failed", words, Some(UiIntent::Command(RETRY_SITE))));
    }
    if view.is_unsaved {
        let words = Message::SettingsNetworkNotStored;
        parts.push(InlineNotice::new("settings/sites-unsaved", Tone::Warning, words).into());
    }
    let place = |key: String, site: &str| {
        DataCell::nodes(nodes![Text::new(key, site.to_owned()).size(TextSize::Small).code().one_line()])
    };
    let columns = vec![
        DataColumn::new(Message::SettingsNetworkSite),
        DataColumn::new(Message::SettingsNetworkState),
        DataColumn::new(Message::SettingsNetworkTime).sortable().muted().digits(),
        DataColumn::new(String::new()).end(),
    ];
    let shown = table("settings/sites", Message::SettingsNetworkSites, Some(view.sites.len()), columns);
    let shown = view.sites.iter().enumerate().fold(shown, |shown, (at, row)| {
        let (words, look) = match row.term {
            SiteTerm::Always => (Message::SettingsNetworkAlways, BadgeLook::Tone(Tone::Success)),
            SiteTerm::ThisRun => (Message::SettingsNetworkThisRun, BadgeLook::Outline),
        };
        let key = format!("settings/site#{at}");
        let below = row.is_domain.then_some(("settings/site-below", Message::SettingsNetworkSubdomains));
        let local = row.in_local_network.then_some(("settings/site-local", Message::SettingsNetworkLocal));
        let site = if below.is_none() && local.is_none() {
            place(key, &row.site)
        } else {
            let more = below.into_iter().chain(local);
            let more =
                more.map(|(key, words)| Text::new(format!("{key}#{at}"), words).ink(Ink::Muted).one_line().into());
            DataCell::nodes(nodes![Text::new(key, row.site.clone()).one_line()].into_iter().chain(more).collect())
        };
        shown.row([
            site,
            DataCell::nodes(nodes![Badge::new(format!("settings/site-term#{at}"), words).look(look)]),
            row.allowed.cell(),
            remove(SITES, at, row.is_going),
        ])
    });
    parts.push(shown.into());
    if !view.passes.is_empty() {
        let columns = vec![
            DataColumn::new(Message::SettingsNetworkSite),
            DataColumn::new(Message::SettingsNetworkPassCount).end().sortable(),
            DataColumn::new(Message::SettingsNetworkFirstPass).sortable().muted().digits(),
            DataColumn::new(Message::SettingsNetworkLastPass).sortable().muted().digits(),
        ];
        let shown = table("settings/passes", Message::SettingsNetworkPasses, None, columns);
        let shown = view.passes.iter().enumerate().fold(shown, |shown, (at, row)| {
            let count = i64::try_from(row.count).unwrap_or(i64::MAX);
            shown.row([
                place(format!("settings/pass#{at}"), &row.site),
                DataCell::new(row.count.to_string()).sort_by(count),
                row.first.cell(),
                row.last.cell(),
            ])
        });
        parts.push(shown.into());
    }
    SettingGroup::new("settings/sites-section", None::<Message>).bare().children(parts).into()
}

/// The rule the button at `at` takes back, when it is on the page and not on its way already.
pub(crate) fn rule_at(view: &AllowedView, at: usize) -> Option<&SavedRuleView> {
    view.rules.get(at).filter(|row| !row.is_going).map(|row| &row.rule)
}

/// The site the button at `at` takes back.
pub(crate) fn site_at(view: &SitesView, at: usize) -> Option<&str> {
    view.sites.get(at).filter(|row| !row.is_going).map(|row| row.id.as_str())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
