//! The cards of the list: an installed package, a part of one, a package of the catalog, a cloud task.

use codepuppy_contracts::entities::PackageId;
use codepuppy_ui::IconName;
use codepuppy_ui::components::{
    Badge, BadgeLook, Button, ButtonLook, DirectoryRow, Glyph, IconButton, LogoSize, Mark, Menu, MenuItem, Status,
    StatusMark,
};

use super::*;

/// The key of the card of an installed package. The buttons on it have it with `:update`, `:menu` and the like
/// after it.
pub fn installed_key(item: &ItemRef) -> String {
    let scope = if matches!(item.scope, InstallScope::Global) { "all" } else { "project" };
    format!("customization/installed/{scope}/{}", item.id.as_str())
}

/// The key of the card of a package of the catalog; its button has it with `:install` after it.
pub fn offer_key(package: &PackageId) -> String {
    format!("customization/offer/{}", package.as_str())
}

/// The key of the card of the part `part` of an installed package.
pub fn part_key(item: &ItemRef, part: &str) -> String {
    format!("{}/{part}", installed_key(item))
}

/// The picture of a package: a line icon where the released client draws one, or the first letter of its name.
fn package_mark(id: &str, name: &str) -> Mark {
    let bare = id.split_once(':').map_or(id, |(_, bare)| bare);
    let line = match bare {
        "filesystem" => IconName::Folder,
        "playwright" => IconName::Window,
        "markitdown" => IconName::FileSearch,
        "chrome-devtools" => IconName::Bug,
        "git" => IconName::GitBranch,
        "dbhub-readonly" => IconName::Database,
        "codepuppy-first" => IconName::Package,
        _ => return Mark::Letters(name.to_owned()),
    };
    Mark::Icon(line)
}

/// The picture of a part on its own page and on that of its package.
pub(crate) const fn page_icon(kind: PartKind) -> IconName {
    match kind {
        PartKind::Skill => IconName::Book,
        kind => kind_icon(kind),
    }
}

pub(crate) const fn kind_icon(kind: PartKind) -> IconName {
    match kind {
        PartKind::Connector => IconName::Plug,
        PartKind::Skill => IconName::Zap,
        PartKind::Agent => IconName::Bot,
        PartKind::Cloud => IconName::Cloud,
        PartKind::Other => IconName::Code,
    }
}

/// The sign the released client gives a cloud task, or the first letter of its name.
fn cloud_mark(part: &PartView, name: &str) -> Mark {
    Mark::Letters(String::from(match part.id.as_str() {
        "cloud:code-review" => "审",
        "cloud:research" => "研",
        "cloud:docs" => "档",
        _ => name,
    }))
}

pub(crate) fn logo(key: &str, id: &str, name: &str, size: LogoSize) -> Glyph {
    Glyph::new(format!("{key}:logo"), package_mark(id, name)).framed(size).quiet()
}

pub(crate) fn part_logo(key: &str, part: &PartView, name: &str, size: LogoSize) -> Glyph {
    let mark = if part.kind == PartKind::Cloud { cloud_mark(part, name) } else { kind_icon(part.kind).into() };
    Glyph::new(format!("{key}:logo"), mark).framed(size).quiet()
}

pub(crate) fn described(words: &ChoiceLabel) -> Option<ChoiceLabel> {
    let is_empty = matches!(words, ChoiceLabel::Text(text) if text.trim().is_empty());
    (!is_empty).then(|| words.clone())
}

/// What the released client offers in place of a problem: the button that gets the package going.
pub(crate) fn way_on(package: &InstalledPackage, key: &str, at: usize) -> Option<Node> {
    let button = |part: &str, message, list| {
        let button = Button::new(format!("{key}:{part}"), message).sm().busy(package.is_busy);
        Some(button.press((list, at)).into())
    };
    match package.status {
        RuntimeStatus::NeedsKey if package.has_options => {
            button("fill", Message::CustomizationFillKey, INSTALLED_OPTIONS)
        }
        RuntimeStatus::NeedsKey | RuntimeStatus::NeedsAuth => {
            button("authorize", Message::CustomizationAuthorize, INSTALLED_AUTHORIZE)
        }
        RuntimeStatus::Quarantined => button("reset", Message::CustomizationQuarantineReset, INSTALLED_RESET),
        _ => None,
    }
}

/// The button that brings the newer version of a package.
pub(crate) fn update_button(props: &ViewProps, package: &InstalledPackage, key: &str, at: usize) -> Option<Node> {
    let version = package.update.as_ref()?;
    let label = props.catalog_of().filled(Message::CustomizationUpdateTo, version);
    let button = Button::new(format!("{key}:update"), label).sm().busy(package.is_busy);
    Some(button.press((INSTALLED_UPDATE, at)).into())
}

/// What can be done with a package, behind 「⋯」. Its own page does not lead to itself.
pub(crate) fn package_menu(props: &ViewProps, package: &InstalledPackage, key: &str, at: usize) -> Node {
    let label = props.catalog_of().filled(Message::CustomizationManageNamed, &package.about.name);
    let mut menu = Menu::new(IconButton::new(format!("{key}:menu"), IconName::More, label).sm());
    if package.status != RuntimeStatus::Quarantined {
        let turn_on = MenuItem::new(Message::CustomizationTurnOn).on(package.status.switched_on());
        menu = menu.item(turn_on.enabled(!package.is_busy).press((INSTALLED_SWITCH, at)));
    }
    let check = MenuItem::new(Message::CustomizationCheck).enabled(!props.is_checking && !package.is_busy);
    menu = menu.item(check.press((INSTALLED_CHECK, at)));
    if props.shown == Shown::List {
        menu = menu.item(MenuItem::new(Message::CustomizationManage).press((INSTALLED_OPEN, at)));
    }
    if package.has_connector() {
        menu = menu.item(MenuItem::new(Message::CustomizationTestConnection).press((INSTALLED_TEST, at)));
    }
    let remove = MenuItem::new(Message::CustomizationRemove).danger().enabled(!package.is_busy);
    menu.separator().item(remove.press((INSTALLED_REMOVE, at))).into()
}

/// A word that says where something comes from.
pub(crate) fn source(key: String, words: impl Into<ChoiceLabel>) -> Node {
    Badge::new(key, words).look(BadgeLook::Source).into()
}

/// The label of a package that runs its own code (`SPEC-opencode-js-runtime-plugins` BR-02).
pub(crate) fn runs_code(key: &str) -> Node {
    source(format!("{key}:runs-code"), Message::CustomizationRunsCodeShort)
}

pub(crate) fn installed(props: &ViewProps, at: usize) -> Option<Node> {
    let package = props.installed.get(at)?;
    let key = installed_key(&package.item);
    let mut badges = Vec::new();
    if package.is_of_project() {
        badges.push(source(format!("{key}:scope"), Message::CustomizationScopeProject));
    }
    if package.runs_code {
        badges.push(runs_code(&key));
    }
    // One that works says nothing about it.
    let (word, status) = match package.is_checking {
        true => (Message::CustomizationCheckingOne, Status::Running),
        false => package.status.word(),
    };
    if status != Status::Success {
        badges.push(StatusMark::new(format!("{key}:status"), status).label(word).into());
    }
    if package.is_withdrawn {
        badges.push(source(format!("{key}:gone"), Message::CustomizationGoneShort));
    }
    let actions = update_button(props, package, &key, at).into_iter().chain(way_on(package, &key, at));
    let actions = actions.chain([package_menu(props, package, &key, at)]).collect();
    let row = DirectoryRow::new(key.clone(), package.about.name.clone());
    let row = row.description(described(&sources::told(props, package).into()));
    let logo = logo(&key, package.item.id.as_str(), &package.about.name, LogoSize::Medium);
    let row = row.lead(nodes![logo]).badge(badges).actions(actions);
    Some(row.open((INSTALLED_OPEN, at)).into())
}

pub(crate) fn part(props: &ViewProps, package_at: usize, at: usize) -> Option<Node> {
    let index = part_index(package_at, at);
    let (package, part) = props.part_at(index)?;
    let say = props.catalog_of();
    let key = part_key(&package.item, &part.id);
    let is_on = part.is_on && package.status.switched_on();
    let from = say.filled(Message::CustomizationFrom, &package.about.name);
    let mut badges = vec![source(format!("{key}:from"), from)];
    if !is_on {
        let off = StatusMark::new(format!("{key}:status"), Status::Idle);
        badges.push(off.label(Message::CustomizationStatusDisabled).into());
    }
    let name = list::said(&say, &part.title);
    let menu =
        IconButton::new(format!("{key}:menu"), IconName::More, say.filled(Message::CustomizationManageNamed, &name));
    let switch = if is_on { Message::CustomizationDisable } else { Message::CustomizationEnable };
    let is_free = !package.is_busy && package.status != RuntimeStatus::Quarantined;
    let menu = Menu::new(menu.sm())
        .item(MenuItem::new(Message::CustomizationDetails).press(open_part(part, package_at, index)))
        .item(MenuItem::new(switch).enabled(is_free).press((PART_SWITCH, index)))
        .separator()
        .item(MenuItem::new(Message::CustomizationShowPackage).press((INSTALLED_OPEN, package_at)));
    let row = DirectoryRow::new(key.clone(), part.title.clone()).description(described(&part.description));
    let row = row.lead(nodes![part_logo(&key, part, &name, LogoSize::Medium)]).badge(badges).actions(nodes![menu]);
    Some(row.open(open_part(part, package_at, index)).into())
}

/// A skill and an agent have a page of their own; anything else is shown on that of its package.
fn open_part(part: &PartView, package_at: usize, index: usize) -> UiIntent {
    match part.kind {
        PartKind::Skill | PartKind::Agent => (PART_OPEN, index).into(),
        _ => (INSTALLED_OPEN, package_at).into(),
    }
}

/// The button at the end of a card of the catalog.
pub(crate) fn add(key: String, name: String, is_busy: bool, press: UiIntent) -> Node {
    if is_busy {
        return StatusMark::new(key, Status::Running).label(Message::CustomizationInstalling).into();
    }
    IconButton::new(key, IconName::Plus, name).sm().press(press).into()
}

pub(crate) fn offer(props: &ViewProps, at: usize) -> Option<Node> {
    let offer = props.offers.get(at)?;
    let key = offer_key(&offer.package);
    let install = props.catalog_of().filled(Message::CustomizationInstallNamed, &offer.about.name);
    let row = DirectoryRow::new(key.clone(), offer.about.name.clone());
    let row = row.description(described(&offer.about.description.clone().into()));
    let row = row.lead(nodes![logo(&key, offer.package.as_str(), &offer.about.name, LogoSize::Medium)]);
    let row = row.actions(vec![add(format!("{key}:install"), install, offer.is_busy, (OFFER_INSTALL, at).into())]);
    Some(row.open((OFFER_OPEN, at)).into())
}

/// A cloud task of the catalog. What it sends is read before it is enabled, so its button opens its page.
pub(crate) fn cloud(props: &ViewProps, offer_at: usize, at: usize) -> Option<Node> {
    let offer = props.offers.get(offer_at)?;
    let part = offer.about.parts.get(at)?;
    let say = props.catalog_of();
    let name = list::said(&say, &part.title);
    let key = format!("{}/{}", offer_key(&offer.package), part.id);
    let open = UiIntent::from((CLOUD_OPEN, part_index(offer_at, at)));
    let enable =
        add(format!("{key}:enable"), say.filled(Message::CustomizationEnableNamed, &name), offer.is_busy, open);
    let row = DirectoryRow::new(key.clone(), part.title.clone()).description(described(&part.description));
    Some(row.lead(nodes![part_logo(&key, part, &name, LogoSize::Medium)]).actions(vec![enable]).open(open).into())
}

/// The button that installs what a page of the catalog is about.
pub(crate) fn install_button(offer: &Offer, at: usize) -> Node {
    let label = if offer.about.is_cloud() { Message::CustomizationEnable } else { Message::CustomizationInstall };
    let button = Button::new("customization/offer-start", label).look(ButtonLook::Primary).busy(offer.is_busy);
    button.press((OFFER_INSTALL, at)).into()
}
