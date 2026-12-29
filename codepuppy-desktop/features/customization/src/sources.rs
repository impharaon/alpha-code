//! Extensions from outside the catalog: the dialogs that add one from an address or from the list of a marketplace, and
//! what an installed one says of where it came from and of what does not run here.

use codepuppy_ui::Tone;
use codepuppy_ui::components::{
    Button, CatalogCard, Dialog, DialogSize, DirectoryRow, InlineNotice, LogoSize, MenuItem, Status, StatusMark,
    TextField,
};

use super::*;

/// The field for the address of a source, and the button that adds what is there.
pub const SOURCE_ADDRESS_KEY: &str = "customization/source-address";
pub const SOURCE_ADD_KEY: &str = "customization/source-add";
const ADD: &str = "customization.source.add";
/// What the menu of the page opens.
pub(crate) const FOLDER: &str = "customization.source.folder";
pub(crate) const ADDRESS: &str = "customization.source.address";
/// The list a press on one of a marketplace is a choice of.
const TAKE: &str = "customization/source-take";
/// How a source is written (`extension-hub.tsx`).
const EXAMPLE: &str = "https://github.com/owner/plugin-repository";

/// The key of the row of a marketplace's plugin; its button has it with `:add` after it.
pub fn source_offer_key(at: usize) -> String {
    format!("customization/source-offer/{at}")
}

/// What is added from outside the catalog ([`PageDialog::Source`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SourcesView {
    #[default]
    Nothing,
    /// The address, which the user types.
    Address {
        typed: String,
        /// Why nothing came of it.
        refused: Option<String>,
        is_busy: bool,
    },
    /// What a marketplace has.
    Market(Vec<SourceOffer>),
}

impl SourcesView {
    /// Whether there is an address to read that is not being read.
    fn can_be_added(&self) -> bool {
        matches!(self, Self::Address { typed, is_busy: false, .. } if !typed.trim().is_empty())
    }
}

/// One of the plugins a marketplace has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceOffer {
    /// The package it becomes.
    pub package: String,
    pub name: String,
    pub description: String,
    /// What kind of place it is from.
    pub from: Message,
    /// Why nothing came of it the last time.
    pub refused: Option<String>,
    pub is_busy: bool,
}

/// Where an installed package came from: what kind of place that is, and which one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub kind: Message,
    pub place: String,
}

/// Something its author gave a package that does not run here, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotRunning {
    pub name: String,
    pub reason: Message,
}

/// What of the menu of `channel` adds from outside: a file with an agent is no folder with a plugin.
pub(crate) fn menu(channel: CustomizationChannel) -> Vec<MenuItem> {
    let folder = MenuItem::new(Message::CustomizationAddFolder).press(FOLDER);
    let folder = (channel != CustomizationChannel::Agents).then_some(folder);
    folder.into_iter().chain([MenuItem::new(Message::CustomizationAddGit).press(ADDRESS)]).collect()
}

/// The row `key` of what a source has: what it is, where it is from and why nothing came of it.
fn told_of(key: &str, offer: &SourceOffer) -> DirectoryRow {
    let told = offer.refused.as_ref().unwrap_or(&offer.description);
    let row = DirectoryRow::new(key.to_owned(), offer.name.clone()).description(card::described(&told.clone().into()));
    let mut badges = vec![card::source(format!("{key}:from"), offer.from)];
    if offer.refused.is_some() {
        badges.push(StatusMark::new(format!("{key}:refused"), Status::Error).label(Message::InstallCardUnread).into());
    }
    row.lead(nodes![card::logo(key, "", &offer.name, LogoSize::Medium)]).badge(badges)
}

/// The same with the button that `adds` it.
pub(crate) fn offered(say: I18nCatalog, key: &str, offer: &SourceOffer, adds: UiIntent) -> DirectoryRow {
    let add = say.filled(Message::CustomizationInstallNamed, &offer.name);
    told_of(key, offer).actions(vec![card::add(format!("{key}:add"), add, offer.is_busy, adds)])
}

/// The row of the plugin at `at`, or that it is installed, which its page tells more of.
fn row(props: &ViewProps, at: usize, offer: &SourceOffer) -> Node {
    let key = source_offer_key(at);
    let is_it = |package: &InstalledPackage| !package.is_of_project() && package.item.id.as_str() == offer.package;
    match props.installed.iter().position(is_it).filter(|_| !offer.is_busy) {
        Some(installed) => {
            let mark = StatusMark::new(format!("{key}:installed"), Status::Success);
            let mark = mark.label(Message::CustomizationInstalled);
            told_of(&key, offer).meta(nodes![mark]).open((INSTALLED_OPEN, installed)).into()
        }
        None => offered(props.catalog_of(), &key, offer, (TAKE, at).into()).into(),
    }
}

pub(crate) fn dialog(props: &ViewProps) -> Option<Node> {
    match &props.sources {
        SourcesView::Nothing => None,
        SourcesView::Address { typed, refused, is_busy } => {
            let field = TextField::new(SOURCE_ADDRESS_KEY, Message::CustomizationGitAddress, typed.clone());
            let field = field.label_hidden().placeholder(EXAMPLE.to_owned()).error(refused.clone()).code();
            let cancel = Button::ghost("customization/source-cancel", Message::CommonCancel).press(CLOSE_DIALOG);
            let add = Button::primary(SOURCE_ADD_KEY, Message::CustomizationGitAdd).busy(*is_busy);
            let dialog = Dialog::new("customization/source", Message::CustomizationAddGit)
                .description(Message::CustomizationGitHint)
                .close(CLOSE_DIALOG)
                .children(nodes![field.enabled(!is_busy).submit(ADD)])
                .footer(nodes![cancel, add.enabled(props.sources.can_be_added()).press(ADD)]);
            Some(dialog.into())
        }
        SourcesView::Market(offers) => {
            let rows = offers.iter().enumerate().map(|(at, offer)| row(props, at, offer)).collect();
            let list = CatalogCard::new("customization/market-list", Message::CustomizationMarket, rows).one_column();
            let dialog = Dialog::new("customization/market", Message::CustomizationMarket).size(DialogSize::Large);
            Some(dialog.close(CLOSE_DIALOG).children(nodes![list]).into())
        }
    }
}

/// What a press on one of the dialogs asks for.
pub(crate) fn intent_action(props: &ViewProps, intent: UiIntent) -> Option<FeatureAction> {
    match (intent, &props.sources) {
        (UiIntent::Command(ADD), sources) => sources.can_be_added().then_some(FeatureAction::AddFromAddress),
        (UiIntent::Choose { listbox: TAKE, index }, SourcesView::Market(offers)) => {
            offers.get(index).filter(|offer| !offer.is_busy).map(|_| FeatureAction::AddFromMarket(index))
        }
        _ => None,
    }
}

/// What the list says under the name of an installed package: what of it does not run and how its language services do,
/// or else what it is about; and where it came from, by which two that are called the same are told apart.
pub(crate) fn told(props: &ViewProps, package: &InstalledPackage) -> String {
    let say = props.catalog_of();
    let not_running = package.not_running.iter().map(|part| format!("{} · {}", part.name, say.text(part.reason)));
    let lines: Vec<String> = not_running.chain(package.services.clone()).collect();
    let and = if props.locale == Locale::ZhCn { "；" } else { "; " };
    let about = if lines.is_empty() { package.about.description.clone() } else { lines.join(and) };
    let is_from_elsewhere = !package.is_from_catalog && package.origin.kind != Message::NavCustomization;
    let from = is_from_elsewhere.then(|| say.text(package.origin.kind).to_owned());
    let told = [Some(about), from].into_iter().flatten().filter(|words| !words.trim().is_empty());
    told.collect::<Vec<_>>().join(" · ")
}

/// Where an installed package came from, for its page; one from the catalog says too where that has it from.
pub(crate) fn origins(props: &ViewProps, package: &InstalledPackage) -> Vec<(&'static str, String)> {
    let say = props.catalog_of();
    let Origin { kind, place } = &package.origin;
    let origin = [say.text(*kind), place].into_iter().filter(|words| !words.is_empty()).collect::<Vec<_>>().join(" ");
    let catalog = say.text(Message::NavCustomization).to_owned();
    if !package.is_from_catalog {
        return vec![("source", origin)];
    }
    let upstream = (*kind != Message::NavCustomization).then_some(("upstream", origin));
    [("source", catalog)].into_iter().chain(upstream).collect()
}

/// What of an installed package does not run here, each with its reason, for its page.
pub(crate) fn not_running(props: &ViewProps, package: &InstalledPackage) -> Vec<Node> {
    let say = props.catalog_of();
    let notice = |(at, part): (usize, &NotRunning)| {
        let words = say.filled(Message::CustomizationNotRunning, say.text(part.reason));
        let words = format!("{} {words}", part.name);
        InlineNotice::new(format!("customization/detail-not-running{at}"), Tone::Warning, words).into()
    };
    package.not_running.iter().enumerate().map(notice).collect()
}
