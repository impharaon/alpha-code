//! The list of packages and the status of each, as the assistant's tools are told them.

use codepuppy_contracts::entities::{InstallScope, ProjectId};
use codepuppy_extensions::key::PackageKey;
use codepuppy_extensions::standing::{ConnectorWait, Held, Standing, Unagreed, Works};
use codepuppy_extensions::supervisor::TripReason;

use super::hub::{package, standing};
use super::*;

fn key(id: &str, project: Option<&str>) -> PackageKey {
    let project = project.map(|project| InstallScope::Project { project_id: ProjectId::new(project).unwrap() });
    PackageKey { id: PackageId::new(id).unwrap(), scope: project.unwrap_or(InstallScope::Global) }
}

fn row(key: &PackageKey, name: &str, standing: &Standing, is_here: bool) -> HubViewRow {
    let connectors = package("package:github").definition.connectors.clone();
    let (name, description) = (name.to_owned(), String::from("Reads and writes issues"));
    HubViewRow::installed(ListedPackage {
        key,
        name,
        description,
        is_on: standing.is_on,
        standing,
        is_here,
        connectors,
    })
}

#[test]
fn every_state_of_a_package_has_its_words_in_the_list_and_in_its_status() {
    use HubReasonCode as Why;
    use HubStateWord as Is;
    let global = key("package:github", None);
    let not_loaded = |why: &'static str| (Is::Installed, Some((Why::NotLoaded, Some(why))));
    let signed_in = |works| standing(|is| (is.works, is.is_signed_in) = (works, true));
    let ways = [
        (standing(|is| is.works = Works::Yes), (Is::Available, None), "enabled: reconnect details"),
        (signed_in(Works::Yes), (Is::Available, None), "enabled: reconnect reauthorize details"),
        (standing(|_| {}), not_loaded("no engine that runs has confirmed it yet"), "unknown: details"),
        (
            standing(|is| is.works = Works::Loading),
            (Is::ReloadPending, Some((Why::ReloadWaiting, None))),
            "unknown: details",
        ),
        (
            standing(|is| is.works = Works::NotLoaded),
            (Is::ReloadPending, Some((Why::ReloadFailed, None))),
            "error: details retry",
        ),
        (
            standing(|is| is.works = Works::Failed(None)),
            not_loaded("its connector does not work"),
            "error: reconnect details",
        ),
        (
            signed_in(Works::Failed(None)),
            not_loaded("its connector does not work"),
            "authorized_disconnected: reconnect reauthorize",
        ),
        (
            standing(|is| is.waits = Some(ConnectorWait::Key)),
            not_loaded("needs authorization"),
            "needs_config: configure get_api_key",
        ),
        (
            standing(|is| is.waits = Some(ConnectorWait::SignIn)),
            not_loaded("needs authorization"),
            "needs_auth: authorize",
        ),
        (
            standing(|is| is.allowed = Err(Held::Unagreed(Unagreed::Code))),
            not_loaded("needs the user's consent"),
            "error: details retry",
        ),
        (
            standing(|is| is.allowed = Err(Held::Broken(TripReason::ImportCrash))),
            not_loaded("stopped after crashes"),
            "startup_isolated: details retry",
        ),
        (standing(|is| is.is_on = false), (Is::Installed, Some((Why::Disabled, None))), "disabled: details"),
    ];
    for (standing, (state, reason), status) in ways {
        let told = |row: HubViewRow| {
            let reason = row.state_reason.map(|reason| (reason.code, reason.detail));
            (row.enabled, row.state, reason)
        };
        let reason = reason.map(|(code, detail)| (code, detail.map(str::to_owned)));
        assert_eq!(told(row(&global, "GitHub", &standing, true)), (standing.is_on, state, reason), "{standing:?}");
        let elsewhere = if standing.is_on {
            (Why::NotLoaded, Some(String::from("This package applies to another project")))
        } else {
            (Why::Disabled, None)
        };
        let away = told(row(&global, "GitHub", &standing, false));
        assert_eq!(away, (standing.is_on, Is::Installed, Some(elsewhere)), "{standing:?}");
        let item = HubStatusItem::of(&global, String::from("GitHub"), &standing, true);
        assert_eq!(format!("{}: {}", item.state, item.actions.join(" ")), status, "{standing:?}");
    }
    // One without a connector has nothing to connect again.
    let item = HubStatusItem::of(
        &key("skill:notes", Some("project-7f")),
        String::from("Notes"),
        &signed_in(Works::Yes),
        false,
    );
    let said = (item.scope_key.as_str(), item.name.as_deref(), item.state.as_str(), item.actions);
    assert_eq!(said, ("project-7f", Some("Notes"), "enabled", vec![String::from("details")]));
}

#[test]
fn the_list_has_every_package_once_with_the_names_of_its_keys_and_only_what_fits() {
    let works = standing(|is| is.works = Works::Yes);
    let installed = || {
        let of_project = key("package:github", Some("project-7f"));
        vec![row(&key("package:github", None), "GitHub", &works, true), row(&of_project, "GitHub", &works, false)]
    };
    let list = |query: Option<&str>, why_unread: Option<&str>, has_catalog: bool| {
        let request = HubViewRequest {
            directory: String::from("/work/repo"),
            session_id: None,
            agent: None,
            query: query.map(str::to_owned),
        };
        let offered = ["mcp:git", "package:github"].map(|id| HubViewRow::offered(&package(id).definition, "zh"));
        let HubViewReply::View { view } = HubViewReply::of(&request, installed(), offered, why_unread, has_catalog)
        else {
            panic!("it is told")
        };
        assert_eq!(view.directory, "/work/repo");
        let rows = view.rows.into_iter().map(|row| (row.id, row.scope, row.installed, row.authorization));
        (rows.collect::<Vec<_>>(), view.warnings)
    };
    let of = |id: &str, scope: Option<HubRowScope>, authorization: &str| {
        (id.to_owned(), scope, scope.is_some(), authorization.to_owned())
    };
    let keys = package("package:github").definition.connectors[0].needs.secrets.join(",");
    assert!(!keys.is_empty());
    let (global, project) = (Some(HubRowScope::Global), Some(HubRowScope::Project));
    let github = |scope| of("package:github", scope, &format!("secret:{keys}"));
    let all = vec![github(global), github(project), of("mcp:git", None, "none")];
    assert_eq!(list(None, None, true), (all.clone(), Vec::new()));
    assert_eq!(list(Some("  "), None, true).0, all);
    assert_eq!(list(Some(" ISSUES "), None, true).0, all[..2]);
    assert_eq!(list(Some("版本管理"), None, true).0, all[2..]);
    assert_eq!(list(Some("nothing"), None, true).0, []);
    let warnings =
        ["package ledger unreadable: it is locked", "catalog unavailable: it was not refreshed since the app started"];
    assert_eq!(list(None, Some("it is locked"), false).1, warnings);
    assert_eq!(
        HubStatusReply::unread("it is locked"),
        HubStatusReply::Failed { error: String::from("package ledger unreadable: it is locked") }
    );
}

#[test]
fn a_status_is_asked_for_by_the_name_of_a_package_or_of_a_part_of_it_and_by_its_kinds() {
    let parts = [("mcp:github", "mcp"), ("skill:review", "skill")];
    let asks = |package: Option<&str>, kind: Option<&str>| {
        let (package_id, kind) = (package.map(str::to_owned), kind.map(str::to_owned));
        HubStatusRequest { directory: String::from("/work/repo"), package_id, kind }
            .is_about("package:github", parts.into_iter())
    };
    assert!(asks(None, None) && asks(Some("package:github"), None) && asks(Some("skill:review"), None));
    assert!(asks(None, Some("mcp")) && asks(Some("package:github"), Some("skill")));
    assert!(!asks(Some("package:git"), None) && !asks(None, Some("agent")) && !asks(Some("package:git"), Some("mcp")));
}
