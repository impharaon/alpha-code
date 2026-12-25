//! The sidebar of the Customization Center: its parts, and every installed package once, whatever part of the
//! center is shown.

use codepuppy_contracts::entities::{InstallScope, ProjectId};
use codepuppy_ui::BrandName;
use codepuppy_ui::components::{Button, EmptyState, Status, StatusMark};
use feature_customization::{CustomizationChannel, ItemRef};

use super::*;
use crate::application::extensions_host::PackageView;
use crate::bindings::customization::{name_of, status};

/// Key of the button that reads the installed packages again.
pub const REREAD_KEY: &str = "app/packages-reread";
const STATE_KEY: &str = "app/packages-state";

/// Key of the row that shows `channel`.
pub const fn channel_key(channel: CustomizationChannel) -> &'static str {
    match channel {
        CustomizationChannel::Connectors => "app/customize-connectors",
        CustomizationChannel::Skills => "app/customize-skills",
        CustomizationChannel::Agents => "app/customize-agents",
        CustomizationChannel::Packages => "app/customize-packages",
    }
}

/// Key of the row of the installed package `item`: the same package can be there for all projects and for one.
pub fn package_key(item: &ItemRef) -> String {
    let place = if matches!(item.scope, InstallScope::Global) { "all" } else { "project" };
    format!("app/package/{place}/{}", item.id.as_str())
}

/// What is known of the installed packages.
pub enum PackageList<'a> {
    /// They are read for the first time.
    Loading,
    Failed,
    Known(&'a [PackageView]),
}

const fn channel_icon(channel: CustomizationChannel) -> IconName {
    match channel {
        CustomizationChannel::Connectors => IconName::Plug,
        CustomizationChannel::Skills => IconName::Zap,
        CustomizationChannel::Agents => IconName::Bot,
        CustomizationChannel::Packages => IconName::Package,
    }
}

/// The parts of the center with `shown` chosen, and the packages of `list` that the project `project` has,
/// called as in `language`.
pub fn customization(
    shown: CustomizationChannel,
    list: PackageList<'_>,
    project: Option<&ProjectId>,
    language: &str,
) -> Sidebar {
    let mut sidebar = Sidebar::named(Message::ShellCustomize);
    let mut parts = Vec::new();
    for channel in CustomizationChannel::ALL {
        let press = sidebar.to(SidebarTarget::Channel(channel));
        let row = SideRow::new(channel_key(channel), says(channel.message()), press);
        parts.push(SidePart::Row(row.lead(SideMark::Icon(channel_icon(channel))).selected(shown == channel)));
    }
    let (count, listed) = match list {
        PackageList::Loading => {
            let reading = StatusMark::new(STATE_KEY, Status::Running).label(Message::ShellPackagesLoading);
            (Some(String::from("…")), vec![SidePart::Page(reading.into())])
        }
        PackageList::Failed => {
            let again = sidebar.to(SidebarTarget::RereadPackages);
            let again = Button::new(REREAD_KEY, Message::ShellRetry).sm().press(again);
            let state = EmptyState::new(STATE_KEY, Message::ShellPackagesFailed).icon(IconName::CircleAlert);
            (None, vec![SidePart::Page(state.actions(nodes![again]).into())])
        }
        PackageList::Known(packages) => {
            let is_here = |view: &&PackageView| match &view.package.key.scope {
                InstallScope::Global => true,
                InstallScope::Project { project_id } => Some(project_id) == project,
            };
            let mut here: Vec<(String, &PackageView)> =
                packages.iter().filter(is_here).map(|view| (name_of(&view.package, language), view)).collect();
            // In a Chinese window the names in Latin letters come last, as in the released client.
            let is_last = |name: &str| language == "zh" && name.starts_with(|first: char| first.is_ascii());
            here.sort_by_cached_key(|(name, _)| (is_last(name), name.to_lowercase()));
            let rows: Vec<SidePart> =
                here.iter().map(|(name, view)| SidePart::Row(row(&mut sidebar, name, view))).collect();
            let none = || EmptyState::new(STATE_KEY, Message::ShellPackagesNone).icon(IconName::Package);
            let count = Some(rows.len().to_string());
            (count, if rows.is_empty() { vec![SidePart::Page(none().into())] } else { rows })
        }
    };
    let installed = SideSection::new("app/packages", says(Message::ShellPackages), listed);
    parts.push(SidePart::Section(SideSection { count, ..installed }));
    sidebar.drawn.parts = parts;
    sidebar
}

fn row(sidebar: &mut Sidebar, name: &str, view: &PackageView) -> SideRow {
    let key = &view.package.key;
    let item = ItemRef { id: key.id.clone(), scope: key.scope.clone() };
    let brand = BrandName::of(name).or_else(|| BrandName::of(key.id.as_str()));
    let mark = brand.map_or(SideMark::Icon(IconName::Package), SideMark::Brand);
    let (word, state) = status(view.state, view.awaits_project_trust).word(view.needs_key);
    let state = match state {
        // Nothing to say but that it works.
        Status::Success => SideMark::Dot(state, says(word)),
        Status::Running => SideMark::Busy(says(word)),
        state => SideMark::Status(state, says(word)),
    };
    let of_project = matches!(item.scope, InstallScope::Project { .. });
    let of_project = of_project.then(|| SideMark::Words(says(Message::ShellPackageOfProject)));
    let row = SideRow::new(package_key(&item), name.to_owned().into(), sidebar.to(SidebarTarget::Package(item)));
    SideRow { end: of_project.into_iter().chain([state]).collect(), ..row.lead(mark) }
}
