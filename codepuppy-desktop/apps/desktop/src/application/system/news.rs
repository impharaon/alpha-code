//! What is new in the release that runs, for a user who had an older one here: the words of the changelog of
//! this version, once, unless the user switched that off. A first start has nothing to say.

use codepuppy_platform::release_manifest::ReleaseVersion;

use super::super::receipts::{Job, Settle};
use super::*;

pub(in crate::application) struct News {
    version: String,
    changelog: &'static str,
    app_state: AppStateFileStore,
    /// It was read which version ran here last, or is being read.
    is_read: bool,
    /// The windows offer to read what is new.
    is_offered: bool,
}

/// What the headings of a release are called in Chinese.
const HEADINGS: [(&str, &str); 6] = [
    ("### Added", "### 新增"),
    ("### Changed", "### 改进"),
    ("### Fixed", "### 修复"),
    ("### Security", "### 安全"),
    ("### Performance", "### 性能"),
    ("### Removed", "### 移除"),
];

impl News {
    pub(super) const fn new(version: String, changelog: &'static str, app_state: AppStateFileStore) -> Self {
        Self { version, changelog, app_state, is_read: false, is_offered: false }
    }

    pub(in crate::application) fn version(&self) -> &str {
        &self.version
    }

    /// Where the version that ran last is kept, with what else the application keeps of itself.
    pub(super) const fn app_state(&self) -> &AppStateFileStore {
        &self.app_state
    }

    /// The version that runs, while the windows offer to read what is new in it.
    pub(in crate::application) fn offered(&self) -> Option<&str> {
        self.is_offered.then_some(self.version.as_str())
    }

    /// What is new in the version that runs, as Markdown; `None` when nobody wrote anything down for it.
    pub(in crate::application) fn text(&self, locale: Locale) -> Option<String> {
        let text = changes_of(self.changelog, &self.version)?;
        let line = |line: &str| {
            let heading = HEADINGS.iter().find(|(heading, _)| *heading == line).map(|(_, name)| (*name).to_owned());
            heading.filter(|_| locale == Locale::ZhCn).unwrap_or_else(|| without_references(line))
        };
        Some(text.lines().map(line).collect::<Vec<_>>().join("\n"))
    }
}

/// The part of `changelog` under the heading of `version`.
fn changes_of<'a>(changelog: &'a str, version: &str) -> Option<&'a str> {
    let heading = format!("## [{version}]");
    let (_, rest) = changelog.split_once(&format!("\n{heading}"))?;
    let (_, body) = rest.split_once('\n')?;
    let body = body.split("\n## ").next().unwrap_or(body).trim();
    (!body.is_empty()).then_some(body)
}

/// `line` without the numbers of the changes, which nobody but us can look up: 「（#1994、#1998）」.
fn without_references(line: &str) -> String {
    let mut words = String::with_capacity(line.len());
    let mut rest = line;
    while let Some((before, after)) = rest.split_once('（') {
        let inside = after.split_once('）').filter(|(inside, _)| {
            inside.starts_with('#') && inside.chars().all(|c| c.is_ascii_digit() || matches!(c, '#' | '、' | ' ' | ','))
        });
        words.push_str(before);
        rest = if let Some((_, after)) = inside {
            after
        } else {
            words.push('（');
            after
        };
    }
    words.push_str(rest);
    words
}

/// Whether `before` is an older version than `now`.
fn is_older(before: &str, now: &str) -> bool {
    match (ReleaseVersion::parse(before), ReleaseVersion::parse(now)) {
        (Some(before), Some(now)) => before < now,
        _ => false,
    }
}

impl HostCore {
    /// Reads once which version ran here last, and keeps this one.
    pub(super) fn read_last_version(&mut self) {
        let news = &self.system.news;
        if news.is_read || news.changelog.is_empty() {
            return;
        }
        let is_wanted = ui_value(&self.settings.shared_snapshot()).general.release_notes;
        let (store, version) = (self.system.news.app_state.clone(), self.system.news.version.clone());
        let read = move || -> Settle<SystemScope> {
            let before = store.read().ok().and_then(|document| document.state().last_version);
            if before.as_deref() != Some(&version) {
                store.update_or_defer(AppStateCommand::SetLastVersion(version.clone())).ok();
            }
            let is_newer = before.is_some_and(|before| is_older(&before, &version));
            Box::new(move |own, _, _| {
                let has_news = changes_of(own.news.changelog, &version).is_some();
                own.news.is_offered = is_newer && is_wanted && has_news;
                None
            })
        };
        let read = Job::on(LaneName::Host, read).within(&[]).lost_untold().by_itself();
        self.system.news.is_read = self.submit(read).is_ok();
    }

    /// `window` shows what is new in this version. The other windows need not offer it any more.
    pub(in crate::application) fn show_news(&mut self, window: WindowId) {
        self.read_news(window, true);
    }

    /// The user does not want to read what is new, or has.
    pub(in crate::application) fn leave_news(&mut self, window: WindowId) {
        self.read_news(window, false);
    }

    fn read_news(&mut self, window: WindowId, is_open: bool) {
        self.system.news.is_offered = false;
        if let Some(own) = self.own::<SystemScope>().window(window) {
            own.reads_news = is_open;
        }
        self.kernel.redraw();
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const CHANGELOG: &str = "# Changelog\n\n> 说明\n\n## [Unreleased]\n\n## [0.5.0] - 2027-01-02\n\n### Added\n\n- **一件事**：做了（例如这样）（#12、#345）。\n\n### Fixed\n\n- 另一件（#9）。\n\n## [0.4.1] - 2027-01-01\n\n- 旧的。\n\n## [0.4.0] - 2026-12-31\n";

    #[test]
    fn the_changes_of_one_version_are_read_without_our_numbers() {
        assert_eq!(
            changes_of(CHANGELOG, "0.5.0").map(|text| text.lines().map(without_references).collect::<Vec<_>>()),
            Some(vec![
                String::from("### Added"),
                String::new(),
                String::from("- **一件事**：做了（例如这样）。"),
                String::new(),
                String::from("### Fixed"),
                String::new(),
                String::from("- 另一件。"),
            ])
        );
        assert_eq!(changes_of(CHANGELOG, "0.4.1"), Some("- 旧的。"));
        // Nothing was written down for it, or it is none of ours; a beginning of another version is not it.
        for version in ["0.4.0", "0.6.0", "0.5"] {
            assert_eq!(changes_of(CHANGELOG, version), None, "{version}");
        }
    }

    #[test]
    fn only_a_newer_version_has_news() {
        for (before, now, newer) in [
            ("0.4.0", "0.5.0", true),
            ("0.4.0-beta.1", "0.4.0", true),
            ("0.5.0", "0.5.0", false),
            ("0.10.0", "0.9.0", false),
            ("", "0.5.0", false),
        ] {
            assert_eq!(is_older(before, now), newer, "{before} to {now}");
        }
    }

    /// As the changelog of the releases is written.
    #[test]
    fn the_changelog_of_the_releases_can_be_read() {
        let changelog = include_str!("../../../../../../CHANGELOG.md");
        assert!(changes_of(changelog, "0.3.4").is_some_and(|text| text.contains("### Changed")));
    }
}
