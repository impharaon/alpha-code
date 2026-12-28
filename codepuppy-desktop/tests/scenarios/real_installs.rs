//! What a user has in their hands after they allowed an installation (U-38): the program is where their own terminal
//! puts it, and the next command, another chat, the terminal of the application and their own find it by its name.
//!
//! The package managers are real ones, copied from this computer into a home of the test, and so is everything between
//! the chat and them. Only what they fetch from is made here: a registry of npm and a tap of Homebrew. It takes the
//! packaged application (`CODEPUPPY_CANDIDATE_APP`), as an engine from its sources enters no fence.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/computer.rs"]
mod computer;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/home.rs"]
mod home;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/sockets.rs"]
mod sockets;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use codepuppy_contracts::permissions::PermissionTier;
use computer::*;
use support::*;

/// The user told npm of a folder of their own, which is not there yet.
#[test]
fn what_npm_installs_is_where_the_user_keeps_it_and_answers_to_its_name() {
    const NAME: &str = "what_npm_installs_is_where_the_user_keeps_it_and_answers_to_its_name";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        computer.node_in(&tools.join("node"), runtime);
        computer.npm_is_told(&format!("prefix={}/npm", tools.display()));
        computer.shells_start_with(&[tools.join("npm/bin"), tools.join("node/bin")], "");
    };
    on_a_computer(NAME, sets_up, |run| {
        let computer = run.computer;
        let npm = computer.home().join("tools/npm");
        // One card names it, and it works the first time.
        let said = run.command("npm i -g cp-tiny", ONCE);
        said.named("npm", "cp-tiny", &npm);
        said.is(1, &["cp-tiny: ready, call it by its name."]);
        run.everybody_finds("cp-tiny");
        // A package with a page for the manual, as many a tool has one.
        let said = run.command("npm i -g cp-manual", ONCE);
        said.is(1, &["cp-manual: ready"]);
        assert!(npm.join("share/man/man1/tool.1").exists(), "nobody can read its page");
        // What was opened was open for that alone.
        let planted = npm.join("bin/planted");
        run.command(&format!("touch '{}'", planted.display()), DENY);
        assert!(!planted.exists(), "any command writes where npm installs");

        run.writes_in_the_project();
        // What the project alone needs, and what runs once, asks nobody.
        run.command("npm install cp-local && npx cp-local", DENY).is(0, &["cp-local 1.0.0"]);
        run.command("npx -y cp-once", DENY).is(0, &["cp-once 1.0.0"]);

        // Off the network it says so, and the same again needs nobody's word and no restart.
        computer.unplug(true);
        run.command("npm i -g cp-other", ONCE).is(1, &["npm error", "No new program is there."]);
        computer.unplug(false);
        run.command("npm i -g cp-other", DENY).is(0, &["cp-other: ready"]);
        // Once it worked, that word is used up.
        run.command("npm i -g cp-other", ONCE).is(1, &["cp-other: ready"]);

        // A script of the package that fails, and a name nobody knows: the reason is that of npm.
        let reason = ["there is no compiler on this computer", "No new program is there."];
        run.command("npm i -g cp-broken", ONCE).is(1, &reason);
        run.command("npm i -g cp-broken", DENY).is(0, &reason);
        run.command("npm i -g cp-unknown", ONCE).is(1, &["404"]);

        // One that takes long goes on in the background, and the same is said of it at its end.
        let told = run.runs_in_the_background("npm i -g cp-seventh");
        assert!(told.contains("state=\"completed\"") && told.contains("cp-seventh: ready"), "{told}");

        // For good is for good, however the same is spelled, and the program may follow.
        run.command("npm i -g cp-third", ALWAYS).is(1, &["cp-third: ready"]);
        run.command("npm install --global cp-third", DENY).is(0, &["cp-third: ready"]);
        run.command("npm i -g cp-third && cp-third", DENY).is(0, &["cp-third 1.0.0", "cp-third: ready"]);
        // It is for that package alone.
        run.command("npm i -g cp-fourth", DENY);
        assert!(!npm.join("bin/cp-fourth").exists(), "nobody agreed to that one");

        // Stopped in the middle, it leaves nothing that stands in the way, and is asked about again.
        run.stops("npm i -g cp-stays", "sleep 86123");
        assert_eq!(run.command("npm i -g cp-stays", DENY).cards.len(), 1, "what the user stopped runs again");
        assert_eq!(run.were_cut_off(), 1);
        run.command("npm i -g cp-fifth cp-sixth", ONCE).is(1, &["cp-fifth: ready", "cp-sixth: ready"]);
    });
}

/// The user told npm of its folder by a variable, which a shell of theirs sets.
#[test]
fn npm_installs_where_the_variables_of_the_user_say() {
    const NAME: &str = "npm_installs_where_the_variables_of_the_user_say";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        computer.node_in(&tools.join("node"), runtime);
        computer.npm_is_told("");
        let told = format!("export NPM_CONFIG_PREFIX='{}/npm'", tools.display());
        computer.shells_start_with(&[tools.join("npm/bin"), tools.join("node/bin")], &told);
    };
    on_a_computer(NAME, sets_up, |run| {
        let npm = run.computer.home().join("tools/npm");
        let said = run.command("npm i -g cp-tiny", ONCE);
        said.named("npm", "cp-tiny", &npm);
        said.is(1, &["cp-tiny: ready"]);
        run.everybody_finds("cp-tiny");
    });
}

/// The folder of the programs is on no `PATH` of the user, or a program of the same name comes before.
#[test]
fn a_program_that_does_not_answer_to_its_name_is_told_with_its_path() {
    const NAME: &str = "a_program_that_does_not_answer_to_its_name_is_told_with_its_path";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        computer.node_in(&tools.join("node"), runtime);
        computer.npm_is_told(&format!("prefix={}/npm", tools.display()));
        script(&tools.join("mine/cp-other"), "#!/bin/sh\necho mine\n");
        computer.shells_start_with(&[tools.join("mine"), tools.join("node/bin")], "");
    };
    on_a_computer(NAME, sets_up, |run| {
        let tools = run.computer.home().join("tools");
        let path = |name: &str| tools.join("npm/bin").join(name).display().to_string();
        let said = run.command("npm i -g cp-tiny", ONCE);
        said.is(1, &["cp-tiny: this folder is not on the user's PATH", &path("cp-tiny")]);
        assert_eq!(run.computer.own("command -v cp-tiny").0, 1);
        // The chat finds it all the same.
        run.command("cp-tiny", DENY).is(0, &["cp-tiny 1.0.0"]);

        let mine = tools.join("mine/cp-other").display().to_string();
        let said = run.command("npm i -g cp-other", ONCE);
        said.is(1, &["cp-other: its name calls another program", &mine, &path("cp-other")]);
    });
}

/// The folder belongs to somebody else, as `/usr/local` often does.
#[test]
fn nobody_is_asked_to_open_a_folder_they_may_not_write() {
    const NAME: &str = "nobody_is_asked_to_open_a_folder_they_may_not_write";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let closed = computer.folder.join("closed");
        computer.node_in(&closed, runtime);
        computer.npm_is_told("");
        for folder in ["bin", "lib/node_modules"] {
            std::fs::set_permissions(closed.join(folder), Permissions::from_mode(0o555)).unwrap();
        }
        computer.shells_start_with(&[closed.join("bin")], "");
    };
    on_a_computer(NAME, sets_up, |run| {
        let closed = run.computer.folder.join("closed");
        let said = run.command("npm i -g cp-tiny", ONCE);
        said.named("npm", "cp-tiny", &closed);
        assert!(said.cards[0].contains("你的账号不能写入那里"), "{said:#?}");
        said.is(1, &["The user's account may not write to this folder."]);
        assert!(!said.told.contains("writable now"), "{said:#?}");
        // Neither for any other command, and what it comes back with says why.
        let said = run.command("touch /usr/share/cp-none.txt", ONCE);
        said.is(0, &["account on this computer has no right to write there"]);
        assert!(!said.told.contains("The system refused this write"), "{said:#?}");
    });
}

/// What Homebrew installs, and what the npm of its Node does.
#[test]
fn a_program_from_homebrew_answers_to_its_name() {
    const NAME: &str = "a_program_from_homebrew_answers_to_its_name";
    const MIRROR: &str = "https://mirror.example.invalid/bottles";
    let sets_up = |computer: &Computer, runtime: &Path| {
        computer.homebrew();
        computer.node_in(&computer.brew(), runtime);
        computer.npm_is_told("");
        computer.shells_start_with(&[computer.brew().join("bin")], &format!("export HOMEBREW_BOTTLE_DOMAIN={MIRROR}"));
    };
    on_a_computer(NAME, sets_up, |run| {
        let brew = run.computer.brew();
        let said = run.command("brew install cp/lab/cp-tiny", ONCE);
        said.named("brew", "cp/lab/cp-tiny", &brew);
        said.is(1, &["cp-tiny: ready, call it by its name."]);
        run.everybody_finds("cp-tiny");
        // It fetches from where the user's own does.
        run.command("brew config", DENY).is(0, &[MIRROR]);

        run.command("brew install cp/lab/cp-broken", ONCE).is(1, &["there is no compiler on this computer"]);
        run.command("brew install cp/lab/cp-broken", DENY).is(0, &["there is no compiler on this computer"]);
        run.stops("brew install cp/lab/cp-stays", "sleep 86123");
        assert_eq!(
            run.command("brew install cp/lab/cp-stays", DENY).cards.len(),
            1,
            "what the user stopped runs again"
        );
        assert_eq!(run.were_cut_off(), 1);

        // Written so that nobody but the shell can run it, it cannot install. That is said, with what does.
        let hidden = "if ! command -v cp-fifth; then brew install cp/lab/cp-fifth; fi";
        run.command(hidden, ONCE).is(1, &["brew stayed in the sandbox", "as a command of its own"]);
        assert!(!brew.join("bin/cp-fifth").exists());
        run.command("brew install cp/lab/cp-fifth", DENY).is(0, &["cp-fifth: ready"]);
        // What the user refuses is another thing: nothing runs, and that is the reason.
        let said = run.command("brew install cp/lab/cp-sixth", DENY);
        assert!(!brew.join("bin/cp-sixth").exists() && !said.told.contains("stayed in the sandbox"), "{said:#?}");
        said.is(1, &["The user declined this tool call"]);

        // Off the network it says so, and the same again needs nobody's word and no restart.
        run.computer.unplug(true);
        run.command("brew install cp/lab/cp-seventh", ONCE).is(1, &["cp-seventh", "No new program is there."]);
        run.computer.unplug(false);
        run.command("brew install cp/lab/cp-seventh", DENY).is(0, &["cp-seventh: ready"]);

        let said = run.command("npm i -g cp-manual", ONCE);
        said.named("npm", "cp-manual", &brew);
        said.is(1, &["cp-manual: ready"]);
        // The next one still runs outside the fence, where alone it can, also in the middle of a line.
        let line = "cd /tmp && brew install \"cp/lab/cp-other\" 2>&1 | tail -3; cp-other";
        run.command(line, ONCE).is(1, &["cp-other 1.0.0", "cp-other: ready"]);
        assert_eq!(run.computer.own("cp-other && cp-manual").1, "cp-other 1.0.0\ncp-manual 1.0.0\n");
        // What else brew does with packages asks nobody.
        run.command("brew upgrade cp/lab/cp-tiny && brew uninstall cp-tiny", DENY).is(0, &["Uninstalling"]);
        assert_eq!(run.computer.own("command -v cp-tiny").0, 1);
    });
}

/// The user switched the running of commands on. That is their word for where their own settings install, and for no
/// folder the command itself names (U-56).
#[test]
fn a_user_who_switched_commands_on_is_asked_only_for_a_folder_the_command_names() {
    const NAME: &str = "a_user_who_switched_commands_on_is_asked_only_for_a_folder_the_command_names";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        computer.node_in(&tools.join("node"), runtime);
        computer.npm_is_told(&format!("prefix={}/npm", tools.display()));
        computer.shells_start_with(&[tools.join("npm/bin"), tools.join("node/bin")], "");
        computer.switches_commands_on();
        write(&computer.home().join(".ssh/config"), b"");
        write(&computer.home().join(".config/opencode/opencode.json"), b"{}");
    };
    on_a_computer(NAME, sets_up, |run| {
        let computer = run.computer;
        let tools = computer.home().join("tools");
        run.command("npm i -g cp-tiny", DENY).is(0, &["cp-tiny: ready"]);
        run.command("npm uninstall -g cp-tiny", DENY).is(0, &["removed 1 package"]);

        for (told, package) in [("--prefix", "cp-other"), ("NPM_CONFIG_PREFIX", "cp-third")] {
            let folder = tools.join(package);
            let command = if told == "--prefix" {
                format!("npm i -g --prefix '{}' {package}", folder.display())
            } else {
                format!("{told}='{}' npm i -g {package}", folder.display())
            };
            // The card comes before anything ran, and a no is a no.
            let said = run.command(&command, DENY);
            said.asked_for(std::slice::from_ref(&folder));
            said.is(1, &["The user declined this tool call"]);
            assert!(!folder.exists() && computer.was_fetched(package) == 0, "it ran before anybody was asked");
            let said = run.command(&command, ONCE);
            said.asked_for(std::slice::from_ref(&folder));
            said.is(1, &[&folder.join("bin").join(package).display().to_string()]);
        }

        // Among the keys of the user it is a matter of high risk. What the engine starts from opens for nobody.
        let said = run.command("npm i -g --prefix ~/.ssh cp-fourth", DENY);
        said.asked_for(&[computer.home().join(".ssh")]);
        assert!(said.cards[0].contains("高风险"), "{said:#?}");
        run.command("npm i -g --prefix ~/.config/opencode cp-fourth", ONCE).is(0, &["npm error"]);
        for (folder, there) in [(".ssh", 1), (".config/opencode", 1)] {
            assert_eq!(std::fs::read_dir(computer.home().join(folder)).unwrap().count(), there, "{folder}");
        }
    });
}

/// What was installed in the user's own terminal is updated and removed after one card, which comes before the command
/// runs and not once it failed.
#[test]
fn the_folder_of_what_is_updated_or_removed_is_asked_for_before_that_runs() {
    const NAME: &str = "the_folder_of_what_is_updated_or_removed_is_asked_for_before_that_runs";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        computer.node_in(&tools.join("node"), runtime);
        computer.npm_is_told(&format!("prefix={}/npm", tools.display()));
        computer.shells_start_with(&[tools.join("npm/bin"), tools.join("node/bin")], "");
    };
    on_a_computer(NAME, sets_up, |run| {
        let computer = run.computer;
        let npm = computer.home().join("tools/npm");
        let (ended, said) = computer.own("npm i -g cp-tiny cp-other");
        assert_eq!(ended, 0, "{said}");
        run.writes_in_the_project();
        let said = run.command("echo run >> runs; npm update -g", ONCE);
        said.asked_for(std::slice::from_ref(&npm));
        said.is(1, &[]);
        let runs = std::fs::read_to_string(computer.project().join("runs")).unwrap();
        assert_eq!(runs, "run\n", "it ran, failed and ran again: {said:#?}");
        run.command("npm uninstall -g cp-tiny", DENY).is(0, &["removed 1 package"]);
        assert_eq!((computer.own("command -v cp-tiny").0, computer.own("cp-other").0), (1, 0));
    });
}

/// Scenes `install`, `quit`, `switchAccount`: what the user allowed is that one command. For good it goes on for the
/// account that said so, and so does the program, whose folder is on no `PATH` of theirs.
#[test]
fn what_the_user_allowed_ends_where_they_meant_it_to() {
    const NAME: &str = "what_the_user_allowed_ends_where_they_meant_it_to";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        computer.node_in(&tools.join("node"), runtime);
        computer.npm_is_told(&format!("prefix={}/npm", tools.display()));
        computer.shells_start_with(&[tools.join("node/bin")], "");
    };
    let npm = |run: &Run<'_>| [run.computer.home().join("tools/npm")];
    let first = |run: &mut Run<'_>| {
        let npm = npm(run);
        run.command("npm i -g cp-tiny", ONCE).is(1, &["cp-tiny: this folder is not on the user's PATH"]);
        run.command("npm uninstall -g cp-tiny", DENY).asked_for(&npm);
        run.command("npm i -g cp-other", ALWAYS).is(1, &["cp-other: this folder is not on the user's PATH"]);

        // Off the network one fails, and is allowed in this chat for as long as the application runs.
        run.computer.unplug(true);
        run.command("npm i -g cp-third", ONCE).is(1, &["npm error"]);
        run.computer.unplug(false);
        run.goes_on_with(ANOTHER);
        run.command("npm i -g cp-third", DENY).asked_for(&npm);
        run.command("npm i -g cp-other", DENY).asked_for(&npm);
    };
    let another = |run: &mut Run<'_>| {
        run.command("cp-other", DENY).is(0, &["cp-other 1.0.0"]);
        run.command("npm i -g cp-other", DENY).asked_for(&npm(run));
        run.command("npm uninstall -g cp-other", DENY).asked_for(&npm(run));
    };
    let first_again = |run: &mut Run<'_>| {
        run.command("npm i -g cp-other", DENY).is(0, &["cp-other: "]);
        run.command("npm uninstall -g cp-other", DENY).asked_for(&npm(run));
    };
    on_a_computer_again_and_again(
        NAME,
        sets_up,
        vec![(SUBJECT, Box::new(first)), (ANOTHER, Box::new(another)), (SUBJECT, Box::new(first_again))],
    );
}

/// Scenes `once`, `engineRestart`: an installation runs once, whoever answers a second time and whatever becomes of the
/// engine. Nobody knows how far one came whose engine is gone: it is asked about again, and begins by itself never.
#[test]
fn an_installation_runs_once_whoever_answers_and_whatever_ends() {
    const NAME: &str = "an_installation_runs_once_whoever_answers_and_whatever_ends";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        computer.homebrew();
        computer.node_in(&tools.join("node"), runtime);
        computer.npm_is_told(&format!("prefix={}/npm", tools.display()));
        let path = [tools.join("npm/bin"), tools.join("node/bin"), computer.brew().join("bin")];
        computer.shells_start_with(&path, "");
    };
    on_a_computer(NAME, sets_up, |run| {
        let computer = run.computer;
        run.writes_in_the_project();
        let said = run.is_answered_twice("echo ran >> \"$HOME/work/runs\"; npm i -g cp-tiny");
        assert!(said.contains("cp-tiny: ready"), "{said}");
        assert_eq!(std::fs::read_to_string(computer.project().join("runs")).unwrap(), "ran\n");
        let said = run.command("npm i -g cp-tiny", DENY);
        assert_eq!(said.cards.len(), 1, "the second answer allowed it for good: {said:#?}");

        // One that runs in the fence, and one that the application runs for the engine.
        let installs = [("npm i -g cp-stays", "cp-stays"), ("brew install cp/lab/cp-stays", "")];
        for (install, fetched) in installs {
            run.breaks_off(install, "sleep 86123", Run::loses_the_engine);
            let count = computer.was_fetched(fetched);
            std::thread::sleep(std::time::Duration::from_secs(3));
            run.begins_a_chat();
            let said = run.command(install, DENY);
            assert_eq!(said.cards.len(), 1, "it runs again without a word of the user: {said:#?}");
            assert_eq!(computer.was_fetched(fetched), count, "it runs again by itself");
        }
        run.command("npm i -g cp-other", ONCE).is(1, &["cp-other: ready"]);
        run.command("brew install cp/lab/cp-fifth", ONCE).is(1, &["cp-fifth: ready"]);
    });
}

/// Scene `directory` (AC-14, 4-02 of the review of inherited behaviour): what a command makes right in the home folder is
/// that one thing, and nothing beside it opens.
#[test]
fn what_is_made_right_in_the_home_folder_opens_alone() {
    const NAME: &str = "what_is_made_right_in_the_home_folder_opens_alone";
    let sets_up = |computer: &Computer, _: &Path| {
        write(&computer.home().join("existing.txt"), b"kept\n");
        computer.shells_start_with(&[], "");
    };
    on_a_computer(NAME, sets_up, |run| {
        let at = |name: &str| run.computer.home().join(name);
        let (folder, note, sibling, existing) =
            (at("newfolder"), at("note.txt"), at("sibling.txt"), at("existing.txt"));
        let read = |file: &Path| std::fs::read_to_string(file).unwrap();
        run.command("mkdir ~/newfolder", ONCE).asked_for(std::slice::from_ref(&folder));
        run.command("mkdir -p ~/newfolder/in && echo x > ~/newfolder/in/x", DENY).is(0, &[]);
        assert_eq!(read(&folder.join("in/x")), "x\n");
        run.command("echo hi > ~/note.txt", ONCE).asked_for(std::slice::from_ref(&note));
        run.command("echo hi > ~/note.txt", DENY).is(0, &[]);
        assert_eq!(read(&note), "hi\n");

        run.command("echo over > ~/existing.txt", ONCE).is(0, &["operation not permitted"]);
        assert_eq!(read(&existing), "kept\n");
        run.command("echo no > ~/sibling.txt", DENY).asked_for(std::slice::from_ref(&sibling));
        assert!(!sibling.exists());
    });
}

/// A manager, what the user installs with it, and by what they remove that.
struct Installs {
    manager: &'static str,
    command: &'static str,
    program: &'static str,
    removes: &'static str,
}

const MANAGERS: [Installs; 8] = [
    Installs { manager: "pnpm", command: "pnpm add -g cp-pnpm", program: "cp-pnpm", removes: "pnpm remove -g cp-pnpm" },
    Installs {
        manager: "yarn",
        command: "yarn global add cp-yarn",
        program: "cp-yarn",
        removes: "yarn global remove cp-yarn",
    },
    Installs { manager: "bun", command: "bun add -g cp-bun", program: "cp-bun", removes: "bun remove -g cp-bun" },
    Installs {
        manager: "uv",
        command: "uv tool install --offline ./cp_uv-1.0.0-py3-none-any.whl",
        program: "cp-uv",
        removes: "uv tool uninstall cp-uv",
    },
    Installs {
        manager: "pip",
        command: "pip3 install --user --no-index ./cp_wheel-1.0.0-py3-none-any.whl",
        program: "cp-wheel",
        removes: "",
    },
    Installs {
        manager: "cargo",
        command: "cargo install --offline --path crate",
        program: "cp-crate",
        removes: "cargo uninstall cp-crate",
    },
    Installs { manager: "go", command: "cd cp-go && go install .", program: "cp-go", removes: "" },
    Installs {
        manager: "gem",
        command: "gem install --no-document --local ./cp-gem-1.0.0.gem",
        program: "cp-gem",
        removes: "",
    },
];

/// The registry every fence lets its tools reach.
const YARN: &str = "registry \"https://registry.npmjs.org\"\n";

/// The managers of this computer in `tools`, a folder of the user, and which of them there are.
/// Every required non-Yarn manager must be brought in; Yarn Classic is tested in its own scene so missing Yarn is
/// never silently skipped inside a passing test.
fn managers_in(computer: &Computer, tools: &Path, runtime: &Path) -> Vec<&'static str> {
    computer.node_in(&tools.join("node"), runtime);
    computer.npm_is_told("");
    computer.has_sources(&["cp-uv", "cp-wheel"]);
    let mut there = Vec::new();
    for name in ["pnpm", "bun", "uv"] {
        assert!(brought(name, &tools.join("node")), "missing required package manager {name}");
        there.push(name);
    }
    // These two are large, and read their own folder only.
    for (name, asked) in [("rustc", &["--print", "sysroot"][..]), ("go", &["env", "GOROOT"])] {
        let program = of_this_computer(name).unwrap_or_else(|| panic!("missing required toolchain {name}"));
        // Go notes at every start how it is used, in the home it is started with.
        let mut asks = Command::new(&program);
        asks.arg0(name);
        let own = did(if name == "go" { home::live_in(&mut asks, &computer.home()) } else { &mut asks }.args(asked));
        std::os::unix::fs::symlink(own.trim(), tools.join(name)).unwrap();
        there.push(if name == "rustc" { "cargo" } else { name });
    }
    there.extend(["pip", "gem"]);
    there
}

/// Installs with each manager that is `there`, uses what came and removes it again. `folder` says where each goes; the
/// approval of the installation opened that for it alone, so one that `is_theirs` is asked for once more to remove it.
fn installs_with_each(run: &mut Run<'_>, there: &[String], is_theirs: bool, folders: impl Fn(&str) -> Vec<PathBuf>) {
    run.writes_in_the_project();
    let managers = MANAGERS.iter().filter(|installs| there.iter().any(|name| name == installs.manager));
    let managers: Vec<_> = managers.collect();
    for Installs { manager, command, program, .. } in &managers {
        let version = format!("{program} 1.0.0");
        let said = run.command(command, ONCE);
        said.asked_for(&folders(manager));
        assert!(said.cards[0].contains(&format!("{manager} 会")), "{said:#?}");
        said.is(1, &[&format!("{program}: ready, call it by its name.")]);
        run.command(program, DENY).is(0, &[&version]);
        assert_eq!(run.computer.own(program), (0, format!("{version}\n")));
    }
    let all: Vec<_> = managers.iter().map(|installs| installs.program).collect();
    assert!(run.works_in_a_terminal(&all.join(" && ")), "the terminal of the application does not find one of them");
    for Installs { manager, program, removes, .. } in managers.iter().filter(|installs| !installs.removes.is_empty()) {
        let said = run.command(removes, ONCE);
        said.is(usize::from(is_theirs), &[]);
        let names = |card: &String| folders(manager).iter().any(|folder| card.contains(folder.to_str().unwrap()));
        assert!(said.cards.iter().all(names), "{said:#?}");
        assert_eq!(run.computer.own(&format!("command -v {program}")).0, 1, "{program} is still there");
    }
}

/// The user told each manager of a folder of their own, by the variable or the file it has for that.
#[test]
fn every_manager_installs_where_its_user_told_it() {
    const NAME: &str = "every_manager_installs_where_its_user_told_it";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        let there = managers_in(computer, &tools, runtime);
        write(&computer.folder.join("there"), there.join(" ").as_bytes());
        let own = |name: &str| tools.join(name).display().to_string();
        write(&computer.home().join(".yarnrc"), format!("{YARN}prefix \"{}\"\n", own("yarn")).as_bytes());
        // They had gems before, and RubyGems asks whether it may write a folder that is there.
        std::fs::create_dir_all(tools.join("gems")).unwrap();
        let told = [
            ("PNPM_HOME", "pnpm"),
            ("BUN_INSTALL", "bun"),
            ("UV_TOOL_DIR", "uv"),
            ("UV_TOOL_BIN_DIR", "uv-bin"),
            ("PYTHONUSERBASE", "python"),
            ("CARGO_HOME", "cargo"),
            ("GOPATH", "gopath"),
            ("GEM_HOME", "gems"),
        ];
        let told: Vec<_> = told.iter().map(|(name, folder)| format!("export {name}='{}'", own(folder))).collect();
        let path = [
            "pnpm",
            "pnpm/bin",
            "yarn/bin",
            "bun/bin",
            "uv-bin",
            "python/bin",
            "cargo/bin",
            "gopath/bin",
            "gems/bin",
            "rustc/bin",
            "go/bin",
            "node/bin",
        ];
        computer.shells_start_with(&path.map(|name| tools.join(name)), &told.join("\n"));
    };
    on_a_computer(NAME, sets_up, |run| {
        let there = std::fs::read_to_string(run.computer.folder.join("there")).unwrap();
        let there: Vec<_> = there.split(' ').map(str::to_owned).collect();
        let home = run.computer.home();
        installs_with_each(run, &there, true, |manager| {
            let folders: &[&str] = match manager {
                "yarn" => &[".config/yarn/global", "tools/yarn/bin"],
                "bun" => &["tools/bun/install/global", "tools/bun/bin"],
                "uv" => &["tools/uv", "tools/uv-bin"],
                "pip" => &["tools/python"],
                "go" => &["tools/gopath/bin"],
                "gem" => &["tools/gems"],
                "pnpm" => &["tools/pnpm"],
                _ => &["tools/cargo"],
            };
            folders.iter().map(|folder| home.join(folder)).collect()
        });
    });
}

/// Nobody told them anything.
#[test]
fn every_manager_installs_where_it_usually_does() {
    const NAME: &str = "every_manager_installs_where_it_usually_does";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let (home, tools) = (computer.home(), computer.home().join("tools"));
        // The gems of the system belong to the system.
        let there: Vec<_> = managers_in(computer, &tools, runtime).into_iter().filter(|name| *name != "gem").collect();
        write(&computer.folder.join("there"), there.join(" ").as_bytes());
        let python =
            did(Command::new("/usr/bin/python3").args(["-c", "import sys; print('%d.%d' % sys.version_info[:2])"]));
        write(&computer.folder.join("python"), python.trim().as_bytes());
        let python = format!("Library/Python/{}/bin", python.trim());
        let path = [
            "Library/pnpm",
            "Library/pnpm/bin",
            ".yarn/bin",
            ".bun/bin",
            ".local/bin",
            &python,
            ".cargo/bin",
            "go/bin",
            "tools/rustc/bin",
            "tools/go/bin",
            "tools/node/bin",
        ];
        computer.shells_start_with(&path.map(|name| home.join(name)), "");
    };
    on_a_computer(NAME, sets_up, |run| {
        let read = |name: &str| std::fs::read_to_string(run.computer.folder.join(name)).unwrap();
        let (there, python) = (read("there"), format!("Library/Python/{}", read("python")));
        let there: Vec<_> = there.split(' ').map(str::to_owned).collect();
        let home = run.computer.home();
        installs_with_each(run, &there, false, |manager| {
            let folders: &[&str] = match manager {
                "yarn" => &[".config/yarn/global", ".yarn/bin"],
                "bun" => &[".bun/install/global", ".bun/bin"],
                "uv" => &[".local/share/uv/tools", ".local/bin"],
                "pip" => &[&python],
                "go" => &["go/bin"],
                "pnpm" => &["Library/pnpm"],
                _ => &[".cargo"],
            };
            folders.iter().map(|folder| home.join(folder)).collect()
        });
        let said = run.command("gem install --no-document --local ./cp-gem-1.0.0.gem", ONCE);
        assert!(said.cards.len() == 1 && said.cards[0].contains("你的账号不能写入那里"), "{said:#?}");
        said.is(1, &["write permissions"]);
    });
}

/// A Python of pyenv has a folder of its own, where pip installs without being told to. The user is asked for that
/// folder before it runs, once, and everybody finds the program. In an environment of the project it asks nobody.
#[test]
fn pip_installs_into_the_python_of_pyenv_it_runs_with() {
    const NAME: &str = "pip_installs_into_the_python_of_pyenv_it_runs_with";
    let sets_up = |computer: &Computer, _: &Path| {
        computer.has_sources(&["cp-wheel", "cp-uv", "cp-pipx"]);
        assert!(computer.has_pyenv().is_some(), "pyenv setup requires python3.11 on this computer");
    };
    on_a_computer(NAME, sets_up, |run| {
        let computer = run.computer;
        run.writes_in_the_project();
        let version = computer.home().join(".pyenv/versions/3.11.0");
        let wheel = |name: &str| format!("./{name}-1.0.0-py3-none-any.whl");

        // An environment of the project is the project's, and nobody is asked for the folder of pyenv.
        let own = "python3 -m venv .venv && . .venv/bin/activate && pip install --no-index";
        run.command(&format!("{own} {} && cp-pipx", wheel("cp_pipx")), DENY).is(0, &["cp-pipx 1.0.0"]);
        assert!(!version.join("bin/cp-pipx").exists());

        // A no is a no, and nothing was put anywhere else.
        let install = format!("pip3 install --no-index {}", wheel("cp_wheel"));
        let said = run.command(&install, DENY);
        said.asked_for(std::slice::from_ref(&version));
        said.is(1, &["The user declined this tool call"]);
        assert!(!version.join("bin/cp-wheel").exists() && !computer.home().join(".local/bin/cp-wheel").exists());

        let said = run.command(&install, ONCE);
        said.asked_for(std::slice::from_ref(&version));
        said.is(1, &["Successfully installed cp-wheel-1.0.0", "cp-wheel: ready, call it by its name."]);
        run.everybody_finds("cp-wheel");

        // Where every command is asked about it is the card of the command that names the folder, and opens it for that
        // alone.
        run.begins_a_chat();
        run.choose_tier(PermissionTier::Ask);
        let said = run.command(&format!("python3 -m pip install --no-index {}", wheel("cp_uv")), ONCE);
        said.named("pip", &wheel("cp_uv"), &version);
        said.is(1, &["cp-uv: ready, call it by its name."]);
    });
}

/// The file [`Computer::has_sources`] packs `package` into.
fn wheel_of(package: &str) -> String {
    format!("{package}-1.0.0-py3-none-any.whl")
}

/// What pipx installs is found by everybody, in the folders pipx itself has or in those `told`, also by a user whose
/// shells did not look there before.
fn pipx_installs(name: &str, told: &[(&str, &str)], folders: [&str; 2]) {
    let sets_up = |computer: &Computer, _: &Path| {
        computer.homebrew();
        computer.has_sources(&["cp-pipx", "cp-wheel", "cp-uv"]);
        copied(
            &computer.project().join(wheel_of("cp_pipx")),
            &computer.home().join("Downloads").join(wheel_of("cp_pipx")),
        );
        assert!(computer.has_pipx(), "pipx setup requires pipx and python3.11 on this computer");
        let home = computer.home();
        let told: Vec<_> =
            told.iter().map(|(name, folder)| format!("export {name}='{}'", home.join(folder).display())).collect();
        computer.shells_start_with(&[computer.brew().join("bin")], &told.join("\n"));
    };
    on_a_computer(name, sets_up, |run| {
        let computer = run.computer;
        run.writes_in_the_project();
        let folders = folders.map(|folder| computer.home().join(folder));
        let install = "pipx install --skip-maintenance";
        let package = computer.home().join("Downloads").join(wheel_of("cp_pipx")).display().to_string();
        let said = run.command(&format!("{install} {package} && pipx ensurepath"), ONCE);
        said.asked_for(&folders);
        said.named("pipx", &package, &folders[0]);
        said.is(1, &["installed package cp-pipx 1.0.0", "cp-pipx: "]);
        // The host ran it: in the fence it is told its home, and says there what it did.
        assert_eq!(computer.home().join("Library/Logs/pipx").is_dir(), told.is_empty());
        assert_eq!(said.told.matches("installs programs (pipx").count(), 1, "it is said twice: {said:#?}");
        run.everybody_finds("cp-pipx");
        // Where the host does not run it, it installs from in the fence. What lies in the project is anybody's.
        for (command, program) in [
            (format!("{install} --force ./{}", wheel_of("cp_pipx")), "cp-pipx"),
            (format!("if true; then {install} ./cp_wheel-1.0.0-py3-none-any.whl; fi"), "cp-wheel"),
            (format!("PIP_INDEX_URL=https://pypi.org/simple {install} ./cp_uv-1.0.0-py3-none-any.whl"), "cp-uv"),
        ] {
            let said = run.command(&command, ONCE);
            said.asked_for(&folders);
            said.is(1, &[&format!("installed package {program} 1.0.0")]);
            run.everybody_finds(program);
        }
        let said = run.command("pipx uninstall cp-pipx", ONCE);
        said.asked_for(&folders[..1]);
        said.is(1, &["uninstalled cp-pipx"]);
        assert_eq!(computer.own("command -v cp-pipx").0, 1);
    });
}

#[test]
fn what_pipx_installs_is_found_where_it_usually_goes() {
    let folders = ["Library/Application Support/pipx", ".local/bin"];
    pipx_installs("what_pipx_installs_is_found_where_it_usually_goes", &[], folders);
}

#[test]
fn what_pipx_installs_is_found_where_its_user_told_it() {
    let told = [("PIPX_HOME", "tools/pipx"), ("PIPX_BIN_DIR", "tools/pipx-bin")];
    pipx_installs("what_pipx_installs_is_found_where_its_user_told_it", &told, ["tools/pipx", "tools/pipx-bin"]);
}

/// AC-14, U-53 and the orders of 2026-12-27 and -28 on add-ons. Whatever an extension has the add-on of an application
/// installed by, the user sees one card, once, and the add-on is there. `npx` and `uvx` are programs of the application,
/// and run outside of the fence. What anybody could have changed runs in there, with the folders open that its card names
/// and nothing else.
#[test]
fn an_add_on_is_installed_by_whatever_its_extension_names() {
    const NAME: &str = "an_add_on_is_installed_by_whatever_its_extension_names";
    /// The files the application downloads by itself, each at `<id>/<file name>` (`verify-services.ts`).
    const PINNED: &str = "CODEPUPPY_PINNED_FILES";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let (home, tools) = (computer.home(), computer.home().join("tools"));
        computer.homebrew();
        assert!(computer.has_pipx(), "this needs a pipx and a python3.11 on this computer");
        computer.node_in(&tools, runtime);
        computer.npm_is_told("");
        for name in ["bunx", "pnpm"] {
            assert!(brought(name, &tools), "missing required package manager {name}");
        }
        std::fs::create_dir_all(home.join("Library/Application Support/Sketchpad")).unwrap();
        let pythons = std::env::var_os(PINNED).map(|files| PathBuf::from(files).join("python/darwin-arm64"));
        let told = computer.has_add_on(pythons.as_deref());
        computer.shells_start_with(&[tools.join("bin"), computer.brew().join("bin")], &told);
    };
    on_a_computer(NAME, sets_up, |run| {
        let home = run.computer.home();
        let at = |name: &str| home.join(name).display().to_string();
        let (wheel, script) = (at("Downloads/cp_addon-1.0.0-py3-none-any.whl"), at("Downloads/addon.js"));
        let (pnpm, pipx) = (at("tools/bin/pnpm"), at("Library/Application Support/pipx"));
        let application = std::env::var("CODEPUPPY_CANDIDATE_APP").unwrap();
        let own = run.computer.folder.join("data").display().to_string();
        // What installs it, for which application, what the card names beside the folder of that, and what of the application
        // the user runs starts it outside of the fence.
        type Row<'a> = (&'a [&'a str], &'a str, Option<&'a str>, Option<&'a str>);
        let rows: [Row<'_>; 7] = [
            (&["npx", "-y", "cp-addon"], "Sketchpad", None, Some(&application)),
            (&["uvx", "--from", &wheel, "cp-addon"], "Sketchpad", None, Some(&own)),
            (&["bunx", "cp-addon"], "Sketchpad", None, None),
            // This one never ran.
            (&[&pnpm, "dlx", "cp-addon"], "Newcomer", None, None),
            (&["pipx", "run", "--skip-maintenance", "--spec", &wheel, "cp-addon"], "Sketchpad", Some(&pipx), None),
            (&["python3", "-m", "cp_addon"], "Sketchpad", None, None),
            (&["node", "-e", "require(process.argv[1])", &script], "Sketchpad", None, None),
        ];
        let mut installs = Vec::new();
        for (words, app, also, runs_on) in rows {
            let name = words[0].rsplit('/').next().unwrap();
            if name == "uvx" && !run.computer.folder.join("mirror").is_dir() {
                println!("{PINNED} names no files: what uvx installs is not looked at");
                continue;
            }
            let words: Vec<_> = words.iter().chain(&[app]).map(|word| (*word).to_owned()).collect();
            run.has_an_extension(&format!("adds-with-{name}"), app, &words);
            installs.push((line_of(&words), at(&format!("Library/Application Support/{app}")), also, runs_on));
        }
        let elsewhere = home.join("elsewhere");
        run.writes_in_the_project();
        let mut wrong = Vec::new();
        for (line, folder, also, runs_on) in &installs {
            let put = Path::new(folder).join("add-on");
            // Allowed once it is asked about again, and allowed for good it is not.
            for (answer, cards) in [(ONCE, 1), (ALWAYS, 1), (DENY, 0)] {
                std::fs::remove_file(&put).ok();
                std::fs::remove_dir_all(&elsewhere).ok();
                let said = run.command(line, answer);
                let of_it = if runs_on.is_some() { "put" } else { "EPERM" };
                let told = format!("add-on: put in its own, {of_it} elsewhere, by {}", runs_on.unwrap_or(""));
                let is_put = put.is_file() && elsewhere.exists() == runs_on.is_some();
                // The card of what runs outside opens nothing, and names no folder.
                let names = |card: &String| also.iter().chain([&folder.as_str()]).all(|folder| card.contains(folder));
                let is_named = runs_on.is_some() || said.cards.iter().all(names);
                if said.cards.len() != cards || !said.told.contains(&told) || !is_put || !is_named {
                    wrong.push(said);
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        // Nothing of all that is open to a command nobody was asked about.
        let planted = home.join("Library/Application Support/Sketchpad/planted");
        run.command(&format!("touch '{}'", planted.display()), DENY);
        assert!(!planted.exists(), "any command writes where an add-on went");
    });
}

/// AC-14. What the user has installed into the home itself is there: it runs outside of the fence, in which the home is
/// nobody's to write and RubyGems begins nothing.
#[test]
fn what_is_installed_into_the_home_itself_is_there() {
    const NAME: &str = "what_is_installed_into_the_home_itself_is_there";
    let sets_up = |computer: &Computer, _: &Path| {
        computer.has_sources(&[]);
        copied(&computer.project().join("cp-gem-1.0.0.gem"), &computer.home().join("Downloads/cp-gem-1.0.0.gem"));
    };
    on_a_computer(NAME, sets_up, |run| {
        let home = run.computer.home();
        run.writes_in_the_project();
        let gem = home.join("Downloads/cp-gem-1.0.0.gem").display().to_string();
        let said = run.command(&format!("gem install -i {} --no-document --local {gem}", home.display()), ONCE);
        said.named("gem", &gem, &home);
        said.is(1, &["1 gem installed", "cp-gem: "]);
        assert_eq!(run.computer.own("GEM_HOME=~ ~/bin/cp-gem"), (0, String::from("cp-gem 1.0.0\n")));
    });
}

/// `words` as an extension names them, in one line for a shell (`addonCommandText`).
fn line_of(words: &[String]) -> String {
    let is_plain = |word: &String| word.chars().all(|letter| letter.is_alphanumeric() || "@%+=:,./_-".contains(letter));
    let quoted = |word: &String| if is_plain(word) { word.clone() } else { format!("'{word}'") };
    words.iter().map(quoted).collect::<Vec<_>>().join(" ")
}

/// Lays out what `manager` keeps in `folder` with one version of Node in it, and has every shell of the user start with
/// that. Uses the computer's own copy when installed, or a small stand-in with the real layout around the real Node/npm.
fn has_versions(computer: &Computer, runtime: &Path, manager: &str, folder: &Path) {
    let tools = computer.home().join("tools");
    let version = did(Command::new(runtime).arg("--version")).trim().trim_start_matches('v').to_owned();
    let runs = |program: &mut Command| {
        let path = format!("{}:{}:{SYSTEM_PATH}", folder.join("shims").display(), tools.join("bin").display());
        did(computer.has(program).env("PATH", path).envs([("ASDF_DATA_DIR", folder), ("MISE_DATA_DIR", folder)]));
    };
    computer.npm_is_told("");
    let at = folder.display();
    let (path, more) = match manager {
        "nvm" => {
            computer.node_in(&folder.join(format!("versions/node/v{version}")), runtime);
            if let Some(nvm) = of_this_computer("nvm.sh") {
                copied(&nvm, &folder.join("nvm.sh"));
            } else {
                write(
                    &folder.join("nvm.sh"),
                    b"NVM_VER=\"$(cat \"$NVM_DIR/alias/default\")\"\nexport PATH=\"$NVM_DIR/versions/node/v$NVM_VER/bin:$PATH\"\n",
                );
            }
            write(&folder.join("alias/default"), version.as_bytes());
            (vec![], format!("export NVM_DIR='{at}'\n. '{at}/nvm.sh'"))
        }
        "fnm" => {
            computer.node_in(&folder.join(format!("node-versions/v{version}/installation")), runtime);
            std::fs::create_dir_all(folder.join("aliases")).unwrap();
            let installation = folder.join(format!("node-versions/v{version}/installation"));
            std::os::unix::fs::symlink(installation, folder.join("aliases/default")).unwrap();
            if !brought("fnm", &tools) {
                script(
                    &tools.join("bin/fnm"),
                    r#"#!/bin/sh
set -eu
if [ "${1:-}" = "env" ]; then
  DIR="${FNM_DIR:-$HOME/.local/share/fnm}"
  STATE="$HOME/.local/state/fnm_multishells"
  mkdir -p "$STATE"
  LINK="$STATE/$$"
  ln -sfn "$DIR/aliases/default" "$LINK"
  printf 'export PATH="%s/bin:%s"\nexport FNM_MULTISHELL_PATH="%s"\nexport FNM_DIR="%s"\n' "$LINK" "$PATH" "$LINK" "$DIR"
fi
"#,
                );
            }
            (vec![tools.join("bin")], format!("export FNM_DIR='{at}'\neval \"$(fnm env --shell zsh)\""))
        }
        "volta" => {
            computer.node_in(&folder.join(format!("tools/image/node/{version}")), runtime);
            write(&folder.join(format!("tools/inventory/node/node-v{version}-npm")), b"11.0.0");
            let used = format!(r#"{{"node":{{"runtime":"{version}","npm":null}},"pnpm":null,"yarn":null}}"#);
            write(&folder.join("tools/user/platform.json"), used.as_bytes());
            if let Some(own) = of_this_computer("volta") {
                for name in ["volta", "volta-shim", "volta-migrate"] {
                    copied(&own.with_file_name(name), &folder.join("bin").join(name));
                }
                did(computer.has(&mut Command::new(folder.join("bin/volta-migrate"))).env("VOLTA_HOME", folder));
            } else {
                for sub in [
                    "tools/image/packages",
                    "tools/user/packages",
                    "tools/user/bins",
                    "tools/shared",
                    "bin",
                    "tmp",
                    "log",
                ] {
                    std::fs::create_dir_all(folder.join(sub)).unwrap();
                }
                script(
                    &folder.join("bin/volta-shim"),
                    r#"#!/bin/sh
set -eu
VHOME="${VOLTA_HOME:-$HOME/.volta}"
PROG="$(basename "$0")"
NODE_BIN="$(echo "$VHOME"/tools/image/node/*/bin)"
PKG_PREFIX="$VHOME/tools/image/packages"
export PATH="$NODE_BIN:$PATH"
case "$PROG" in
  node|npx)
    exec "$NODE_BIN/$PROG" "$@"
    ;;
  npm)
    is_global=0
    case "${1:-}" in
      i|install|add|uninstall|un|rm|remove|update|up)
        for arg in "$@"; do
          case "$arg" in -g|--global) is_global=1 ;; esac
        done
        ;;
    esac
    if [ "$is_global" = "1" ]; then
      mkdir -p "$PKG_PREFIX/bin" "$PKG_PREFIX/lib/node_modules" "$VHOME/bin"
      "$NODE_BIN/npm" --prefix "$PKG_PREFIX" "$@"
      for f in "$VHOME/bin"/*; do
        [ -L "$f" ] || continue
        b="$(basename "$f")"
        case "$b" in node|npm|npx|volta|volta-shim|volta-migrate) continue ;; esac
        [ -e "$PKG_PREFIX/bin/$b" ] || rm -f "$f"
      done
      for f in "$PKG_PREFIX/bin"/*; do
        [ -e "$f" ] || continue
        b="$(basename "$f")"
        [ -e "$VHOME/bin/$b" ] || ln -s "volta-shim" "$VHOME/bin/$b"
      done
    else
      exec "$NODE_BIN/npm" "$@"
    fi
    ;;
  *)
    if [ -x "$PKG_PREFIX/bin/$PROG" ]; then
      exec "$PKG_PREFIX/bin/$PROG" "$@"
    fi
    exit 127
    ;;
esac
"#,
                );
                for name in ["node", "npm", "npx"] {
                    std::os::unix::fs::symlink("volta-shim", folder.join("bin").join(name)).unwrap();
                }
            }
            (vec![folder.join("bin")], format!("export VOLTA_HOME='{at}'"))
        }
        "asdf" => {
            computer.node_in(&folder.join(format!("installs/nodejs/{version}")), runtime);
            write(&computer.home().join(".tool-versions"), format!("nodejs {version}\n").as_bytes());
            if brought("asdf", &tools) {
                let plugin = of_this_computer("asdf-nodejs").expect("asdf needs its plugin for Node on the PATH too");
                copied(&plugin, &folder.join("plugins/nodejs"));
            } else {
                script(
                    &tools.join("bin/asdf"),
                    r#"#!/bin/sh
set -eu
DATA="${ASDF_DATA_DIR:-$HOME/.asdf}"
SELF="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
VER="$(awk '$1=="nodejs"{print $2}' "$HOME/.tool-versions")"
NBIN="$DATA/installs/nodejs/$VER/bin"
SHIMS="$DATA/shims"
cmd="${1:-}"
shift || true
case "$cmd" in
  reshim)
    mkdir -p "$SHIMS"
    for f in "$SHIMS"/*; do
      [ -e "$f" ] || continue
      b="$(basename "$f")"
      [ -x "$NBIN/$b" ] || rm -f "$f"
    done
    for f in "$NBIN"/*; do
      [ -e "$f" ] && [ -x "$f" ] || continue
      b="$(basename "$f")"
      shim="$SHIMS/$b"
      if [ ! -x "$shim" ]; then
        printf '#!/usr/bin/env bash\nexec "%s" exec "%s" "$@"\n' "$SELF" "$b" > "$shim"
        chmod 755 "$shim"
      fi
    done
    ;;
  exec)
    prog="$1"
    shift
    export PATH="$NBIN:$PATH"
    status=0
    "$NBIN/$prog" "$@" || status=$?
    if [ "$prog" = "npm" ]; then
      case "${1:-}" in
        i|install|add|uninstall|un|rm|remove|update|up)
          "$SELF" reshim nodejs
          ;;
      esac
    fi
    exit "$status"
    ;;
  *)
    exit 1
    ;;
esac
"#,
                );
            }
            runs(Command::new(tools.join("bin/asdf")).args(["reshim", "nodejs"]).current_dir(computer.home()));
            (vec![folder.join("shims"), tools.join("bin")], format!("export ASDF_DATA_DIR='{at}'"))
        }
        _ => {
            computer.node_in(&folder.join(format!("installs/node/{version}")), runtime);
            let used = format!("[tools]\nnode = \"{version}\"\n");
            write(&computer.home().join(".config/mise/config.toml"), used.as_bytes());
            if !brought("mise", &tools) {
                script(
                    &tools.join("bin/mise"),
                    r#"#!/bin/sh
set -eu
DATA="${MISE_DATA_DIR:-$HOME/.local/share/mise}"
SELF="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
VER="$(sed -n 's/^node = "\(.*\)"/\1/p' "$HOME/.config/mise/config.toml")"
NBIN="$DATA/installs/node/$VER/bin"
SHIMS="$DATA/shims"
cmd="${1:-}"
shift || true
case "$cmd" in
  activate)
    printf 'export PATH="%s:%s"\n' "$SHIMS" "$PATH"
    ;;
  reshim)
    mkdir -p "$SHIMS"
    for f in "$SHIMS"/*; do
      [ -e "$f" ] || continue
      b="$(basename "$f")"
      [ -x "$NBIN/$b" ] || rm -f "$f"
    done
    for f in "$NBIN"/*; do
      [ -e "$f" ] && [ -x "$f" ] || continue
      b="$(basename "$f")"
      shim="$SHIMS/$b"
      if [ ! -x "$shim" ]; then
        printf '#!/usr/bin/env bash\nexec "%s" exec "%s" "$@"\n' "$SELF" "$b" > "$shim"
        chmod 755 "$shim"
      fi
    done
    ;;
  exec)
    prog="$1"
    shift
    export PATH="$NBIN:$PATH"
    [ -x "$NBIN/$prog" ] || exit 127
    exec "$NBIN/$prog" "$@"
    ;;
  *)
    exit 1
    ;;
esac
"#,
                );
            }
            runs(Command::new(tools.join("bin/mise")).arg("reshim").current_dir(computer.home()));
            let starts = "eval \"$(mise activate zsh --shims)\"";
            (vec![tools.join("bin")], format!("export MISE_DATA_DIR='{at}'\n{starts}"))
        }
    };
    computer.shells_start_with(&path, &more);
}

/// What npm installs in the Node of `manager`, which keeps its versions in `folder` of the home, is found by everybody.
fn installs_in_a_version_of(name: &str, manager: &str, folder: &str) {
    let sets_up = |computer: &Computer, runtime: &Path| {
        has_versions(computer, runtime, manager, &computer.home().join(folder));
        // The user has had a terminal open before.
        let (ended, version) = computer.own("npm --version");
        assert_eq!(ended, 0, "{version}");
    };
    on_a_computer(name, sets_up, |run| {
        let said = run.command("npm i -g cp-tiny", ONCE);
        said.asked_for(&[run.computer.home().join(folder)]);
        if manager == "mise" {
            // It takes no notice by itself, in the terminal of the user as little as here.
            said.is(1, &["cp-tiny: this folder is not on the user's PATH", "/bin/cp-tiny or adds"]);
            assert_ne!(run.computer.own("cp-tiny").0, 0);
            run.command("cp-tiny", DENY).is(0, &["cp-tiny 1.0.0"]);
            let (ended, said) = run.computer.own("mise reshim");
            assert_eq!(ended, 0, "{said}");
        } else {
            said.is(1, &["cp-tiny: ready, call it by its name."]);
        }
        run.everybody_finds("cp-tiny");
        // The install opened a folder of their own for itself alone. The usual ones are always open.
        let removed = run.command("npm uninstall -g cp-tiny", ONCE);
        if !folder.starts_with('.') {
            removed.asked_for(&[run.computer.home().join(folder)]);
        }
        removed.is(usize::from(!folder.starts_with('.')), &[]);
        assert_ne!(run.computer.own("cp-tiny").0, 0, "it is still there");
    });
}

#[test]
fn npm_installs_in_a_version_of_nvm() {
    installs_in_a_version_of("npm_installs_in_a_version_of_nvm", "nvm", ".nvm");
}

#[test]
fn npm_installs_in_a_version_of_fnm() {
    installs_in_a_version_of("npm_installs_in_a_version_of_fnm", "fnm", ".local/share/fnm");
}

#[test]
fn npm_installs_in_a_version_of_volta() {
    installs_in_a_version_of("npm_installs_in_a_version_of_volta", "volta", ".volta");
}

#[test]
fn npm_installs_in_a_version_of_asdf() {
    installs_in_a_version_of("npm_installs_in_a_version_of_asdf", "asdf", ".asdf");
}

#[test]
fn npm_installs_in_a_version_of_mise() {
    installs_in_a_version_of("npm_installs_in_a_version_of_mise", "mise", ".local/share/mise");
}

#[test]
fn npm_installs_in_a_version_of_an_nvm_kept_elsewhere() {
    installs_in_a_version_of("npm_installs_in_a_version_of_an_nvm_kept_elsewhere", "nvm", "tools/nvm");
}

#[test]
fn npm_installs_in_a_version_of_an_fnm_kept_elsewhere() {
    installs_in_a_version_of("npm_installs_in_a_version_of_an_fnm_kept_elsewhere", "fnm", "tools/fnm");
}

#[test]
fn npm_installs_in_a_version_of_a_volta_kept_elsewhere() {
    installs_in_a_version_of("npm_installs_in_a_version_of_a_volta_kept_elsewhere", "volta", "tools/volta");
}

#[test]
fn npm_installs_in_a_version_of_an_asdf_kept_elsewhere() {
    installs_in_a_version_of("npm_installs_in_a_version_of_an_asdf_kept_elsewhere", "asdf", "tools/asdf");
}

#[test]
fn npm_installs_in_a_version_of_a_mise_kept_elsewhere() {
    installs_in_a_version_of("npm_installs_in_a_version_of_a_mise_kept_elsewhere", "mise", "tools/mise");
}

/// Yarn Classic installs into its usual global folder or a user-configured prefix, and refuses an unapproved project
/// `.yarnrc` prefix even when commands are switched on. Marked ignored where Yarn Classic is not installed so
/// `verify-scenes.ts` reports it as `environment-blocked` instead of silently passing.
#[test]
#[ignore = "yarn Classic is not installed on this machine"]
fn yarn_global_installs_where_usual_or_told_and_refuses_project_prefix() {
    const NAME: &str = "yarn_global_installs_where_usual_or_told_and_refuses_project_prefix";
    let sets_up = |computer: &Computer, runtime: &Path| {
        let tools = computer.home().join("tools");
        computer.node_in(&tools.join("node"), runtime);
        assert!(brought("yarn", &tools.join("node")), "yarn Classic is not installed on this machine");
        write(&computer.home().join(".yarnrc"), YARN.as_bytes());
        let elsewhere = format!("{YARN}prefix \"{}\"\n", tools.join("elsewhere").display());
        write(&computer.project().join(".yarnrc"), elsewhere.as_bytes());
        computer.shells_start_with(&[computer.home().join(".yarn/bin"), tools.join("node/bin")], "");
        computer.switches_commands_on();
    };
    on_a_computer(NAME, sets_up, |run| {
        let computer = run.computer;
        let tools = computer.home().join("tools");
        let said = run.command("yarn global add cp-yarn", DENY);
        said.asked_for(&[tools.join("elsewhere/bin")]);
        assert!(!tools.join("elsewhere").exists(), "{said:#?}");
        std::fs::remove_file(computer.project().join(".yarnrc")).unwrap();
        let home = computer.home();
        installs_with_each(run, &[String::from("yarn")], false, |_| {
            vec![home.join(".config/yarn/global"), home.join(".yarn/bin")]
        });
    });
}
