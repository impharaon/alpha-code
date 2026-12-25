//! Which version of the operating system this is.

/// Where macOS says it.
const MACOS: &str = "/System/Library/CoreServices/SystemVersion.plist";

/// The version as the system names it, `15.3.1`. `None` for a system that does not say it there.
pub fn system_version() -> Option<String> {
    version_in(&std::fs::read_to_string(MACOS).ok()?)
}

fn version_in(said: &str) -> Option<String> {
    let (_, after) = said.split_once("<key>ProductVersion</key>")?;
    let (_, after) = after.split_once("<string>")?;
    let (version, _) = after.split_once("</string>")?;
    Some(version.trim().to_owned()).filter(|version| !version.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines macOS 15.3.1 has there.
    const SAID: &str = "<plist version=\"1.0\"><dict>\n\t<key>ProductBuildVersion</key>\n\t<string>24D70</string>\n\t\
        <key>ProductUserVisibleVersion</key>\n\t<string>15.3.1</string>\n\t<key>ProductVersion</key>\n\t\
        <string>15.3.1</string>\n\t<key>iOSSupportVersion</key>\n\t<string>18.3</string>\n</dict></plist>";

    #[test]
    fn the_version_is_the_one_of_the_product_and_not_of_the_build() {
        assert_eq!(version_in(SAID).as_deref(), Some("15.3.1"));
        assert_eq!(version_in("<key>ProductVersion</key><string></string>"), None);
        assert_eq!(version_in("something else"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn this_system_says_its_version() {
        let version = system_version().unwrap_or_default();
        assert!(version.split('.').all(|part| part.parse::<u32>().is_ok()), "{version}");
    }
}
