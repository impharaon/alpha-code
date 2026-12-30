//! What the engines say of the language services that packages bring along. An engine starts one by itself with the first
//! file it is for (`packages/ext/src/plugin-package-language.ts`).

use codepuppy_contracts::entities::{EngineGeneration, PackageId};
use codepuppy_contracts::primitives::Sha256Digest;

/// How a language service does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LanguageState {
    /// It is on, and starts with the first file it is for.
    On,
    /// This program, which it is started with, is not on this computer.
    NoProgram(String),
    /// It did not start, for this reason.
    NotStarted(String),
    /// Nobody understands what it says, for this reason.
    NotUnderstood(String),
    /// It said what it finds in a file.
    Works,
}

/// What an engine says of one of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LanguageReport {
    pub package: PackageId,
    /// The definition of the package this is said of.
    pub digest: Sha256Digest,
    pub entry: String,
    /// What the package calls it.
    pub name: String,
    pub state: LanguageState,
}

impl LanguageReport {
    /// Whether it is said of the same service as `other`.
    pub fn is_about(&self, other: &Self) -> bool {
        (&self.package, &self.digest, &self.entry) == (&other.package, &other.digest, &other.entry)
    }
}

/// What was said last of each, in the order they were first heard of.
#[derive(Debug, Default)]
pub struct LanguageServices {
    said: Vec<(EngineGeneration, LanguageReport)>,
}

impl LanguageServices {
    /// Takes in what the engine `by` says. An engine that came later knows better. Returns whether it is news.
    pub fn take(&mut self, by: EngineGeneration, report: LanguageReport) -> bool {
        let Some((before, known)) = self.said.iter_mut().find(|(_, known)| known.is_about(&report)) else {
            self.said.push((by, report));
            return true;
        };
        if *before > by {
            return false;
        }
        *before = by;
        let is_news = *known != report;
        *known = report;
        is_news
    }

    /// Forgets what was said of a package as it is not installed any more.
    pub fn keep(&mut self, is_installed: impl Fn(&PackageId, &Sha256Digest) -> bool) {
        self.said.retain(|(_, report)| is_installed(&report.package, &report.digest));
    }

    /// The services that are on of the package that is installed with this definition, by what it calls them, with the
    /// engine `present` running. One that worked in an engine that is gone starts again with the next file.
    pub fn of(
        &self,
        (package, digest): (&PackageId, &Sha256Digest),
        is_on: impl Fn(&str) -> bool,
        present: Option<EngineGeneration>,
    ) -> Vec<(String, LanguageState)> {
        let is_own = |own: &LanguageReport| (&own.package, &own.digest) == (package, digest) && is_on(&own.entry);
        let own = self.said.iter().filter(|(_, report)| is_own(report));
        let now = |(by, report): &(EngineGeneration, LanguageReport)| {
            let is_over = report.state == LanguageState::Works && present != Some(*by);
            (report.name.clone(), if is_over { LanguageState::On } else { report.state.clone() })
        };
        own.map(now).collect()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn said(package: &str, content: &[u8], entry: &str, state: LanguageState) -> LanguageReport {
        let package = PackageId::new(package).unwrap();
        let digest = Sha256Digest::hash_bytes(content);
        LanguageReport { package, digest, entry: entry.into(), name: format!("{entry}'s name"), state }
    }

    #[test]
    fn a_page_tells_what_was_said_last_of_a_package_as_it_is_installed() {
        let (first, second) = (EngineGeneration::new(1), EngineGeneration::new(2));
        let missing = || LanguageState::NoProgram("pyright-langserver".into());
        let mut services = LanguageServices::default();
        let one = |state| said("acme:py", b"one", "lsp:py", state);
        assert!(services.take(first, one(missing())));
        assert!(!services.take(first, one(missing())), "it says so again");
        assert!(services.take(first, said("acme:py", b"one", "lsp:pyi", LanguageState::On)));
        assert!(services.take(first, said("acme:other", b"one", "lsp:py", LanguageState::On)));
        assert!(services.take(first, said("acme:py", b"one", "lsp:off", missing())));
        let of = |services: &LanguageServices, content: &[u8], present| {
            let package = PackageId::new("acme:py").unwrap();
            services.of((&package, &Sha256Digest::hash_bytes(content)), |entry| entry != "lsp:off", present)
        };
        let (py, pyi) = (String::from("lsp:py's name"), String::from("lsp:pyi's name"));
        assert_eq!(of(&services, b"one", None), [(py.clone(), missing()), (pyi.clone(), LanguageState::On)]);
        assert_eq!(of(&services, b"two", None), [], "that was said of another content");

        // The engine that comes later knows better than the one it took the place of.
        assert!(services.take(second, one(LanguageState::Works)));
        assert!(!services.take(first, one(LanguageState::NotStarted("exit 1".into()))));
        assert_eq!(of(&services, b"one", Some(second))[0], (py.clone(), LanguageState::Works));
        assert_eq!(of(&services, b"one", None)[0], (py, LanguageState::On), "it went with its engine");

        // What was said of a package as it was is of no use once another content of it is installed.
        assert!(services.take(second, said("acme:py", b"two", "lsp:pyi", LanguageState::Works)));
        services.keep(|package, digest| package.as_str() == "acme:py" && *digest == Sha256Digest::hash_bytes(b"two"));
        assert_eq!(of(&services, b"one", None), []);
        assert_eq!(of(&services, b"two", Some(second)), [(pyi, LanguageState::Works)]);
    }
}
