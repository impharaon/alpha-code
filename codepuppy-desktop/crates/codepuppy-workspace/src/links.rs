//! Where a link in an answer leads. The text comes from a model: whatever it names, the window never goes
//! anywhere by itself, and only a file of the open folder is opened here.

use codepuppy_contracts::entities::CanonicalDirectory;

use crate::deeplink::percent_decode;

/// What a press on a link does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// The browser, or the mail program, opens this address.
    Address(String),
    /// The file at this path of the open folder is shown.
    File(String),
    /// A place in the answer itself; nothing opens.
    Place,
    /// Neither of these: nothing opens, and the user is told.
    Outside,
}

/// Where `link` leads in a text that lies in `folder` of `root`, by its path there: a chat lies in `root` itself.
pub fn link_target(link: &str, root: Option<&CanonicalDirectory>, folder: &str) -> LinkTarget {
    if ["http://", "https://", "mailto:"].iter().any(|scheme| begins(link, scheme)) {
        LinkTarget::Address(link.to_owned())
    } else if link.starts_with('#') {
        LinkTarget::Place
    } else {
        root.and_then(|root| file_below(link, root, folder)).map_or(LinkTarget::Outside, LinkTarget::File)
    }
}

fn begins(link: &str, scheme: &str) -> bool {
    link.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme))
}

/// The path below `root` that `link` names as a file URL, as a whole path or from `folder` on.
fn file_below(link: &str, root: &CanonicalDirectory, folder: &str) -> Option<String> {
    // A query and a place in the file are not part of its name.
    let link = link.split(['?', '#']).next()?;
    let path = if begins(link, "file:") {
        let path = &link["file:".len()..];
        // The name of a computer after two strokes is this one's.
        let path = path.strip_prefix("//").map_or(Some(path), |rest| rest.find('/').map(|at| &rest[at..]))?;
        // `/C:/work` is how such a link writes a drive.
        path.strip_prefix('/').filter(|rest| has_scheme(rest)).unwrap_or(path)
    } else if has_scheme(link) {
        return None;
    } else {
        link
    };
    let path = percent_decode(path).ok()?.replace('\\', "/");
    let root = root.as_str().replace('\\', "/");
    let (folder, below) = match path.strip_prefix(root.trim_end_matches('/')) {
        Some(below) if !root.is_empty() && below.starts_with('/') => ("", &below[1..]),
        _ if path.starts_with('/') || has_scheme(&path) => return None,
        _ => (folder, path.as_str()),
    };
    let mut names: Vec<&str> = folder.split('/').filter(|name| !name.is_empty()).collect();
    for name in below.split('/') {
        match name {
            "." => {}
            ".." => drop(names.pop()?),
            name if name.is_empty() || name.chars().any(char::is_control) => return None,
            name => names.push(name),
        }
    }
    (!names.is_empty()).then(|| names.join("/"))
}

/// Whether `link` begins with a scheme, or with the letter of a drive.
fn has_scheme(link: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric() || "+.-".contains(c);
    link.split_once(':')
        .is_some_and(|(scheme, _)| scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(is_part))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_link_leads_to_the_browser_to_a_file_of_the_folder_or_nowhere() {
        let root = CanonicalDirectory::new("/work/site").unwrap();
        let file = |path: &str| LinkTarget::File(path.to_owned());
        let address = |link: &str| LinkTarget::Address(link.to_owned());
        for (link, target) in [
            ("https://example.com/a?b=1#c", address("https://example.com/a?b=1#c")),
            ("HTTP://example.com", address("HTTP://example.com")),
            ("mailto:someone@example.com", address("mailto:someone@example.com")),
            ("#install", LinkTarget::Place),
            ("src/main.rs", file("src/main.rs")),
            ("././src/main.rs#L10", file("src/main.rs")),
            ("docs/%E6%8A%A5%E5%91%8A%201.md?plain=1", file("docs/报告 1.md")),
            ("docs\\report.md", file("docs/report.md")),
            ("/work/site/src/main.rs", file("src/main.rs")),
            ("file:///work/site/src/main.rs", file("src/main.rs")),
            ("file://localhost/work/site/a%23b.md", file("a#b.md")),
            ("/work/site2/main.rs", LinkTarget::Outside),
            ("/etc/passwd", LinkTarget::Outside),
            ("file:///etc/passwd", LinkTarget::Outside),
            ("../other/main.rs", LinkTarget::Outside),
            ("src/%2e%2e/%2e%2e/main.rs", LinkTarget::Outside),
            ("src//main.rs", LinkTarget::Outside),
            ("src/%zz.rs", LinkTarget::Outside),
            ("src/a%00.rs", LinkTarget::Outside),
            ("javascript:alert(1)", LinkTarget::Outside),
            ("http:report.md", LinkTarget::Outside),
            ("codepuppy://open?dir=/tmp", LinkTarget::Outside),
            ("", LinkTarget::Outside),
            ("?x", LinkTarget::Outside),
        ] {
            assert_eq!(link_target(link, Some(&root), ""), target, "{link}");
        }
        assert_eq!(link_target("src/main.rs", None, ""), LinkTarget::Outside, "without a folder there is no file");
        let drive = CanonicalDirectory::new("C:/work").unwrap();
        for link in ["file:///C:/work/a.md", "a.md"] {
            assert_eq!(link_target(link, Some(&drive), ""), file("a.md"), "{link}");
        }
    }

    #[test]
    fn a_link_of_a_file_begins_in_its_folder_and_stays_in_the_open_one() {
        let root = CanonicalDirectory::new("/work/site").unwrap();
        for (link, target) in [
            ("plan.md", Some("docs/notes/plan.md")),
            ("./a/../plan.md#goal", Some("docs/notes/plan.md")),
            ("../report.md", Some("docs/report.md")),
            ("../../README.md", Some("README.md")),
            ("/work/site/README.md", Some("README.md")),
            ("../../../other.md", None),
            ("..//report.md", None),
        ] {
            let target = target.map_or(LinkTarget::Outside, |path| LinkTarget::File(path.to_owned()));
            assert_eq!(link_target(link, Some(&root), "docs/notes"), target, "{link}");
        }
        assert_eq!(link_target("..", Some(&root), "docs"), LinkTarget::Outside, "a folder is no file");
    }
}
