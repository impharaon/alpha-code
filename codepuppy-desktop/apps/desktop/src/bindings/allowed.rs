//! What the user allowed for good, in the user's words ([`feature_settings::allowed`]).

use std::collections::BTreeSet;

use codepuppy_contracts::primitives::{LeaseId, UtcTimestamp};
use codepuppy_permissions::egress_documents::{EgressSite, EgressSiteKind};
use codepuppy_permissions::rules::SavedAt;
use codepuppy_platform::release_manifest::parse_rfc3339;
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Message};
use feature_settings::SavedRuleView;
use feature_settings::allowed::{AllowedRule, Moment, PassRow, SiteRow, SiteTerm, SitesView};

use super::wall_time::WallTime;
use crate::application::approval_desk::sites::{EgressListing, place};

/// The day a rule was saved, on a clock that was `offset` minutes ahead of UTC then.
pub(crate) fn day(at: &SavedAt, offset: impl Fn(UtcTimestamp) -> i16) -> Moment {
    saved(at, |at| {
        let WallTime { year, month, day, .. } = WallTime::at(at, offset(at));
        Moment { words: format!("{year}/{month}/{day}"), millis: at.epoch_millis() }
    })
}

/// The day and the time of `at` on a clock that is `offset` minutes ahead of UTC.
pub(crate) fn moment(at: UtcTimestamp, offset: i16) -> Moment {
    let WallTime { year, month, day, hour, minute, second } = WallTime::at(at, offset);
    let words = format!("{year}/{month}/{day} {hour:02}:{minute:02}:{second:02}");
    Moment { words, millis: at.epoch_millis() }
}

/// [`moment`] of what a document keeps. One that somebody wrote by hand stays as it is.
fn saved(at: &SavedAt, moment: impl FnOnce(UtcTimestamp) -> Moment) -> Moment {
    let written = || Moment { words: at.as_str().to_owned(), millis: 0 };
    parse_rfc3339(at.as_str()).map_or_else(written, moment)
}

/// What a row of the sites takes back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SiteId {
    /// A site that is allowed for good.
    Site(EgressSite),
    /// What was let through once.
    ThisRun(LeaseId),
}

impl SiteId {
    fn id(&self) -> String {
        match self {
            Self::Site(site) => match site.kind() {
                EgressSiteKind::Domain => format!("domain:{}", site.value()),
                EgressSiteKind::Host => format!("host:{}", site.value()),
            },
            Self::ThisRun(lease) => format!("run:{}", lease.get()),
        }
    }

    pub(crate) fn parse(id: &str) -> Option<Self> {
        let (kind, value) = id.split_once(':')?;
        let site = |kind| EgressSite::new(kind, value).ok().map(Self::Site);
        match kind {
            "domain" => site(EgressSiteKind::Domain),
            "host" => site(EgressSiteKind::Host),
            "run" => value.parse().ok().map(|lease| Self::ThisRun(LeaseId::new(lease))),
            _ => None,
        }
    }
}

/// `listing` as the page shows it, the newest first; those of `going` are being taken back. The clock on the wall was
/// `offset` minutes ahead of UTC at a moment.
pub(crate) fn sites(
    listing: &EgressListing,
    going: &BTreeSet<String>,
    offset: impl Fn(UtcTimestamp) -> i16,
) -> SitesView {
    let shown = |at| moment(at, offset(at));
    let row = |what: SiteId, site: String, term, allowed| {
        let id = what.id();
        let is_domain = matches!(&what, SiteId::Site(site) if site.kind() == EgressSiteKind::Domain);
        SiteRow { is_going: going.contains(&id), id, site, is_domain, term, allowed }
    };
    let always = listing.sites.iter().map(|record| {
        let allowed = saved(&record.at, shown);
        row(SiteId::Site(record.site.clone()), record.site.value().to_owned(), SiteTerm::Always, allowed)
    });
    let this_run = listing.this_run.iter().map(|grant| {
        let site = place(grant.destination.host(), grant.destination.port());
        row(SiteId::ThisRun(grant.lease), site, SiteTerm::ThisRun, shown(grant.at))
    });
    let mut sites: Vec<SiteRow> = always.chain(this_run).collect();
    sites.sort_by_key(|row| std::cmp::Reverse(row.allowed.millis));
    let passes = listing.passes.iter().map(|passes| PassRow {
        site: place(&passes.host, passes.port),
        count: passes.count,
        first: saved(&passes.first, shown),
        last: saved(&passes.last, shown),
    });
    SitesView { sites, passes: passes.collect(), failed: None, is_unsaved: listing.is_unsaved }
}

/// What an action of the engine does (`actionVerbKey` of `permission-verbs.ts`).
fn verb(action: &str) -> Message {
    match action {
        "task" => Message::PermissionVerbTask,
        "read" => Message::PermissionVerbRead,
        "edit" => Message::PermissionVerbEdit,
        "glob" => Message::PermissionVerbGlob,
        "grep" => Message::PermissionVerbGrep,
        "webfetch" => Message::PermissionVerbWebfetch,
        "websearch" => Message::PermissionVerbWebsearch,
        "todowrite" => Message::PermissionVerbTodowrite,
        "lsp" => Message::PermissionVerbLsp,
        "skill" => Message::PermissionVerbSkill,
        "doom_loop" => Message::PermissionVerbDoomLoop,
        "workflow_tool_approval" => Message::PermissionVerbWorkflowTools,
        _ => Message::PermissionVerbTool,
    }
}

/// `rule` as the page lists it: a folder or a command as it is, anything else with what it allows
/// (`capabilityContent` of `settings-tools.tsx`). `project` is the one the window works in.
pub(crate) fn allowed_rule(
    rule: SavedRuleView,
    added: Moment,
    project: &str,
    is_going: bool,
    words: I18nCatalog,
) -> AllowedRule {
    let resource = rule.resource.as_str();
    let (kind, content) = match rule.action.as_str() {
        "external_directory" => {
            let folder = resource.strip_suffix("/*").or_else(|| resource.strip_suffix("\\*"));
            (Message::SettingsAllowedFolder, folder.unwrap_or(resource).to_owned())
        }
        "external_directory_read" => {
            let folder = resource.strip_suffix("/*").or_else(|| resource.strip_suffix("\\*"));
            let verb = words.text(Message::PermissionVerbRead);
            (Message::SettingsAllowedOther, format!("{verb} · {}", folder.unwrap_or(resource)))
        }
        "shell" | "bash" => {
            (Message::SettingsAllowedCommand, resource.strip_suffix(" *").unwrap_or(resource).to_owned())
        }
        action => {
            let verb = words.text(verb(action));
            let content = if resource == "*" { verb.to_owned() } else { format!("{verb} · {resource}") };
            (Message::SettingsAllowedOther, content)
        }
    };
    let scope = if rule.is_everywhere {
        Message::SettingsScopeEverywhere.into()
    } else {
        ChoiceLabel::from(project.to_owned())
    };
    AllowedRule { rule, kind, content, scope, added, is_going }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_ui::Locale;

    use super::*;

    #[test]
    fn a_rule_is_listed_in_the_users_words() {
        let of = |action: &str, resource: &str, is_everywhere| {
            let rule = SavedRuleView { action: action.to_owned(), resource: resource.to_owned(), is_everywhere };
            let row = allowed_rule(rule, Moment::default(), "notes", false, I18nCatalog::new(Locale::ZhCn));
            (row.kind, row.content, row.scope)
        };
        let (folder, command, other) =
            (Message::SettingsAllowedFolder, Message::SettingsAllowedCommand, Message::SettingsAllowedOther);
        let here = || ChoiceLabel::from("notes".to_owned());
        for (action, resource, kind, content) in [
            ("external_directory", "/Users/a/图/*", folder, "/Users/a/图"),
            ("external_directory", "C:\\data\\*", folder, "C:\\data"),
            ("external_directory_read", "/Users/a/图/*", other, "读文件 · /Users/a/图"),
            ("shell", "git *", command, "git"),
            ("shell", "cargo test", command, "cargo test"),
            ("edit", "*", other, "改文件"),
            ("webfetch", "https://a.test/*", other, "打开网页 · https://a.test/*"),
            ("later", "*", other, "使用工具"),
        ] {
            assert_eq!(of(action, resource, false), (kind, content.to_owned(), here()), "{action} {resource}");
        }
        assert_eq!(of("edit", "*", true).2, Message::SettingsScopeEverywhere.into());
    }

    #[test]
    fn a_moment_is_that_of_the_clock_on_the_wall() {
        let at = UtcTimestamp::from_epoch_millis(1_798_761_599_999);
        let written = SavedAt::from_utc(at);
        assert_eq!([0, 60].map(|offset| day(&written, |_| offset).words), ["2026/12/31", "2027/1/1"]);
        assert_eq!(moment(at, 60), Moment { words: "2027/1/1 00:59:59".to_owned(), millis: 1_798_761_599_999 });
        let by_hand = SavedAt::parse("2026-12-24").unwrap();
        assert_eq!(day(&by_hand, |_| 0), Moment { words: "2026-12-24".to_owned(), millis: 0 });
    }

    #[test]
    fn every_site_is_named_by_what_takes_it_back() {
        let site = |kind, host| SiteId::Site(EgressSite::new(kind, host).unwrap());
        for site in [
            site(EgressSiteKind::Domain, "example.com"),
            site(EgressSiteKind::Host, "api.example.com"),
            SiteId::ThisRun(LeaseId::new(7)),
        ] {
            assert_eq!(SiteId::parse(&site.id()), Some(site));
        }
        assert_eq!([SiteId::parse("host"), SiteId::parse("run:x"), SiteId::parse("other:a.test")], [None, None, None]);
    }
}
