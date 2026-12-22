//! A clip on this computer as a video question needs it: its bytes, and how long it lasts.

use std::io::Read;
use std::path::Path;

use crate::fs_identity::{ContainmentError, open_contained_file, resolve_contained_file};

/// Reads the file `path` of the project in `directory`: relative to it, or absolute and inside it.
/// `None` in place of a file larger than `limit`.
pub fn project_clip(directory: &Path, path: &str, limit: u64) -> Result<Option<Vec<u8>>, ContainmentError> {
    if !directory.is_absolute() {
        return Err(ContainmentError::Outside);
    }
    let path = Path::new(path);
    let found = resolve_contained_file(directory, path.strip_prefix(directory).unwrap_or(path))?;
    let (file, _) = open_contained_file(&found)?;
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    Ok((u64::try_from(bytes.len()).is_ok_and(|size| size <= limit)).then_some(bytes))
}

/// How long `clip` lasts, as the header of its movie says (ISO/IEC 14496-12: `moov`/`mvhd`). `None`
/// for a file of another family than MP4 and QuickTime, and for one without a length.
pub fn duration_ms(clip: &[u8]) -> Option<u64> {
    let header = content_of(content_of(clip, *b"moov")?, *b"mvhd")?;
    let number = |at: usize, bytes: usize| {
        let field = header.get(at..at + bytes)?;
        Some(field.iter().fold(0_u64, |value, byte| value << 8 | u64::from(*byte)))
    };
    let (timescale, duration) = match header.first()? {
        0 => (number(12, 4)?, number(16, 4).filter(|length| *length != u64::from(u32::MAX))?),
        1 => (number(20, 4)?, number(24, 8).filter(|length| *length != u64::MAX)?),
        _ => return None,
    };
    let millis = u128::from(duration) * 1000 / u128::from(Some(timescale).filter(|scale| *scale > 0)?);
    u64::try_from(millis).ok().filter(|millis| *millis > 0)
}

/// The content of the first box named `kind` among `boxes`.
fn content_of(mut boxes: &[u8], kind: [u8; 4]) -> Option<&[u8]> {
    loop {
        let size = u32::from_be_bytes(boxes.get(0..4)?.try_into().ok()?);
        let named: [u8; 4] = boxes.get(4..8)?.try_into().ok()?;
        let (head, size) = match size {
            0 => (8, boxes.len()),
            1 => (16, usize::try_from(u64::from_be_bytes(boxes.get(8..16)?.try_into().ok()?)).ok()?),
            size => (8, usize::try_from(size).ok()?),
        };
        let content = boxes.get(head..size)?;
        if named == kind {
            return Some(content);
        }
        boxes = boxes.get(size..)?;
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// `packages/gateway/test/fixtures/video-understanding/sample.mp4` of alpha-platform, which
    /// `ffprobe` says lasts 0.04 s (`platform-sample.provenance.json`).
    const SAMPLE: &[u8] =
        include_bytes!("../../../../../../packages/ui-mac/src/main/fixtures/video/platform-sample.mp4");

    #[test]
    fn a_clip_lasts_as_long_as_its_movie_header_says() {
        assert_eq!(duration_ms(SAMPLE), Some(40));
        // A header whose times take 64 bits, behind a box whose size does.
        let movie = |fields: &[u8]| {
            let wide = [&[0, 0, 0, 1][..], b"free", &17_u64.to_be_bytes(), &[0]].concat();
            let header = [&(8 + fields.len() as u32).to_be_bytes()[..], b"mvhd", fields].concat();
            [&wide[..], &(8 + header.len() as u32).to_be_bytes(), b"moov", &header].concat()
        };
        let long = [&[1, 0, 0, 0][..], &[0; 16], &600_u32.to_be_bytes(), &(600_u64 * 90).to_be_bytes()].concat();
        assert_eq!(duration_ms(&movie(&long)), Some(90_000));
        let unknown = [&[0; 12][..], &1000_u32.to_be_bytes(), &u32::MAX.to_be_bytes()].concat();
        let timeless = [&[0; 16][..], &40_u32.to_be_bytes()].concat();
        for unreadable in [&movie(&unknown)[..], &movie(&timeless), &SAMPLE[..SAMPLE.len() / 2], b"RIFF", b""] {
            assert_eq!(duration_ms(unreadable), None);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_clip_is_only_read_inside_its_project() {
        let folder = std::env::temp_dir().join(format!("cp-clip-{}", std::process::id()));
        std::fs::remove_dir_all(&folder).ok();
        std::fs::create_dir_all(folder.join("project")).unwrap();
        let project = std::fs::canonicalize(folder.join("project")).unwrap();
        std::fs::write(folder.join("away.mp4"), b"away").unwrap();
        std::fs::write(project.join("a.mp4"), b"clip").unwrap();
        std::os::unix::fs::symlink(folder.join("away.mp4"), project.join("link.mp4")).unwrap();
        let inside = project.join("a.mp4");
        let away = std::fs::canonicalize(folder.join("away.mp4")).unwrap();
        for (path, read) in [
            ("a.mp4", Ok(Some(b"clip".to_vec()))),
            (inside.to_str().unwrap(), Ok(Some(b"clip".to_vec()))),
            ("gone.mp4", Err(ContainmentError::Missing)),
            ("link.mp4", Err(ContainmentError::Outside)),
            ("../away.mp4", Err(ContainmentError::Outside)),
            (away.to_str().unwrap(), Err(ContainmentError::Outside)),
        ] {
            assert_eq!(project_clip(&project, path, 4), read, "{path}");
        }
        assert_eq!(project_clip(&project, "a.mp4", 3), Ok(None));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
