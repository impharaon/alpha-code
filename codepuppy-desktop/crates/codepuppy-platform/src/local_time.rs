//! How far the clock on the wall is ahead of UTC. The standard library does not know it, so the operating
//! system is asked. That takes a moment: never on the thread that draws.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use codepuppy_contracts::primitives::UtcTimestamp;

use crate::subprocess::{ToolRun, run};

const PATIENCE: Duration = Duration::from_secs(5);

/// How far it is ahead at each of `moments`, in minutes: the summer may have ended between two of them. `None`
/// when the operating system does not say it.
pub(crate) fn local_offsets_at(moments: &[UtcTimestamp]) -> Option<Vec<i16>> {
    offsets_in("", moments)
}

/// The same after `first`, which a test sets a place with.
#[cfg(unix)]
fn offsets_in(first: &str, moments: &[UtcTimestamp]) -> Option<Vec<i16>> {
    if moments.is_empty() {
        return Some(Vec::new());
    }
    // It takes one moment at a time.
    let date = if cfg!(target_os = "macos") { r#"/bin/date -r "$at" +%z"# } else { r#"/bin/date -d "@$at" +%z"# };
    let each = format!("{first}for at; do {date} || exit; done");
    let args = [String::from("-c"), each, String::from("date")].into_iter().chain(moments.iter().map(seconds));
    let args = args.map(OsString::from).collect();
    let stdout_cap = 16 * moments.len();
    let tool = ToolRun { program: Path::new("/bin/sh"), args, stdin: Vec::new(), timeout: PATIENCE, stdout_cap };
    offsets(std::str::from_utf8(&run(tool).ok()?.stdout).ok()?, moments.len())
}

/// The same after `first`, which a test sets a place with.
#[cfg(windows)]
fn offsets_in(first: &str, moments: &[UtcTimestamp]) -> Option<Vec<i16>> {
    if moments.is_empty() {
        return Some(Vec::new());
    }
    let list = moments.iter().map(seconds).collect::<Vec<_>>().join(",");
    let local = "[DateTimeOffset]::FromUnixTimeSeconds($_).ToLocalTime().ToString('zzz')";
    let ask = format!("{first}@({list}) | ForEach-Object {{ {local} }}");
    let args = ["-NoProfile", "-NonInteractive", "-Command", &ask].map(OsString::from).to_vec();
    let program = &crate::subprocess::windows_system_tool(r"WindowsPowerShell\v1.0\powershell.exe");
    let stdout_cap = 16 * moments.len();
    let tool = ToolRun { program, args, stdin: Vec::new(), timeout: PATIENCE, stdout_cap };
    offsets(std::str::from_utf8(&run(tool).ok()?.stdout).ok()?, moments.len())
}

fn seconds(moment: &UtcTimestamp) -> String {
    moment.epoch_millis().div_euclid(1_000).to_string()
}

/// One in every line, `count` of them.
fn offsets(said: &str, count: usize) -> Option<Vec<i16>> {
    let offsets: Vec<i16> = said.lines().map(offset).collect::<Option<_>>()?;
    (offsets.len() == count).then_some(offsets)
}

/// The offset of now, in minutes; `None` when the operating system does not say it.
#[cfg(unix)]
pub(crate) fn local_offset_minutes() -> Option<i16> {
    let args = vec![OsString::from("+%z")];
    let tool = ToolRun { program: Path::new("/bin/date"), args, stdin: Vec::new(), timeout: PATIENCE, stdout_cap: 64 };
    offset(std::str::from_utf8(&run(tool).ok()?.stdout).ok()?)
}

/// The offset of now, in minutes; `None` when the operating system does not say it.
#[cfg(windows)]
pub(crate) fn local_offset_minutes() -> Option<i16> {
    let ask = "(Get-Date).ToString('zzz')";
    let args = ["-NoProfile", "-NonInteractive", "-Command", ask].map(OsString::from).to_vec();
    let program = &crate::subprocess::windows_system_tool(r"WindowsPowerShell\v1.0\powershell.exe");
    offset(
        std::str::from_utf8(
            &run(ToolRun { program, args, stdin: Vec::new(), timeout: PATIENCE, stdout_cap: 64 }).ok()?.stdout,
        )
        .ok()?,
    )
}

/// `+0800` or `+08:00`, in minutes.
fn offset(said: &str) -> Option<i16> {
    let said = said.trim();
    let (sign, digits) = match said.split_at_checked(1)? {
        ("+", digits) => (1, digits.replace(':', "")),
        ("-", digits) => (-1, digits.replace(':', "")),
        _ => return None,
    };
    let (hours, minutes) = digits.split_at_checked(2).filter(|_| digits.len() == 4)?;
    let (hours, minutes): (i16, i16) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours <= 14 && minutes < 60).then_some(sign * (hours * 60 + minutes))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_offset_is_what_the_operating_system_says() {
        for (said, minutes) in [
            ("+0800\n", Some(480)),
            ("-0330\n", Some(-210)),
            ("+05:45\r\n", Some(345)),
            ("+0000", Some(0)),
            ("", None),
            ("CST", None),
            ("+8", None),
            ("+9900", None),
            ("+时区", None),
        ] {
            assert_eq!(offset(said), minutes, "{said:?}");
        }
        assert!(local_offset_minutes().is_some());
    }

    #[test]
    fn every_moment_has_the_offset_of_its_own() {
        // Noon of the first of January, of July and of December 2026 in UTC, and one before the epoch.
        let moments = [1_767_268_800_123, 1_782_907_200_000, 1_796_126_400_000, -86_400_000];
        let moments = moments.map(UtcTimestamp::from_epoch_millis);
        let here = local_offsets_at(&moments).unwrap();
        assert_eq!((here.len(), here[0]), (4, here[2]), "a place is as far ahead in every winter");
        assert_eq!(local_offsets_at(&[]), Some(Vec::new()));
        #[cfg(unix)]
        assert_eq!(offsets_in("export TZ=America/New_York; ", &moments), Some(vec![-300, -240, -300, -300]));
        #[cfg(unix)]
        assert_eq!(offsets_in("export TZ=Asia/Shanghai; ", &moments), Some(vec![480; 4]));
        for (said, count) in [("+0800\n", 2), ("+0800\nCST\n", 2), ("", 1)] {
            assert_eq!(offsets(said, count), None, "{said:?}");
        }
    }
}
