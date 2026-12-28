//! The bytes of a file a message carries, read again from what its attachment names: the content of
//! a `data:` URL, or the file on this computer that a `file:` URL is of.

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

use codepuppy_extensions::encoding::decode_base64;

use crate::network::percent_decode;

/// The bytes `url` stands for. `None` when they are empty, more than `limit`, or cannot be read; any
/// other kind of URL is never followed.
pub fn attachment_bytes(url: &str, limit: u64) -> Option<Vec<u8>> {
    let bytes = match url.strip_prefix("data:") {
        Some(data) => decode_base64(data.split_once(',').filter(|(head, _)| head.ends_with(";base64"))?.1)?,
        None => read_file(&attachment_path(url)?, limit)?,
    };
    (!bytes.is_empty() && u64::try_from(bytes.len()).is_ok_and(|size| size <= limit)).then_some(bytes)
}

/// How many bytes [`attachment_bytes`] stands for without a limit. Nothing of a file is read; `None` for a folder.
pub fn attachment_size(url: &str) -> Option<u64> {
    match url.strip_prefix("data:") {
        Some(data) => decoded_size(data.split_once(',').filter(|(head, _)| head.ends_with(";base64"))?.1),
        None => std::fs::metadata(attachment_path(url)?).ok().filter(std::fs::Metadata::is_file).map(|file| file.len()),
    }
}

/// How many bytes `data` is, which is base64. `None` for none.
pub fn decoded_size(data: &str) -> Option<u64> {
    let letters = data.trim_end_matches('=').len();
    (letters > 0).then(|| u64::try_from(letters * 3 / 4).ok()).flatten()
}

/// The path a `file:` URL names: `file:///C:/a` is `C:/a`, and `file://server/a` is `//server/a`.
pub fn attachment_path(url: &str) -> Option<PathBuf> {
    let named = percent_decode(url.strip_prefix("file://")?)?;
    let drive = named.strip_prefix('/').filter(|rest| rest.as_bytes().get(1) == Some(&b':'));
    let path = match drive {
        Some(rest) => rest.to_owned(),
        None if named.starts_with('/') => named,
        None => format!("//{named}"),
    };
    Some(PathBuf::from(path))
}

fn read_file(path: &PathBuf, limit: u64) -> Option<Vec<u8>> {
    // Looked at before it is opened: opening a pipe waits for whoever writes to it.
    if !std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file).is_some_and(|file| file.len() <= limit) {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path).ok()?.take(limit.saturating_add(1)).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_file_url_names_the_path_it_was_made_from() {
        for (url, path) in [
            ("file:///work/%E5%9B%BE%201.png", Some("/work/图 1.png")),
            ("file:///C:/work/a%20b.mp4", Some("C:/work/a b.mp4")),
            ("file://server/share/a.png", Some("//server/share/a.png")),
            ("file:///work/%zz", None),
            ("file:///work/%2", None),
            ("https://example.test/a.png", None),
        ] {
            assert_eq!(attachment_path(url), path.map(PathBuf::from), "{url}");
        }
    }

    #[test]
    fn only_content_within_the_limit_is_read() {
        let folder = std::env::temp_dir().join(format!("cp-attachment-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (file, empty) = (folder.join("a"), folder.join("empty"));
        std::fs::write(&file, b"four").unwrap();
        std::fs::write(&empty, b"").unwrap();
        let url = |path: &std::path::Path| format!("file://{}", path.display());
        let held = Some(b"four".to_vec());
        for (url, limit, read) in [
            (url(&file), 4, held.clone()),
            (url(&file), 3, None),
            (url(&empty), 4, None),
            (url(&folder), 4, None),
            (url(&folder.join("gone")), 4, None),
            (String::from("data:image/png;base64,Zm91cg=="), 4, held),
            (String::from("data:image/png;base64,Zm91cg=="), 3, None),
            (String::from("data:image/png,four"), 4, None),
        ] {
            assert_eq!(attachment_bytes(&url, limit), read, "{url} within {limit}");
        }
        for (url, size) in [
            (url(&file), Some(4)),
            (url(&empty), Some(0)),
            (url(&folder), None),
            (url(&folder.join("gone")), None),
            (String::from("data:image/png;base64,Zm91cg=="), Some(4)),
            (String::from("data:image/png;base64,Zm91cjQ="), Some(5)),
            (String::from("data:image/png;base64,"), None),
            (String::from("data:image/png,four"), None),
        ] {
            assert_eq!(attachment_size(&url), size, "{url}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
