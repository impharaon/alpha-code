//! The shipped seed payloads are read whole; the hostile archives are built here entry by entry.

use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::Value;

use super::*;
use crate::encoding::decode_base64;

/// `zlib` 1.x raw streams (Python `zlib.compressobj(9, DEFLATED, -15)`): one dynamic block of
/// [`numbered_lines`], and one fixed block of `abcabcabcabcabcabc-abc`.
const DYNAMIC: &str = "TZRNEt0wCIP3PUWOYH6M7dyni850ev9lpSSi3fk9YvgMQr9//fl5jfsaP37zZPdl78nvK99T3Nd5T4lovcd5Xz7fY91XfP8uXPq+3fdVX4JzX/vLaihlQ8VYzRVBQcvvhgUrfZmMZc9XwVhYla1IoQiK+9YdlA9XtkNCvQsEKQIHQaYifPL+7jgIpn/ZHARzfXUcBCUCB0F1BASr74BgdTa2QHUCBEcEAYIjtmAPhrCDTRh6UbALpsfGZOtEEcVfalEAw0Ldi/30VTkBYlM9T06jhJIcR2lSSZalESZZtmabz0Q09ORIhliSMzHJJDkUH7oHFo+hnGDxHF+9OThLsUyweHUMLL50bwYHrZwTLH5almCJZpmUpolzrkcTukeFhN43KZHU22tQMGIpsMRSzwossdXPAksc9bqS2tIcCizZMyqwZGh+xU1JzbbAkqW5F1hySROLem25LLDMISUtsEyTyBYlG9LfomZT0lxgma3aVdRzx8AyT9/j4o7OeSh21duDSy2WDZaa4tzOTdAbNlhq630bLGvo7XtyTcSywbJCPdtcoal+bu7QUq83WNbRHM6gq4jlgGW75nec69b2A5ZdmvsBy97SxJncRbEcsKCAYmA5KZ2dzUWVBg9Yzh7taq+ttbENexb5X/xZ7NRtG89ql3Ij9Ky6Ktvgeltz4VP+9ug4Vxxb3fe55FbV+bnmttt1H9v1/4z3cd5o733M12fb7+O/vtqBHwv20yZMF7b458M0YotsK7bXgtqNaccWpw2Zjmxp0M5f";
const FIXED: &str = "S0xKTkRFukAMAA==";

fn numbered_lines() -> Vec<u8> {
    (0..120).map(|line| format!("line {line}: {}\n", line * line)).collect::<String>().into_bytes()
}

fn file(path: &str, content: &[u8]) -> ArchiveEntry {
    let node = ArchiveNode::File {
        mode: 0o644,
        bytes: u64::try_from(content.len()).unwrap(),
        digest: Sha256Digest::hash_bytes(content),
    };
    ArchiveEntry { path: path.to_owned(), node }
}

fn folder(path: &str) -> ArchiveEntry {
    ArchiveEntry { path: path.to_owned(), node: ArchiveNode::Directory { mode: 0o755 } }
}

/// One entry to write: name, method, packed bytes, unpacked size and Unix mode.
struct Packed<'a> {
    name: &'a str,
    method: u16,
    bytes: Vec<u8>,
    unpacked: usize,
    mode: u32,
}

fn stored<'a>(name: &'a str, content: &[u8]) -> Packed<'a> {
    Packed { name, method: STORED, bytes: content.to_vec(), unpacked: content.len(), mode: 0o100_644 }
}

fn zip(entries: &[Packed<'_>]) -> Vec<u8> {
    let short = |value: usize| u16::try_from(value).unwrap().to_le_bytes();
    let long = |value: usize| u32::try_from(value).unwrap().to_le_bytes();
    let (mut out, mut directory) = (Vec::new(), Vec::new());
    for entry in entries {
        let local = out.len();
        out.extend(LOCAL_ENTRY.to_le_bytes());
        out.extend([20, 0, 0, 0]);
        out.extend(entry.method.to_le_bytes());
        out.extend([0; 8]);
        out.extend([long(entry.bytes.len()), long(entry.unpacked)].concat());
        out.extend([short(entry.name.len()), short(0)].concat());
        out.extend(entry.name.as_bytes());
        out.extend(&entry.bytes);
        directory.extend(DIRECTORY_ENTRY.to_le_bytes());
        directory.extend([20, 3, 20, 0, 0, 0]);
        directory.extend(entry.method.to_le_bytes());
        directory.extend([0; 8]);
        directory.extend([long(entry.bytes.len()), long(entry.unpacked)].concat());
        directory.extend([short(entry.name.len()), short(0), short(0), short(0), short(0)].concat());
        directory.extend((entry.mode << 16).to_le_bytes());
        directory.extend(long(local));
        directory.extend(entry.name.as_bytes());
    }
    let start = out.len();
    out.extend(&directory);
    out.extend(END_OF_DIRECTORY.to_le_bytes());
    out.extend([0; 4]);
    out.extend([short(entries.len()), short(entries.len())].concat());
    out.extend([long(directory.len()), long(start)].concat());
    out.extend([0; 2]);
    out
}

/// `packages/ui-mac/resources/catalog-v2/`: the payloads alpha-web packed for the preinstall seed.
#[test]
fn every_shipped_seed_payload_reads_as_the_tree_its_definition_signs() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packages/ui-mac/resources/catalog-v2");
    let seed: Value = serde_json::from_slice(&std::fs::read(root.join("preinstall-seed.json")).unwrap()).unwrap();
    let packages = seed["packages"].as_array().unwrap();
    assert!(!packages.is_empty());
    for package in packages {
        let tree: Vec<ArchiveEntry> = package["manifest"]["tree"]
            .as_array()
            .unwrap()
            .iter()
            .map(|node| {
                let path = node["path"].as_str().unwrap().to_owned();
                let mode = u32::try_from(node["mode"].as_u64().unwrap()).unwrap();
                let node = match node["kind"].as_str().unwrap() {
                    "directory" => ArchiveNode::Directory { mode },
                    "file" => ArchiveNode::File {
                        mode,
                        bytes: node["bytes"].as_u64().unwrap(),
                        digest: Sha256Digest::parse_prefixed(node["digest"].as_str().unwrap()).unwrap(),
                    },
                    other => panic!("{other}"),
                };
                ArchiveEntry { path, node }
            })
            .collect();
        let zip = std::fs::read(root.join(package["zipRelPath"].as_str().unwrap())).unwrap();
        let files = read_package_archive(&zip, &tree).unwrap();
        let listed = tree.iter().filter(|entry| matches!(entry.node, ArchiveNode::File { .. })).count();
        assert_eq!(files.len(), listed, "{}", package["id"]);
    }
}

#[test]
fn deflated_entries_unpack_to_exactly_the_signed_size() {
    let lines = numbered_lines();
    let deflated = |name, text: &str, unpacked| Packed {
        name,
        method: DEFLATED,
        bytes: decode_base64(text).unwrap(),
        unpacked,
        mode: 0o100_644,
    };
    let short = b"abcabcabcabcabcabc-abc";
    let archive = zip(&[deflated("a/lines.txt", DYNAMIC, lines.len()), deflated("short", FIXED, short.len())]);
    let tree = [folder("a"), file("a/lines.txt", &lines), file("short", short)];
    let files = read_package_archive(&archive, &tree).unwrap();
    assert_eq!(files["a/lines.txt"], lines);
    assert_eq!(files["short"], short);

    // The directory may claim the signed size while the stream goes on: unpacking stops there.
    let packed = decode_base64(DYNAMIC).unwrap();
    assert_eq!(inflate(&packed, lines.len()).as_deref(), Some(lines.as_slice()));
    assert_eq!(inflate(&packed, lines.len() - 1), None);
    for cut in 0..packed.len() {
        assert_eq!(inflate(&packed[..cut], lines.len()), None, "a truncated stream is never a result ({cut})");
    }
}

#[test]
fn an_archive_that_is_not_exactly_the_signed_tree_is_refused() {
    let tree = [folder("docs"), file("docs/a.md", b"alpha")];
    assert!(read_package_archive(&zip(&[stored("docs/a.md", b"alpha")]), &tree).is_ok());

    let unexpected = |name: &str| ArchiveRefusal::UnexpectedEntry(name.to_owned());
    for name in ["extra.md", "../a.md", "/docs/a.md", "docs/./a.md", "docs\\a.md", "C:/a.md", "docs/a.md/", "docs"] {
        let archive = zip(&[stored("docs/a.md", b"alpha"), stored(name, b"alpha")]);
        assert_eq!(read_package_archive(&archive, &tree), Err(unexpected(name)), "{name}");
    }
    let repeated = zip(&[stored("docs/a.md", b"alpha"), stored("docs/a.md", b"alpha")]);
    assert_eq!(read_package_archive(&repeated, &tree), Err(unexpected("docs/a.md")));
    let link = Packed { mode: SYMBOLIC_LINK | 0o777, ..stored("docs/a.md", b"alpha") };
    assert_eq!(read_package_archive(&zip(&[link]), &tree), Err(unexpected("docs/a.md")));

    let mismatch = ArchiveRefusal::ContentMismatch(String::from("docs/a.md"));
    for content in [b"alphA".as_slice(), b"alpha!", b""] {
        assert_eq!(read_package_archive(&zip(&[stored("docs/a.md", content)]), &tree), Err(mismatch.clone()));
    }
    let missing = |path: &str| Err(ArchiveRefusal::MissingEntry(path.to_owned()));
    assert_eq!(read_package_archive(&zip(&[]), &tree), missing("docs"));
    let bare = [folder("empty"), file("a.md", b"alpha")];
    assert_eq!(read_package_archive(&zip(&[stored("a.md", b"alpha")]), &bare), missing("empty"));

    let other = Packed { method: 12, ..stored("docs/a.md", b"alpha") };
    assert_eq!(read_package_archive(&zip(&[other]), &tree), Err(ArchiveRefusal::Unsupported));
    let whole = zip(&[stored("docs/a.md", b"alpha")]);
    for cut in 0..whole.len() {
        assert_eq!(read_package_archive(&whole[..cut], &tree), Err(ArchiveRefusal::Malformed), "{cut}");
    }
}
