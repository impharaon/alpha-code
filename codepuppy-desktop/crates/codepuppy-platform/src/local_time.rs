//! How far the clock on the wall is ahead of UTC. The standard library does not know it, so the operating
//! system is asked. That takes a moment: never on the thread that draws.

use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use crate::subprocess::{ToolRun, run};

const PATIENCE: Duration = Duration::from_secs(5);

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
}
