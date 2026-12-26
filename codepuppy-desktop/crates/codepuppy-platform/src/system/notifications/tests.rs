//! Nothing here is ever shown: the user of this computer would be asked for the permission first. The
//! system is asked by a copy of this program in a bundle with an identifier of its own, and only for what it
//! says without asking anybody.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;

fn targets() -> [NotificationTarget; 4] {
    [
        NotificationTarget::Chat { session: SessionId::new("ses_1").unwrap(), folder: None },
        NotificationTarget::Chat {
            session: SessionId::new("ses_2").unwrap(),
            folder: Some(CanonicalDirectory::new("/Users/me/日报").unwrap()),
        },
        NotificationTarget::Run {
            automation: AutomationId::new("daily").unwrap(),
            run: AutomationRunId::new("auto-daily-1").unwrap(),
        },
        NotificationTarget::Page(NotificationPage::Account),
    ]
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
fn a_click_says_what_the_notification_was_about() {
    use rune_notify::Click;
    let click = |info: Vec<(String, String)>| center::target_of(&Click { id: String::from("n"), info });
    for target in targets() {
        let notice = Notice {
            id: String::from("n"),
            title: String::from("⏱ 日报"),
            body: String::from("已完成"),
            group: Some(String::from("automations")),
            sound: true,
            target: target.clone(),
        };
        let posted = center::as_posted(&notice);
        // The system hands back what it was given, in an order of its own.
        let mut info: Vec<(String, String)> =
            target.written().into_iter().map(|(key, value)| (key.to_owned(), value.to_owned())).collect();
        let written = info.iter().fold(
            rune_notify::Notification::new("n", "⏱ 日报").body("已完成").sound(true).group("automations"),
            |posted, (key, value)| posted.info(key.as_str(), value.as_str()),
        );
        assert_eq!(posted, written);
        info.reverse();
        assert_eq!(click(info), Some(target));
    }
    let pair = |key: &str, value: &str| (key.to_owned(), value.to_owned());
    assert_eq!(click(Vec::new()), None);
    assert_eq!(click(vec![pair(KIND, "chat")]), None);
    assert_eq!(click(vec![pair(KIND, "run"), pair(NAME, "auto-daily-1")]), None, "a run of nothing");
    assert_eq!(click(vec![pair(KIND, "window"), pair(NAME, "1")]), None);
    assert_eq!(click(vec![pair(KIND, "page"), pair(NAME, "../elsewhere")]), None, "no page of the window");
}

#[test]
fn one_the_user_was_never_asked_about_is_not_said_to_be_shown() {
    let asked = |permission| posted(permission, || true);
    assert_eq!(asked(NotificationPermission::NotAsked), Ok(Posted::WaitsForPermission));
    assert_eq!(asked(NotificationPermission::Allowed), Ok(Posted::Shown));
    assert_eq!(asked(NotificationPermission::Quiet), Ok(Posted::Shown));
    let denied = posted(NotificationPermission::Denied, || panic!("the system was handed one"));
    assert_eq!(denied, Err(SystemFailure::NotPermitted));
    assert_eq!(posted(NotificationPermission::Allowed, || false), Err(SystemFailure::Unknown));
}

#[test]
fn a_program_that_is_no_application_has_none_and_says_so() {
    let notifications = SystemNotifications::new("com.tide.codepuppy.adapter-check", "Check", drop).unwrap();
    let [target, ..] = targets();
    let notice =
        Notice { id: String::from("n"), title: String::new(), body: String::new(), group: None, sound: false, target };
    assert_eq!(notifications.permission(), Err(SystemFailure::Unsupported));
    assert_eq!(notifications.post(&notice), Err(SystemFailure::Unsupported));
    assert_eq!(notifications.remove(&["n"]), Err(SystemFailure::Unsupported));
    let answered = Box::new(|permission| panic!("nobody was asked: {permission:?}"));
    assert_eq!(notifications.ask(answered), Err(SystemFailure::Unsupported));
}

#[cfg(target_os = "macos")]
mod in_a_bundle {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use super::*;

    const ROLE: &str = "CODEPUPPY_NOTIFICATIONS_CHECK";
    const IDENTIFIER: &str = "com.tide.codepuppy.adapter-check.notify";

    /// The part the copy in the bundle plays.
    #[test]
    fn asks_the_system() {
        if std::env::var_os(ROLE).is_none() {
            return;
        }
        let notifications = SystemNotifications::new(IDENTIFIER, "Check", drop).unwrap();
        println!("permission {:?}", notifications.permission());
        println!("remove {:?}", notifications.remove(&["never-posted"]));
    }

    #[test]
    fn an_application_hears_from_the_system_that_nobody_was_asked_yet() {
        let root = std::env::temp_dir().join(format!("codepuppy-notify-{}", std::process::id()));
        let app = root.join("Check.app");
        let program = app.join("Contents/MacOS/Check");
        fs::create_dir_all(program.parent().unwrap()).unwrap();
        fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let entry = |key: &str, value: &str| format!("<key>{key}</key><string>{value}</string>");
        let entries = [
            entry("CFBundleIdentifier", IDENTIFIER),
            entry("CFBundleExecutable", "Check"),
            entry("CFBundlePackageType", "APPL"),
            String::from("<key>LSUIElement</key><true/>"),
        ];
        let plist = format!("<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>{}</dict></plist>", entries.concat());
        fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        let sign = |app: &Path| Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(app).output();
        assert!(sign(&app).unwrap().status.success());
        let mut asked = Command::new(&program);
        let asked = asked.args(["asks_the_system", "--nocapture"]).env(ROLE, "1").output().unwrap();
        fs::remove_dir_all(&root).unwrap();
        let said = String::from_utf8_lossy(&asked.stdout);
        assert!(said.contains("permission Ok(NotAsked)"), "{said}{}", String::from_utf8_lossy(&asked.stderr));
        assert!(said.contains("remove Ok(())"), "{said}");
    }
}
