//! Directories as this host and as the engine name them. They differ only for an engine inside a
//! WSL distribution, whose paths are translated through the mappings recorded for that distribution
//! and never guessed: a path without a mapping, or of another distribution, is refused.

use codepuppy_contracts::entities::{CanonicalDirectory, ServerOwner, WslPathMapping};

use crate::client::wire::percent_encode;

/// Why a directory has no counterpart on the other side.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
pub enum DirectoryRefusal {
    #[error("the directory belongs to another WSL distribution")]
    CrossDistro,
    #[error("the directory is not mapped into the engine's WSL distribution")]
    Unmapped,
    #[error("the directory is not a normalised absolute path")]
    Malformed,
    #[error("no directory was named")]
    Unstated,
}

fn percent_decode(value: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut rest = value.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte == b'%' {
            let (digits, tail) = rest.split_at_checked(2)?;
            bytes.push(u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?);
            rest = tail;
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok()
}

/// Translates directories between the host and one engine.
#[derive(Clone, Debug)]
pub struct DirectoryTranslator {
    /// The engine's distribution; `None` when host and engine share one file system.
    distro: Option<String>,
    mappings: Vec<WslPathMapping>,
}

/// The segments of `path` below `base`; `None` when it does not lie there.
fn below<'a>(path: &'a str, base: &str, same: impl Fn(usize, &str, &str) -> bool) -> Option<Vec<&'a str>> {
    let mut segments = path.split('/').filter(|segment| !segment.is_empty());
    for (index, expected) in base.split('/').filter(|segment| !segment.is_empty()).enumerate() {
        if !same(index, segments.next()?, expected) {
            return None;
        }
    }
    Some(segments.collect())
}

/// Windows compares a drive letter, and the server and share of a network path, without case.
/// Everything below may name a case-sensitive directory of the distribution.
fn same_host_segment(root_segments: usize) -> impl Fn(usize, &str, &str) -> bool {
    move |index, left, right| if index < root_segments { left.eq_ignore_ascii_case(right) } else { left == right }
}

fn host_root_segments(path: &str) -> usize {
    if path.starts_with(r"\\") { 2 } else { usize::from(path.as_bytes().get(1) == Some(&b':')) }
}

/// Whether two paths of one engine name the same directory, whichever separators they are written
/// with and whether or not they end in one.
pub(crate) fn same_directory(left: &str, right: &str) -> bool {
    let slashed = |path: &str| if path.starts_with('/') { path.to_owned() } else { path.replace('\\', "/") };
    let root = host_root_segments(left);
    root == host_root_segments(right)
        && below(&slashed(left), &slashed(right), same_host_segment(root)).is_some_and(|rest| rest.is_empty())
}

/// The distribution a `\\wsl$\<distro>` or `\\wsl.localhost\<distro>` directory lies in.
fn host_distro(path: &str) -> Option<&str> {
    let (server, rest) = path.strip_prefix(r"\\")?.split_once('\\')?;
    let wsl = server.eq_ignore_ascii_case("wsl$") || server.eq_ignore_ascii_case("wsl.localhost");
    wsl.then(|| rest.split('\\').next().unwrap_or(rest))
}

impl DirectoryTranslator {
    /// Mappings of other distributions are kept only to tell a foreign directory from an unknown one.
    pub fn new(owner: &ServerOwner, mappings: Vec<WslPathMapping>) -> Self {
        let distro = match owner {
            ServerOwner::Wsl { distro } => Some(distro.clone()),
            ServerOwner::Managed | ServerOwner::External => None,
        };
        Self { distro, mappings }
    }

    /// The longest mapping of `distro` that `matches`, or why there is none.
    fn select<'a, T>(
        &'a self,
        distro: &str,
        matches: impl Fn(&'a WslPathMapping) -> Option<Vec<T>>,
    ) -> Result<(&'a WslPathMapping, Vec<T>), DirectoryRefusal> {
        let mut foreign = false;
        let mut best: Option<(&WslPathMapping, Vec<T>)> = None;
        for mapping in &self.mappings {
            let Some(rest) = matches(mapping) else { continue };
            if mapping.distro != distro {
                foreign = true;
            } else if best.as_ref().is_none_or(|(_, known)| rest.len() < known.len()) {
                best = Some((mapping, rest));
            }
        }
        best.ok_or(if foreign { DirectoryRefusal::CrossDistro } else { DirectoryRefusal::Unmapped })
    }

    /// The engine's name of a host directory.
    pub fn to_engine(&self, directory: &CanonicalDirectory) -> Result<String, DirectoryRefusal> {
        let Some(distro) = &self.distro else { return Ok(directory.as_str().to_owned()) };
        let host = directory.as_str();
        if host_distro(host).is_some_and(|named| !named.eq_ignore_ascii_case(distro)) {
            return Err(DirectoryRefusal::CrossDistro);
        }
        let slashed = host.replace('\\', "/");
        let same = same_host_segment(host_root_segments(host));
        let (mapping, rest) = self.select(distro, |mapping| {
            let base = mapping.host_path.as_str().replace('\\', "/");
            Some(below(&slashed, &base, &same)?.into_iter().map(str::to_owned).collect())
        })?;
        let mut linux = mapping.linux_path.trim_end_matches('/').to_owned();
        for segment in &rest {
            linux.push('/');
            linux.push_str(segment);
        }
        Ok(if linux.is_empty() { String::from("/") } else { linux })
    }

    /// The engine's name of a file the host names by URL. Only a `file:` URL names a path; any other
    /// carries its content or its own address.
    pub fn url_to_engine(&self, url: &str) -> Result<String, DirectoryRefusal> {
        let Some(rest) = url.strip_prefix("file://").filter(|_| self.distro.is_some()) else {
            return Ok(url.to_owned());
        };
        let path = percent_decode(rest).ok_or(DirectoryRefusal::Malformed)?;
        let host = match path.strip_prefix('/') {
            // `file:///C:/dir/file` and `file:///home/me/file`.
            Some(drive) if drive.as_bytes().get(1) == Some(&b':') => drive.replace('/', "\\"),
            Some(_) => path,
            // `file://server/share/file`
            None => format!(r"\\{}", path.replace('/', "\\")),
        };
        let host = CanonicalDirectory::new(host).map_err(|_| DirectoryRefusal::Malformed)?;
        let segments: Vec<_> = self.to_engine(&host)?.split('/').map(percent_encode).collect();
        Ok(format!("file://{}", segments.join("/")))
    }

    /// The host's name of a directory the engine reported.
    pub fn to_host(&self, directory: &str) -> Result<CanonicalDirectory, DirectoryRefusal> {
        let malformed = |_| DirectoryRefusal::Malformed;
        let Some(distro) = &self.distro else { return CanonicalDirectory::new(directory).map_err(malformed) };
        // Checked as an absolute path without `..` before it is matched against a mapping.
        if !directory.starts_with('/') || directory.contains('\\') || CanonicalDirectory::new(directory).is_err() {
            return Err(DirectoryRefusal::Malformed);
        }
        let (mapping, rest) =
            self.select(distro, |mapping| below(directory, &mapping.linux_path, |_, left, right| left == right))?;
        let base = mapping.host_path.as_str();
        let separator = if base.contains('\\') { '\\' } else { '/' };
        let mut host = base.trim_end_matches(separator).to_owned();
        for segment in &rest {
            host.push(separator);
            host.push_str(segment);
        }
        // A bare drive keeps the separator that makes it a directory.
        CanonicalDirectory::new(if rest.is_empty() { base.to_owned() } else { host }).map_err(malformed)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn directory(path: &str) -> CanonicalDirectory {
        CanonicalDirectory::new(path).unwrap()
    }

    fn mapping(distro: &str, linux: &str, host: &str) -> WslPathMapping {
        WslPathMapping { distro: distro.to_owned(), linux_path: linux.to_owned(), host_path: directory(host) }
    }

    fn ubuntu() -> DirectoryTranslator {
        DirectoryTranslator::new(
            &ServerOwner::Wsl { distro: String::from("Ubuntu") },
            vec![
                mapping("Ubuntu", "/mnt/c", r"C:\"),
                mapping("Ubuntu", "/home/me", r"\\wsl.localhost\Ubuntu\home\me"),
                mapping("Ubuntu", "/srv/nested", r"C:\work\nested"),
                mapping("Debian", "/mnt/d", r"D:\"),
                mapping("Debian", "/opt/debian", r"\\wsl.localhost\Debian\opt\debian"),
            ],
        )
    }

    #[test]
    fn a_mapped_directory_translates_both_ways_through_its_longest_mapping() {
        let wsl = ubuntu();
        for (host, linux) in [
            (r"C:\work\repo", "/mnt/c/work/repo"),
            (r"C:\", "/mnt/c"),
            (r"C:\work\nested\pkg", "/srv/nested/pkg"),
            (r"\\wsl.localhost\Ubuntu\home\me\repo", "/home/me/repo"),
            (r"\\wsl.localhost\Ubuntu\home\me", "/home/me"),
        ] {
            assert_eq!(wsl.to_engine(&directory(host)).as_deref(), Ok(linux), "{host}");
            assert_eq!(wsl.to_host(linux), Ok(directory(host)), "{linux}");
        }
        assert_eq!(wsl.to_engine(&directory(r"c:\work\repo")).as_deref(), Ok("/mnt/c/work/repo"), "drive case");
        assert_eq!(
            wsl.to_engine(&directory(r"\\WSL.LOCALHOST\ubuntu\home\Me")),
            Err(DirectoryRefusal::Unmapped),
            "folders below the share keep their case"
        );
        assert_eq!(wsl.to_engine(&directory(r"C:\workshop")).as_deref(), Ok("/mnt/c/workshop"), "whole segments only");
    }

    #[test]
    fn a_file_url_names_the_engines_path_and_other_urls_stay_as_they_are() {
        let wsl = ubuntu();
        for (host, engine) in [
            ("file:///C:/work/a%20b%25.png", "file:///mnt/c/work/a%20b%25.png"),
            ("file:///c:/work/x.md", "file:///mnt/c/work/x.md"),
            ("file://wsl.localhost/Ubuntu/home/me/%C3%BC.txt", "file:///home/me/%C3%BC.txt"),
            ("data:text/plain;base64,aGk=", "data:text/plain;base64,aGk="),
            ("https://example.com/x.png", "https://example.com/x.png"),
        ] {
            assert_eq!(wsl.url_to_engine(host).as_deref(), Ok(engine), "{host}");
        }
        assert_eq!(wsl.url_to_engine("file:///D:/x.png"), Err(DirectoryRefusal::CrossDistro));
        assert_eq!(wsl.url_to_engine("file:///E:/x.png"), Err(DirectoryRefusal::Unmapped));
        for malformed in ["file:///C:/work/%2e%2e/x", "file:///C:/work/%zz", "file:///C:/work/%"] {
            assert_eq!(wsl.url_to_engine(malformed), Err(DirectoryRefusal::Malformed), "{malformed}");
        }
        let local = DirectoryTranslator::new(&ServerOwner::Managed, Vec::new());
        assert_eq!(local.url_to_engine("file:///work/%zz").as_deref(), Ok("file:///work/%zz"));
    }

    #[test]
    fn foreign_unmapped_and_malformed_directories_are_refused() {
        let wsl = ubuntu();
        assert_eq!(wsl.to_engine(&directory(r"D:\data")), Err(DirectoryRefusal::CrossDistro), "mapped elsewhere");
        assert_eq!(
            wsl.to_engine(&directory(r"\\wsl$\Fedora\home\me")),
            Err(DirectoryRefusal::CrossDistro),
            "another distribution's share, mapped or not"
        );
        assert_eq!(wsl.to_engine(&directory(r"E:\data")), Err(DirectoryRefusal::Unmapped));
        assert_eq!(wsl.to_host("/opt/debian/app"), Err(DirectoryRefusal::CrossDistro));
        assert_eq!(wsl.to_host("/var/lib"), Err(DirectoryRefusal::Unmapped));
        for path in ["/home/me/../other", "home/me", "", r"/home/me\x", r"C:\work"] {
            assert_eq!(wsl.to_host(path), Err(DirectoryRefusal::Malformed), "{path}");
        }
    }

    #[test]
    fn an_engine_on_this_file_system_uses_the_same_names() {
        let local = DirectoryTranslator::new(&ServerOwner::Managed, vec![mapping("Ubuntu", "/mnt/c", r"C:\")]);
        assert_eq!(local.to_engine(&directory("/work/repo")).as_deref(), Ok("/work/repo"));
        assert_eq!(local.to_host("/work/repo"), Ok(directory("/work/repo")));
        assert_eq!(local.to_host("relative"), Err(DirectoryRefusal::Malformed));
    }
}
