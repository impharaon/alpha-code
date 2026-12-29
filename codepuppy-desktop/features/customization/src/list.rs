//! The list of a channel: the search and what can be added over what is installed and what the catalog has, in
//! the groups of the released client. A search shows what it finds in one list.

use codepuppy_ui::components::{
    Align, Button, CatalogCard, CollapsibleGroup, Divider, InlineNotice, Menu, MenuItem, SearchField, Skeleton, Text,
    TextSize,
};
use codepuppy_ui::{IconName, Tone};

use super::*;

/// The shelves of the catalog in the order of the page, and what they are called. What stands on none of them
/// is on the last.
const SHELVES: [(&str, Message); 6] = [
    ("dev", Message::CustomizationShelfDev),
    ("office", Message::CustomizationShelfOffice),
    ("research", Message::CustomizationShelfResearch),
    ("china-office", Message::CustomizationShelfChinaOffice),
    ("design", Message::CustomizationShelfDesign),
    ("other", Message::CustomizationShelfOther),
];

/// One card, by the indexes of what it is about.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Card {
    Package(usize),
    Part(usize, usize),
    Offer(usize),
    Cloud(usize, usize),
    Written(usize),
    Builtin(usize),
}

impl Card {
    fn draw(self, props: &ViewProps) -> Option<Node> {
        match self {
            Self::Package(at) => card::installed(props, at),
            Self::Part(package, part) => card::part(props, package, part),
            Self::Offer(at) => card::offer(props, at),
            Self::Cloud(offer, part) => card::cloud(props, offer, part),
            Self::Written(at) => written::card(props, at),
            Self::Builtin(at) => builtin::card(props, at),
        }
    }

    /// What a search looks in.
    fn words(self, props: &ViewProps) -> String {
        let say = props.catalog_of();
        let about = |id: &PackageId, about: &AboutPackage| {
            [id.as_str(), &about.name, &about.description, &about.author].join(" ")
        };
        let of_part = |part: &PartView| {
            [&part.name, &said(&say, &part.title), &said(&say, &part.description)].map(String::as_str).join(" ")
        };
        let part = |parts: &[PartView], at: usize| parts.get(at).map(of_part).unwrap_or_default();
        match self {
            Self::Package(at) => props.installed.get(at).map(|row| about(&row.item.id, &row.about)),
            Self::Offer(at) => props.offers.get(at).map(|offer| about(&offer.package, &offer.about)),
            Self::Part(at, of) => props.installed.get(at).map(|row| part(&row.about.parts, of)),
            Self::Cloud(at, of) => props.offers.get(at).map(|offer| part(&offer.about.parts, of)),
            Self::Written(at) => written::words(props, at),
            Self::Builtin(at) => builtin::words(props, at),
        }
        .unwrap_or_default()
    }
}

pub(crate) fn said(say: &I18nCatalog, words: &ChoiceLabel) -> String {
    match words {
        ChoiceLabel::Message(key) => say.text_or_key(key).to_owned(),
        ChoiceLabel::Text(text) => text.clone(),
    }
}

struct Group {
    key: String,
    title: ChoiceLabel,
    cards: Vec<Card>,
    /// What stands after the count.
    aside: Vec<Node>,
}

impl Group {
    fn new(key: &str, title: impl Into<ChoiceLabel>, cards: Vec<Card>) -> Group {
        Group { key: format!("customization/group-{key}"), title: title.into(), cards, aside: Vec::new() }
    }

    fn draw(self, props: &ViewProps) -> Option<Node> {
        let cards: Vec<Node> = self.cards.iter().filter_map(|card| card.draw(props)).collect();
        if cards.is_empty() {
            return None;
        }
        let group = CollapsibleGroup::new(self.key.clone(), self.title.clone()).detail(cards.len().to_string());
        let list = CatalogCard::new(format!("{}:cards", self.key), self.title, cards);
        Some(group.meta(self.aside).children(nodes![list]).open_at_first().section().into())
    }
}

/// The channel a package with one part belongs to; one with several is a package and nothing else.
fn channel_of(about: &AboutPackage) -> Option<CustomizationChannel> {
    about.only_part().map(|part| part.kind.channel())
}

/// What the shelf the package stands on is called.
pub(crate) fn shelf_name(about: &AboutPackage) -> Message {
    SHELVES[shelf_of(about)].1
}

fn shelf_of(about: &AboutPackage) -> usize {
    SHELVES.iter().position(|(name, _)| *name == about.category).unwrap_or(SHELVES.len() - 1)
}

/// The parts of the installed packages the page lists one by one: every skill and every agent, and the connectors
/// of a package that has more than one part.
fn installed_parts(props: &ViewProps, kind: PartKind) -> Vec<Card> {
    let packages = props.installed.iter().enumerate();
    let packages = packages.filter(|(_, row)| kind != PartKind::Connector || row.about.parts.len() > 1);
    let parts = packages.flat_map(|(at, row)| row.about.parts.iter().enumerate().map(move |part| (at, part)));
    parts.filter(|(_, (_, part))| part.kind == kind).map(|(at, (part, _))| Card::Part(at, part)).collect()
}

/// What the user wrote into the configuration themselves of what `channel` lists.
fn written(props: &ViewProps, channel: CustomizationChannel) -> impl Iterator<Item = Card> {
    let own = props.written.iter().enumerate().filter(move |(_, own)| own.entry.channel() == channel);
    own.map(|(at, _)| Card::Written(at))
}

/// The packages of the catalog the channel recommends: with one part of its kind, or on the page of the
/// packages all of them. Cloud tasks have a group of their own.
fn recommended(props: &ViewProps) -> Vec<Card> {
    let offers = props.offers.iter().enumerate().filter(|(_, offer)| !offer.about.is_cloud());
    let is_here = |about: &AboutPackage| {
        props.channel == CustomizationChannel::Packages || channel_of(about) == Some(props.channel)
    };
    offers.filter(|(_, offer)| is_here(&offer.about)).map(|(at, _)| Card::Offer(at)).collect()
}

fn connectors(props: &ViewProps) -> Vec<Group> {
    let own = |row: &InstalledPackage| channel_of(&row.about) == Some(CustomizationChannel::Connectors);
    // One the catalog lists stays where it stands there once it is installed.
    let stays = |row: &InstalledPackage| !row.is_of_project() && !row.about.is_cloud() && row.place.is_some();
    let installed = || props.installed.iter().enumerate().filter(|(_, row)| own(row));
    let mut here: Vec<Card> = installed().filter(|(_, row)| !stays(row)).map(|(at, _)| Card::Package(at)).collect();
    here.extend(installed_parts(props, PartKind::Connector));
    here.extend(written(props, CustomizationChannel::Connectors));
    let mut shelves: [Vec<(usize, Card)>; SHELVES.len()] = Default::default();
    for (at, row) in installed().filter(|(_, row)| stays(row)) {
        shelves[shelf_of(&row.about)].push((row.place.unwrap_or(usize::MAX), Card::Package(at)));
    }
    for card in recommended(props) {
        if let Card::Offer(at) = card {
            let offer = &props.offers[at];
            shelves[shelf_of(&offer.about)].push((offer.place, card));
        }
    }
    let mut groups = vec![Group::new("installed", Message::CustomizationInstalled, here)];
    for ((name, title), mut cards) in SHELVES.into_iter().zip(shelves) {
        cards.sort_by_key(|(place, _)| *place);
        groups.push(Group::new(name, title, cards.into_iter().map(|(_, card)| card).collect()));
    }
    let tasks = props.offers.iter().enumerate().filter(|(_, offer)| offer.about.is_cloud());
    let tasks = tasks.flat_map(|(at, offer)| (0..offer.about.parts.len()).map(move |part| Card::Cloud(at, part)));
    let mut cloud = Group::new("cloud", Message::CustomizationShelfCloud, tasks.collect());
    if !props.is_signed_in {
        let needs = Text::new("customization/cloud-needs", Message::CustomizationCloudNeedsAccount);
        let sign_in = Button::ghost("customization/cloud-sign-in", Message::AccountSignIn).xs();
        cloud.aside = nodes![needs.size(TextSize::Caption).muted(), sign_in.press(Command::AccountSignIn)];
    }
    groups.push(cloud);
    groups
}

/// The groups of the channel, in their order. Empty ones are not drawn.
fn groups(props: &ViewProps) -> Vec<Group> {
    let parts = |kind, title| {
        let mut installed = installed_parts(props, kind);
        installed.extend(written(props, kind.channel()));
        let own = props.builtin.iter().enumerate();
        let own = own.filter(|(_, own)| matches!(own.ability, Builtin::Agent(_)) == (kind == PartKind::Agent));
        installed.extend(own.map(|(at, _)| Card::Builtin(at)));
        vec![
            Group::new("installed", Message::CustomizationInstalled, installed),
            Group::new("recommended", title, recommended(props)),
        ]
    };
    match props.channel {
        CustomizationChannel::Connectors => connectors(props),
        CustomizationChannel::Skills => parts(PartKind::Skill, Message::CustomizationForSkills),
        CustomizationChannel::Agents => parts(PartKind::Agent, Message::CustomizationForAgents),
        CustomizationChannel::Packages => {
            let of = |is_of_project: bool| {
                let rows = props.installed.iter().enumerate();
                rows.filter(|(_, row)| row.is_of_project() == is_of_project).map(|(at, _)| Card::Package(at)).collect()
            };
            let project = props.project.as_deref().unwrap_or_default();
            let project = props.catalog_of().filled(Message::CustomizationOfProject, project);
            vec![
                Group::new("installed", Message::CustomizationInstalled, of(false)),
                Group::new("project", project, of(true)),
                Group::new("recommended", Message::CustomizationForPackages, recommended(props)),
            ]
        }
    }
}

/// Whether one of `cards` is the installed package at `package`, or a part of it.
fn lists(cards: &[Card], package: usize) -> bool {
    cards.iter().any(|card| matches!(card, Card::Package(own) | Card::Part(own, _) if *own == package))
}

/// The packages the channel lists that there is something newer of.
pub(crate) fn outdated(props: &ViewProps) -> Vec<ItemRef> {
    let cards: Vec<Card> = groups(props).into_iter().flat_map(|group| group.cards).collect();
    let newer = props.installed.iter().enumerate().filter(|(at, row)| row.update.is_some() && lists(&cards, *at));
    newer.map(|(_, row)| row.item.clone()).collect()
}

/// What the search finds: first what the channel lists, then the packages that are installed or in the catalog and that
/// it does not, and under them what there is outside.
fn found(props: &ViewProps, groups: Vec<Group>) -> Vec<Node> {
    let wanted = props.search.trim().to_lowercase();
    let mut cards: Vec<Card> = groups.into_iter().flat_map(|group| group.cards).collect();
    let is_offered = |cards: &[Card], at: usize| {
        cards.iter().any(|card| matches!(card, Card::Offer(own) | Card::Cloud(own, _) if *own == at))
    };
    let others = (0..props.installed.len()).filter(|at| !lists(&cards, *at)).map(Card::Package);
    let offers = props.offers.iter().enumerate().filter(|(at, _)| !is_offered(&cards, *at));
    let offers = offers.flat_map(|(at, offer)| {
        let tasks = if offer.about.is_cloud() { offer.about.parts.len() } else { 0 };
        let whole = (tasks == 0).then_some(Card::Offer(at));
        (0..tasks).map(move |part| Card::Cloud(at, part)).chain(whole)
    });
    let others: Vec<Card> = others.chain(offers).collect();
    cards.extend(others);
    cards.retain(|card| card.words(props).to_lowercase().contains(&wanted));
    // A source may say more of one of them than its own words do.
    for at in &props.outside.installed {
        if !lists(&cards, *at) {
            cards.push(Card::Package(*at));
        }
    }
    for at in &props.outside.offered {
        if !is_offered(&cards, *at) {
            cards.push(Card::Offer(*at));
        }
    }
    let cards: Vec<Node> = cards.into_iter().filter_map(|card| card.draw(props)).collect();
    let outside = outside::view(props, cards.len());
    let own = (!cards.is_empty()).then(|| CatalogCard::new("customization/found", props.channel.search(), cards));
    own.map(Node::from).into_iter().chain(outside).collect()
}

/// The search and the buttons beside it.
fn head(props: &ViewProps) -> Node {
    let search = props.channel.search();
    let search = SearchField::new(SEARCH_KEY, search, props.search.clone()).placeholder(search).clear(SEARCH_CLEAR);
    let search = Stack::row("customization/search-place").max_width(240).grow().child(search);
    let mut children: Vec<Node> = vec![search.into()];
    if props.search.trim().is_empty() && !props.installed.is_empty() {
        let label = if props.is_checking { Message::CustomizationChecking } else { Message::CustomizationCheck };
        let check = Button::ghost("customization/refresh", label).sm().enabled(!props.is_checking);
        children.push(check.press(Command::CustomizationRefresh).into());
        if !outdated(props).is_empty() {
            let all = Button::ghost("customization/update-all", Message::CustomizationUpdateAll).sm();
            children.push(all.press(UPDATE_ALL).into());
        }
    }
    let add = Button::new(ADD_KEY, Message::CustomizationAdd).sm().trailing(IconName::ChevronDown);
    let mut menu = Menu::new(add);
    if props.channel == CustomizationChannel::Connectors {
        menu = menu.item(MenuItem::new(Message::CustomizationOwn).press(own_connector::OPEN));
    }
    menu = menu.items(sources::menu(props.channel));
    children.push(menu.item(MenuItem::new(Message::CustomizationImport).press(IMPORT_OPEN)).into());
    Stack::row("customization/head").gap(12).align(Align::Center).children(children).into()
}

/// What cannot be read, with the button that reads it again.
fn unread(key: &'static str, why: Message, retry: impl Into<UiIntent>, is_busy: bool) -> Node {
    let again = Button::new(format!("{key}:retry"), Message::CommonRetry).sm().busy(is_busy);
    let notice = InlineNotice::new(key, Tone::Warning, why);
    notice.actions(nodes![again.press(retry)]).into()
}

pub(crate) fn view(props: &ViewProps) -> Vec<Node> {
    let mut children = nodes![head(props), Divider::new("customization/head-line")];
    children.extend(props.is_not_loaded.then(prompt::not_loaded));
    children.extend(written::unread(props));
    children.extend(props.project_trust.as_ref().map(prompt::project_trust));
    children.extend(prompt::skills(&props.skills));
    let groups = groups(props);
    if !props.search.trim().is_empty() {
        children.extend(found(props, groups));
        return children;
    }
    let mut cards: Vec<Node> = groups.into_iter().filter_map(|group| group.draw(props)).collect();
    if props.channel == CustomizationChannel::Connectors && !props.cloud_tasks.is_empty() {
        let mut work = cloud_task::forms(&props.cloud_tasks);
        work.extend(cards);
        cards = work;
    }
    // The channel of the packages says it only when it has nothing else to show, those of their parts never.
    let says_none = match props.channel {
        CustomizationChannel::Connectors => {
            let is_unknown = props.written_unread.as_ref().is_some_and(|unread| unread.is_unknown);
            !is_unknown && written(props, props.channel).next().is_none()
        }
        CustomizationChannel::Packages => cards.is_empty(),
        CustomizationChannel::Skills | CustomizationChannel::Agents => false,
    };
    match props.ledger {
        Reading::Loading => children.push(Skeleton::new("customization/reading").lines(3).into()),
        Reading::Failed => {
            children.push(unread("customization/unread", Message::CustomizationListFailed, READ_AGAIN, false));
        }
        Reading::Known if props.installed.is_empty() && says_none => {
            let none = Text::new("customization/empty", Message::CustomizationNone).size(TextSize::Small).muted();
            let place = Stack::row("customization/empty-place").padding([14, 16, 14, 16]).dashed();
            children.push(Stack::column("customization/empty-line").child(place.child(none)).into());
        }
        Reading::Known => {}
    }
    match props.catalog {
        Reading::Loading => cards.push(Skeleton::new("customization/catalog-reading").lines(6).into()),
        Reading::Failed => {
            let (why, retry) = (Message::CustomizationCatalogFailed, Command::CustomizationRefresh);
            cards.push(unread("customization/catalog-unread", why, retry, props.is_checking));
        }
        Reading::Known => {}
    }
    children.push(Stack::column("customization/groups").gap(28).padding([12, 0, 0, 0]).children(cards).into());
    children
}
