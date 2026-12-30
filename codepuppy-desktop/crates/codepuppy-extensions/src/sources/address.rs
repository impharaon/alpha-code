//! What somebody types or pastes as the place of a plugin (`parseGitHubSource` of
//! `packages/ui-mac/src/main/plugin-sources.ts`, `validGitUrl` of `ext-import-validate.ts`).

use crate::package_validator::check_kernel_path;

/// The services a repository is cloned from. One of theirs that is not on GitHub has no archive to be fetched as.
const HOSTS: [&str; 5] = ["github.com", "gitlab.com", "bitbucket.org", "codeberg.org", "git.sr.ht"];
const LONGEST_ADDRESS: usize = 500;

/// A repository on GitHub, which state of it and which folder in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHubPlace {
    /// `owner/repository`.
    pub repository: String,
    /// A branch, a tag or a commit; `HEAD` where none is named.
    pub reference: String,
    /// Empty for the whole of it.
    pub folder: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    GitHub(GitHubPlace),
    /// Of another service, which knows only the whole repository as it is now.
    Clone(String),
}

impl Address {
    /// What `typed` names; `None` when that is nothing this app gets a plugin from.
    pub fn read(typed: &str) -> Option<Self> {
        let typed = typed.trim();
        GitHubPlace::read(typed).map(Self::GitHub).or_else(|| is_cloned(typed).then(|| Self::Clone(typed.to_owned())))
    }

    /// The `folder` of what the `locator` of a source names: a page, with `#` and what git calls the state that was asked
    /// for where one was. The page of a folder names that one where no other is given.
    pub(super) fn recorded(locator: &str, folder: &str) -> Option<Self> {
        let (page, named) = locator.split_once('#').map_or((locator, None), |(page, named)| (page, Some(named)));
        let Self::GitHub(place) = Self::read(page)? else { return Self::read(locator) };
        let reference = named.map_or(Some(place.reference), decoded).filter(|named| is_reference(named))?;
        let folder = if folder.is_empty() { place.folder } else { folder.to_owned() };
        Some(Self::GitHub(GitHubPlace { repository: place.repository, reference, folder }))
    }
}

impl GitHubPlace {
    /// `owner/repository` or its page, either with `#` and a state of it, or the page of a folder (`…/tree/main/folder`).
    pub fn read(typed: &str) -> Option<Self> {
        let (address, named) = typed.split_once('#').map_or((typed, None), |(address, named)| (address, Some(named)));
        // Written out or encoded, a path that leads out of a folder is not read as what it leads to.
        let segments: Vec<String> = address.split('/').map(decoded).collect::<Option<_>>()?;
        if segments.iter().any(|segment| matches!(segment.as_str(), "." | "..")) {
            return None;
        }
        let path = if address.split('/').count() == 2 { address } else { page(address, "github.com")? };
        let mut path = path.split('/').filter(|segment| !segment.is_empty());
        let (owner, name) = (path.next()?, path.next()?);
        let name = name.strip_suffix(".git").unwrap_or(name);
        let rest: Vec<String> = path.map(decoded).collect::<Option<_>>()?;
        let (reference, folder) = match rest.split_first() {
            None => (named.unwrap_or("HEAD").to_owned(), String::new()),
            Some((tree, rest)) if tree == "tree" && named.is_none() => {
                let (reference, folder) = rest.split_first()?;
                (reference.clone(), folder.join("/"))
            }
            Some(_) => return None,
        };
        let is_inside = folder.is_empty() || check_kernel_path(&folder).is_ok();
        (is_name(owner) && is_name(name) && is_reference(&reference) && is_inside).then(|| Self {
            repository: format!("{owner}/{name}"),
            reference,
            folder,
        })
    }

    /// Its page, by which its plugins are known.
    pub fn page(&self) -> String {
        format!("https://github.com/{}", self.repository)
    }

    /// The page of its folder, as [`Self::read`] reads it.
    pub(super) fn folder_page(&self) -> String {
        let parts = std::iter::once(self.reference.as_str()).chain(self.folder.split('/'));
        format!("{}/tree/{}", self.page(), parts.map(encoded).collect::<Vec<_>>().join("/"))
    }

    /// Whether it names one commit, which never becomes another one.
    pub fn is_pinned(&self) -> bool {
        is_commit(&self.reference)
    }

    /// Where all of it is as one file.
    pub(super) fn archive(&self) -> String {
        let reference: Vec<String> = self.reference.split('/').map(encoded).collect();
        format!("https://codeload.github.com/{}/tar.gz/{}", self.repository, reference.join("/"))
    }
}

pub(super) fn is_commit(text: &str) -> bool {
    text.len() == 40 && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// What comes after the host of `address` when that is `host` by https, with nobody's name and no port before it.
fn page<'a>(address: &'a str, host: &str) -> Option<&'a str> {
    let (scheme, rest) = address.split_once("://")?;
    let (named, path) = rest.split_once('/')?;
    (scheme.eq_ignore_ascii_case("https") && named.eq_ignore_ascii_case(host) && !path.contains('?')).then_some(path)
}

fn is_name(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// `REF` of the released client: what git takes for a name and not for an option or a range.
pub(super) fn is_reference(text: &str) -> bool {
    !text.starts_with('-') && !text.contains("..") && text.split('/').all(is_name)
}

fn is_cloned(address: &str) -> bool {
    let read = || {
        let (scheme, rest) = address.split_once("://")?;
        let (host, path) = rest.split_once('/')?;
        let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
        let is_known = |known: &&str| host.strip_suffix(*known).is_some_and(|sub| sub.is_empty() || sub.ends_with('.'));
        let is_host = host.split('.').all(|label| !label.is_empty()) && HOSTS.iter().any(is_known);
        let is_path = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'/' | b'~' | b'-');
        let is_path = !path.is_empty() && !path.starts_with('/') && path.bytes().all(is_path);
        Some(scheme.eq_ignore_ascii_case("https") && is_host && is_path && host.bytes().all(|byte| byte != b'@'))
    };
    address.len() <= LONGEST_ADDRESS && read() == Some(true)
}

/// `text` with its `%xx` as what they stand for.
fn decoded(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((first, after)) = rest.split_first() {
        rest = after;
        if *first != b'%' {
            bytes.push(*first);
            continue;
        }
        let digits = std::str::from_utf8(rest.get(..2)?).ok()?;
        bytes.push(u8::from_str_radix(digits, 16).ok().filter(|_| !digits.starts_with('+'))?);
        rest = rest.get(2..)?;
    }
    String::from_utf8(bytes).ok()
}

/// `text` as one part of an address (`encodeURIComponent`).
pub(super) fn encoded(text: &str) -> String {
    let is_plain = |byte: u8| byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte);
    let part = |byte: u8| if is_plain(byte) { char::from(byte).to_string() } else { format!("%{byte:02X}") };
    text.bytes().map(part).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn read(typed: &str) -> Option<[String; 3]> {
        let GitHubPlace { repository, reference, folder } = GitHubPlace::read(typed)?;
        Some([repository, reference, folder])
    }

    /// The addresses of `packages/ui-mac/src/main/plugin-sources.test.ts` and those people paste.
    #[test]
    fn an_address_on_github_is_read_as_a_person_pastes_it() {
        for (typed, repository, reference, folder) in [
            ("anthropics/skills", "anthropics/skills", "HEAD", ""),
            ("https://github.com/anthropics/skills", "anthropics/skills", "HEAD", ""),
            ("https://github.com/anthropics/skills.git", "anthropics/skills", "HEAD", ""),
            ("https://GitHub.com/anthropics/skills/", "anthropics/skills", "HEAD", ""),
            ("anthropics/skills#v1.2", "anthropics/skills", "v1.2", ""),
            ("https://github.com/a/b.git#feature/x", "a/b", "feature/x", ""),
            ("https://github.com/a/b/tree/main", "a/b", "main", ""),
            ("https://github.com/a/b/tree/main/plugins/kit/", "a/b", "main", "plugins/kit"),
            ("https://github.com/a/b/tree/feature%2Fx/%E6%8A%80%E8%83%BD", "a/b", "feature/x", "技能"),
        ] {
            assert_eq!(read(typed), Some([repository, reference, folder].map(String::from)), "{typed}");
        }
        for typed in [
            "",
            "skills",
            "https://github.com/anthropics",
            "http://github.com/a/b",
            "https://gitlab.com/a/b",
            "https://me@github.com/a/b",
            "https://me:pw@github.com/a/b",
            "https://github.com:8443/a/b",
            "https://github.com/a/b?tab=readme",
            "https://github.com/a/b/blob/main/x",
            "https://github.com/a/b/tree",
            "https://github.com/a/b/tree/main#v1",
            "a/b#-upload",
            "a/b#v1..v2",
            "a/b#",
            "a/..",
            "https://github.com/a/b/tree/main/../x",
            "https://github.com/a/b/tree/main/%2e%2e",
            "https://github.com/a/b/tree/main/x%2F..%2Fy",
            "https://github.com/a/b/tree/main/%",
            "a/b c",
        ] {
            assert_eq!(read(typed), None, "{typed}");
        }
        for typed in ["a/b#main", "https://github.com/a/b/tree/feature%2Fx/%E6%8A%80%20%E8%83%BD/one"] {
            let place = GitHubPlace::read(typed).unwrap();
            let folder = GitHubPlace { folder: String::from("技 能/#1"), ..place };
            let page = folder.folder_page();
            assert_eq!(GitHubPlace::read(&page).as_ref(), Some(&folder), "{page}");
            assert_eq!(Address::recorded(&page, ""), Some(Address::GitHub(folder.clone())));
            let other = Address::GitHub(GitHubPlace { folder: String::from("other"), ..folder });
            assert_eq!(Address::recorded(&page, "other"), Some(other));
        }
        let place = GitHubPlace::read("a/b#feature/x y".trim_end_matches(" y")).unwrap();
        assert_eq!(place.archive(), "https://codeload.github.com/a/b/tar.gz/feature/x");
        assert!(!place.is_pinned());
        assert!(GitHubPlace::read(&format!("a/b#{}", "0a".repeat(20))).unwrap().is_pinned());
    }

    /// `packages/ui-mac/src/main/ext-import-validate.test.ts`.
    #[test]
    fn a_repository_of_another_service_is_cloned_and_of_no_other_host() {
        for typed in [
            "https://gitlab.com/a/b.git",
            "https://bitbucket.org/a/b",
            "https://codeberg.org/a/b",
            "https://git.sr.ht/~me/b",
            "https://gitlab.com./a/b",
            "https://gist.github.com/me/0123",
            "  https://gitlab.com/a/b  ",
        ] {
            assert_eq!(Address::read(typed), Some(Address::Clone(typed.trim().to_owned())), "{typed}");
        }
        let long = format!("https://gitlab.com/a/{}", "b".repeat(500));
        for typed in [
            "http://gitlab.com/a/b",
            "ssh://git@gitlab.com/a/b",
            "git@gitlab.com:a/b.git",
            "file:///etc/passwd",
            "https://evil.example/a/b",
            "https://notgitlab.com/a/b",
            "https://gitlab.com.evil.example/a/b",
            "https://me:pw@gitlab.com/a/b",
            "https://gitlab.com:444/a/b",
            "https://gitlab.com/a/b?x=1",
            "https://gitlab.com/a/b#main",
            "https://gitlab.com/",
            "https://gitlab.com//a",
            "https://gitlab.com/a/$(x)",
            "https://gitlab.com/a b",
            "--upload-pack=x",
            long.as_str(),
        ] {
            assert_eq!(Address::read(typed), None, "{typed}");
        }
    }
}
