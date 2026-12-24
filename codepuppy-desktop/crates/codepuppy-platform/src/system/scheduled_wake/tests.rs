//! The jobs of these tests have a label of their own and are written down in a folder of their own. The
//! system has them until the test ends, however it does.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;

fn name(name: &str) -> WakeName {
    WakeName::new(name).unwrap()
}

fn at(hour: u8, minute: u8) -> WakeTimes {
    WakeTimes::At(vec![WakeTime { month: None, day: None, weekday: None, hour, minute }])
}

#[test]
fn a_job_is_written_down_as_the_system_reads_it() {
    let times = vec![
        WakeTime { month: Some(12), day: Some(24), weekday: None, hour: 7, minute: 5 },
        WakeTime { month: None, day: None, weekday: Some(6), hour: 0, minute: 0 },
        WakeTime { month: None, day: None, weekday: Some(0), hour: 23, minute: 59 },
    ];
    let mut job = WakeJob {
        name: name("daily"),
        program: PathBuf::from("/A & B/<Code> Puppy"),
        arguments: vec![String::from("--scheduled-wake")],
        times: WakeTimes::At(times),
    };
    let written = plist(&job, "app.wake.daily", "app").unwrap();
    for part in [
        "<key>Label</key><string>app.wake.daily</string>",
        "<key>AssociatedBundleIdentifiers</key><string>app</string>",
        "<array><string>/A &amp; B/&lt;Code&gt; Puppy</string><string>--scheduled-wake</string></array>",
        "<dict><key>Month</key><integer>12</integer><key>Day</key><integer>24</integer><key>Hour</key>",
        "<dict><key>Weekday</key><integer>0</integer><key>Hour</key><integer>0</integer>",
        "<dict><key>Weekday</key><integer>1</integer><key>Hour</key><integer>23</integer>",
    ] {
        assert!(written.contains(part), "{part} is not in {written}");
    }
    job.times = WakeTimes::Every { minutes: 5 };
    assert!(plist(&job, "l", "app").unwrap().contains("<key>StartInterval</key><integer>300</integer>"));
    for refused in ["", "a/b", "a b", "../x", "名"] {
        assert_eq!(WakeName::new(refused), None, "{refused}");
    }
}

/// As `launchctl print-disabled` of macOS 26.3 prints it, and an older one.
#[test]
fn a_job_the_user_turned_off_is_told_from_one_that_failed() {
    let listed = "\tdisabled services = {\n\t\t\"app.wake.daily\" => disabled\n\t\t\"app.wake.day\" => enabled\n\
                  \t\t\"app.wake.old\" => true\n\t\t\"app.wake.older\" => false\n\t}\n";
    let disabled = |label: &str| is_disabled(listed, label);
    assert!(disabled("app.wake.daily") && disabled("app.wake.old"));
    assert!(!disabled("app.wake.day") && !disabled("app.wake.older") && !disabled("app.wake"));
}

#[cfg(target_os = "macos")]
mod launchd {
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::single_instance::claim_instance;

    /// What tells the program of a job, which is this test, the folder it notes things in.
    const FOLDER: &str = "wake-folder:";
    const PATIENCE: Duration = Duration::from_secs(30);

    /// A folder with the jobs of an application of its own, and what their programs noted.
    struct Computer {
        folder: PathBuf,
        wakes: LaunchdWakes,
    }

    impl Computer {
        fn new(test: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let unique = format!("{test}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
            let folder = std::env::temp_dir().join(format!("cp-wake-{unique}"));
            fs::create_dir_all(folder.join("root")).unwrap();
            fs::create_dir_all(folder.join("agents")).unwrap();
            Self::at(folder, &format!("com.tide.codepuppy.adapter-check.{unique}"))
        }

        fn at(folder: PathBuf, application: &str) -> Self {
            let wakes = LaunchdWakes::new(application, folder.join("agents"));
            Self { folder, wakes }
        }

        /// A job whose program is this test, which goes on in [`the_program_of_a_job`].
        fn job(&self, times: WakeTimes) -> WakeJob {
            let program = "system::scheduled_wake::tests::launchd::the_program_of_a_job";
            let folder = format!("{FOLDER}{}:{}", self.wakes.application, self.folder.display());
            WakeJob {
                name: name("due"),
                program: std::env::current_exe().unwrap(),
                arguments: ["--exact", program, &folder].map(String::from).to_vec(),
                times,
            }
        }

        fn service(&self) -> String {
            format!("{}/{}", self.wakes.domain().unwrap(), self.wakes.label(&name("due")))
        }

        /// Has the system start the job now, as it does when it is due.
        fn is_due(&self) {
            assert!(self.wakes.ask(["kickstart", &self.service()]).unwrap().succeeded);
        }

        fn note(&self, what: &str, text: &str) {
            fs::write(self.folder.join(format!("{what}.{}", std::process::id())), text).unwrap();
        }

        /// What processes noted as `what`, by their pid.
        fn noted(&self, what: &str) -> Vec<(u32, String)> {
            let notes = fs::read_dir(&self.folder).unwrap().filter_map(|note| {
                let path = note.unwrap().path();
                let pid = path.file_name()?.to_str()?.strip_prefix(what)?.strip_prefix('.')?.parse().ok()?;
                Some((pid, fs::read_to_string(&path).ok()?))
            });
            notes.collect()
        }

        fn until(&self, what: &str, holds: impl Fn(&Self) -> bool) {
            let until = Instant::now() + PATIENCE;
            while !holds(self) {
                assert!(
                    Instant::now() < until,
                    "{what}: {:?}",
                    fs::read_dir(&self.folder).unwrap().collect::<Vec<_>>()
                );
                thread::sleep(Duration::from_millis(10));
            }
        }
    }

    impl Drop for Computer {
        fn drop(&mut self) {
            self.wakes.remove(&name("due")).ok();
            fs::write(self.folder.join("end"), "").ok();
            for (pid, _) in self.noted("host") {
                signal("-CONT", pid);
                let until = Instant::now() + PATIENCE;
                while runs(pid) && Instant::now() < until {
                    thread::sleep(Duration::from_millis(10));
                }
            }
            fs::remove_dir_all(&self.folder).ok();
        }
    }

    fn signal(signal: &str, pid: u32) -> bool {
        let sent = Command::new("/bin/kill").args([signal, &pid.to_string()]).stderr(Stdio::null()).status();
        sent.unwrap().success()
    }

    fn runs(pid: u32) -> bool {
        signal("-0", pid)
    }

    /// No test by itself: what the jobs of the tests below start. It is an application without a window that
    /// acts on the wakes brought to it until it is told to end.
    #[test]
    fn the_program_of_a_job() {
        let Some(told) = std::env::args().find_map(|word| word.strip_prefix(FOLDER).map(str::to_owned)) else {
            return;
        };
        let (application, folder) = told.split_once(':').unwrap();
        let computer = std::mem::ManuallyDrop::new(Computer::at(PathBuf::from(folder), application));
        if computer.wakes.step_out_of_job().unwrap() {
            std::process::exit(0);
        }
        let claim = claim_instance(&computer.folder.join("root"), &wake_launch(), Duration::from_secs(1)).unwrap();
        if let Some(code) = wake_exit_code(&claim) {
            computer.note("ended", &code.to_string());
            std::process::exit(code.into());
        }
        let InstanceClaim::First(instance) = claim else { panic!("{claim:?}") };
        computer.note("host", "");
        let until = Instant::now() + PATIENCE;
        let mut taken = 0;
        while !computer.folder.join("end").exists() && Instant::now() < until {
            for arrived in instance.take_launches() {
                assert_eq!(arrived.launch, wake_launch());
                taken += 1;
                computer.note("taken", &taken.to_string());
                // The program that brought it waits for this.
                arrived.receipt.acted();
            }
            thread::sleep(Duration::from_millis(5));
        }
        std::process::exit(0);
    }

    #[test]
    fn a_wake_runs_as_the_one_process_or_goes_to_it_and_outlives_its_job() {
        let computer = Computer::new("runs");
        let wakes = &computer.wakes;
        assert_eq!(wakes.registered(), Ok(Vec::new()));
        wakes.register(&computer.job(at(3, 17))).unwrap();
        let armed = Ok(vec![RegisteredWake { name: name("due"), state: WakeState::Armed }]);
        assert_eq!(wakes.registered(), armed);
        let system = || wakes.ask(["print", &computer.service()]).unwrap().text;
        assert!(system().contains("\"Minute\" => 17") && system().contains("\"Hour\" => 3"), "{}", system());

        // Nobody runs: the wake is the application, without a window.
        computer.is_due();
        computer.until("it runs", |computer| computer.noted("host").len() == 1);
        let (host, _) = computer.noted("host")[0].clone();

        // Its plan changes while it runs, which is the end of the job and not of the application.
        wakes.register(&computer.job(at(4, 18))).unwrap();
        assert!(system().contains("\"Minute\" => 18") && !system().contains("\"Minute\" => 17"), "{}", system());
        assert_eq!(wakes.registered(), armed);
        thread::sleep(Duration::from_millis(300));
        assert!(runs(host), "the wake ended with the job it came from");

        // The next wake goes to it.
        computer.is_due();
        computer.until("it has the wake", |computer| computer.noted("taken") == [(host, String::from("1"))]);
        computer.until("the other ended", |computer| computer.noted("ended").iter().any(|(_, code)| code == "0"));

        // It hangs: the next one does not become a second one beside it. The system holds a job back that was
        // started a moment ago, but for one that was replaced.
        wakes.register(&computer.job(at(5, 19))).unwrap();
        assert!(signal("-STOP", host));
        computer.is_due();
        computer.until("it gave up", |computer| computer.noted("ended").iter().any(|(_, code)| code == "75"));
        assert!(signal("-CONT", host));
        assert_eq!(computer.noted("host").len(), 1);

        wakes.remove(&name("due")).unwrap();
        assert_eq!(wakes.registered(), Ok(Vec::new()));
        assert!(!wakes.is_loaded(&wakes.label(&name("due"))).unwrap());
        assert_eq!(fs::read_dir(computer.folder.join("agents")).unwrap().count(), 0);
        assert_eq!(wakes.remove(&name("due")), Ok(()), "what is not there is removed");
        assert!(runs(host));
    }

    /// The jobs of `computer` on a system that refuses one with 4:18 as launchd does, whatever its reason.
    fn refusing(computer: &Computer, turned_off: bool) -> LaunchdWakes {
        let label = computer.wakes.label(&name("due"));
        let program = computer.folder.join(format!("launchctl-{turned_off}"));
        let listed = if turned_off { format!("\t\t\"{label}\" => disabled") } else { String::new() };
        let script = format!(
            "#!/bin/sh\ncase \"$1\" in\n\
             bootstrap) if grep -q '<integer>18<' \"$3\"; then echo 'Bootstrap failed: 5: Input/output error' >&2; exit 5; fi;;\n\
             print-disabled) echo '{listed}'; exit 0;;\nesac\nexec /bin/launchctl \"$@\"\n"
        );
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        LaunchdWakes { launchctl: program, ..computer.wakes.clone() }
    }

    #[test]
    fn a_job_the_system_cannot_have_says_why_and_leaves_the_one_there_was() {
        let computer = Computer::new("refused");
        let (wakes, agents) = (&computer.wakes, computer.folder.join("agents"));
        let first = computer.job(at(3, 17));
        wakes.register(&first).unwrap();
        let written = fs::read(wakes.file(&wakes.label(&first.name))).unwrap();
        let system = || wakes.ask(["print", &computer.service()]).unwrap().text;

        let gone = WakeJob { program: PathBuf::from("/nowhere/Code Puppy"), ..computer.job(at(4, 18)) };
        assert_eq!(wakes.register(&gone), Err(SystemFailure::Gone));
        // The system refuses the first job it is given and tells no reason, but for the list of those the user
        // turned off.
        for (turned_off, failure) in [(true, SystemFailure::NotPermitted), (false, SystemFailure::Unknown)] {
            let refusing = refusing(&computer, turned_off);
            assert_eq!(refusing.register(&computer.job(at(4, 18))), Err(failure));
            assert_eq!(wakes.registered().unwrap()[0].state, WakeState::Armed);
        }
        fs::set_permissions(&agents, fs::Permissions::from_mode(0o500)).unwrap();
        let refused = wakes.register(&computer.job(at(4, 18)));
        fs::set_permissions(&agents, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(refused, Err(SystemFailure::NotPermitted));

        assert_eq!(fs::read(wakes.file(&wakes.label(&first.name))).unwrap(), written);
        assert!(system().contains("\"Minute\" => 17"), "{}", system());
    }
}
