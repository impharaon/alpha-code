//! The command of a shell as this process reads it itself, and what of the engine's plan it bears out.
//!
//! The engine is behind the fence, so what it says about a command is no reason to run anything outside of it. Only a
//! program the command names counts, with the words the command gives it, when the user agreed to that or need not be
//! asked. What the command does before it, in a branch or a loop, is left to the engine: nothing of that starts more.

use std::path::{Component, Path, PathBuf};

use codepuppy_permissions::installs::DeclaredAddon;

use super::command::{Single, Word, singles, static_word};
use super::installs::{
    assigned_name, global_install, is_work_of_brew, last_part, may_be_given, may_leave, program_index,
};
use super::{Assignment, PlannedCommand, PlannedKind, Variables};
use crate::fs_identity::canonical_path;

/// The command of a shell, and what the user agreed to.
#[derive(Clone, Copy)]
pub struct ShellCommand<'a> {
    pub text: &'a str,
    pub shell: &'a str,
    /// Where the shell starts.
    pub cwd: &'a Path,
    /// The words of every single command the user agreed to.
    pub approved: &'a [Vec<String>],
    /// The add-ons the installed extensions have.
    pub declared: &'a [DeclaredAddon],
    /// Whether a program in the fence may write a real path.
    pub is_open: &'a dyn Fn(&Path) -> bool,
}

/// What the command does before one of its programs, as far as that counts for it.
#[derive(Default)]
struct Before {
    /// `NAME=value` and `NAME`, as far as the program finds it in its environment.
    given: Vec<String>,
    /// What it takes away.
    taken: Vec<String>,
    /// The folders the program may start in. `None` when they cannot be told.
    folders: Option<Vec<PathBuf>>,
}

impl ShellCommand<'_> {
    /// What of `plan` may leave the fence, each as what it is and not as what it is said to be. `inherited` is what
    /// the shell starts with.
    pub(super) fn confirmed(&self, plan: Vec<PlannedCommand>, inherited: &Variables) -> Vec<PlannedCommand> {
        // These are other languages.
        if ["pwsh", "powershell"].iter().any(|name| last_part(self.shell).eq_ignore_ascii_case(name)) {
            return Vec::new();
        }
        let Some(singles) = singles(self.text) else { return Vec::new() };
        let confirmed = plan.into_iter().filter_map(|mut told| {
            told.kind = self.kind_of(&told, &singles, inherited)?;
            Some(told)
        });
        confirmed.collect()
    }

    fn kind_of(&self, told: &PlannedCommand, singles: &[Single<'_>], inherited: &Variables) -> Option<PlannedKind> {
        let start = self.place(&told.node_id)?;
        let stands = |single: &Single<'_>| single.words.iter().position(|word| word.start == start);
        let (index, at) = singles.iter().enumerate().find_map(|(index, single)| Some((index, stands(single)?)))?;
        let (earlier, single) = (singles.get(..index)?, singles.get(index)?);
        let says: Vec<_> = single.words.iter().map(|word| static_word(word.raw)).collect();
        let words: Vec<&str> =
            says.iter().zip(&single.words).map(|(says, word)| says.as_deref().unwrap_or(word.raw)).collect();
        let (in_front, own) = words.split_at(at);
        if program_index(&words) != at {
            return None;
        }

        let runs: Vec<&str> = std::iter::once(&told.program).chain(&told.argv).map(String::as_str).collect();
        let plain = says[at..].iter().take_while(|says| says.is_some()).count();
        let is_plain = plain == own.len();
        if !(runs.starts_with(&own[..plain]) && (!is_plain || runs.len() == plain)) {
            return None;
        }

        let before = self.before(earlier, single, inherited);
        let taken = |name: &String| name == "OLDPWD" || before.taken.contains(name);
        let is_there = |folders: &Vec<PathBuf>| folders.iter().any(|folder| is_same_folder(folder, &told.cwd));
        let is_there = before.folders.as_ref().is_none_or(is_there);
        if !(told.unset.iter().all(taken) && is_there) {
            return None;
        }

        let name = last_part(&told.program);
        let kind = if name == "brew" {
            let mut given = before.given;
            given.extend(in_front.iter().filter(|word| assigned_name(word).is_some()).map(|word| (*word).to_owned()));
            let is_free = given.iter().all(|word| may_be_given(name_of(word)));
            // What a command in it says is known to nobody before it has run.
            let is_known = |word: &&str| !word.contains("$(") && !word.contains('`');
            let says_so = |told: &Assignment| {
                is_the_shells(&told.name) || given.iter().any(|word| gives(word, &told.name, &told.value))
            };
            let is_brews = is_work_of_brew(&runs[1..])
                && is_free
                && in_front.iter().all(is_known)
                && told.assignments.iter().all(says_so);
            (is_brews && self.runs_what_follows(in_front)).then_some(PlannedKind::Homebrew)?
        } else {
            let is_alone = in_front.is_empty() && before.given.iter().all(|word| is_the_shells(name_of(word)));
            if !(is_plain && is_alone && told.assignments.is_empty()) {
                return None;
            }
            if self.declared.iter().any(|addon| addon.command == runs) {
                PlannedKind::Addon
            } else {
                global_install(&[&[name], &runs[1..]].concat()).map(|_| PlannedKind::Install)?
            }
        };
        may_leave(kind, &runs, self.approved).then_some(kind)
    }

    /// Where the program of a node is written: its name counts as the engine counts, in UTF-16.
    fn place(&self, node: &str) -> Option<usize> {
        let place: usize = node.strip_prefix("node-")?.parse().ok()?;
        let mut passed = 0;
        self.text.char_indices().find_map(|(at, next)| {
            let is_here = passed == place;
            passed += next.len_utf16();
            is_here.then_some(at)
        })
    }

    /// Whether the shell runs the program after `in_front` itself.
    fn runs_what_follows(&self, in_front: &[&str]) -> bool {
        let of_every_shell = ["builtin", "command", "time", "coproc", "!", "env"];
        let of_others = ["noglob", "nocorrect", "exec", "-"];
        let is_bash = last_part(self.shell).eq_ignore_ascii_case("bash");
        let mut last = "";
        in_front.iter().skip_while(|word| assigned_name(word).is_some()).all(|word| {
            if assigned_name(word).is_some() {
                return last == "env";
            }
            if word.len() > 1 && word.starts_with('-') {
                // `command -v brew` asks where it is.
                let only_asks = last == "command" && word.contains(['v', 'V']);
                return !(only_asks || last == "env" || last == "-");
            }
            let is_known = of_every_shell.contains(word) || (!is_bash && of_others.contains(word));
            is_known && std::mem::replace(&mut last, word) != "env"
        })
    }

    fn before(&self, earlier: &[Single<'_>], single: &Single<'_>, inherited: &Variables) -> Before {
        let mut before = Before { folders: Some(vec![self.cwd.to_path_buf()]), ..Before::default() };
        let mut exports_all = false;
        // A shell of its own keeps to itself what it does.
        for Single { words, .. } in earlier.iter().filter(|earlier| single.shells.starts_with(&earlier.shells)) {
            let says = |word: &Word<'_>| static_word(word.raw);
            let written = |word: &Word<'_>| says(word).unwrap_or_else(|| word.raw.trim_start_matches('"').to_owned());
            let all: Vec<String> = words.iter().map(written).collect();
            let Some((program, args)) = all.get(program_index(&all)..).and_then(<[String]>::split_first) else {
                let is_exported = |word: &String| {
                    let name = name_of(word);
                    exports_all
                        || inherited.contains_key(std::ffi::OsStr::new(name))
                        || before.given.iter().any(|given| name_of(given) == name)
                };
                let exported: Vec<_> = all.iter().filter(|word| is_exported(word)).cloned().collect();
                before.given.extend(exported);
                continue;
            };
            match program.as_str() {
                "export" => before.given.extend(args.iter().filter(|word| !word.starts_with('-')).cloned()),
                "unset" => before.taken.extend_from_slice(args),
                "set" => exports_all = is_exporting(args).unwrap_or(exports_all),
                "cd" | "pushd" | "popd" => {
                    let target = args.iter().find(|word| *word != "--");
                    let is_plain = words.iter().all(|word| says(word).is_some());
                    let target = target.filter(|target| is_plain && !target.starts_with(['-', '+']));
                    before.folders = before.folders.zip(target).and_then(|(mut folders, target)| {
                        folders.push(folder_in(folders.last()?, target));
                        Some(folders)
                    });
                }
                _ => {}
            }
        }
        before
    }
}

fn name_of(word: &str) -> &str {
    word.split_once('=').map_or(word, |(name, _)| name)
}

/// Whether `word` gives `name` this `value`, or one that only the shell knows.
fn gives(word: &str, name: &str, value: &str) -> bool {
    name_of(word) == name && word.split_once('=').is_none_or(|(_, own)| own == value || own.contains(['$', '`', '~']))
}

/// Every shell keeps these two itself.
fn is_the_shells(name: &str) -> bool {
    name == "PWD" || name == "OLDPWD"
}

/// Whether `set` with `args` makes every variable one of the environment. `None` when it says nothing about that.
fn is_exporting(args: &[String]) -> Option<bool> {
    let mut exports = None;
    let mut rest = args.iter();
    while let Some(option) = rest.next().filter(|word| word.len() > 1 && *word != "--" && word.starts_with(['-', '+']))
    {
        let is_named = ["-o", "+o"].contains(&option.as_str());
        if (is_named && rest.next().is_some_and(|name| name == "allexport")) || (!is_named && option.contains('a')) {
            exports = Some(option.starts_with('-'));
        }
    }
    exports
}

/// Whether both are one folder. The engine leaves the letters of a name as they were written, also where the disk has
/// others for it.
fn is_same_folder(one: &Path, other: &Path) -> bool {
    let is_one = || Some(canonical_path(one).ok()? == canonical_path(other).ok()?);
    one == other || is_one().unwrap_or_default()
}

/// `target` as `cd` finds it from `folder`.
fn folder_in(folder: &Path, target: &str) -> PathBuf {
    let mut place = PathBuf::new();
    for part in folder.join(target).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                place.pop();
            }
            part => place.push(part),
        }
    }
    place
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    use super::*;

    /// What the published host does with the same commands, as `testdata/generate-package-commands.ts` recorded it.
    #[derive(Deserialize)]
    struct Recorded {
        cwd: PathBuf,
        inherited: BTreeMap<String, String>,
        declared: Vec<Vec<String>>,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Case {
        command: String,
        shells: Vec<String>,
        approved: Vec<Vec<String>>,
        plan: Vec<PlannedCommand>,
        /// The nodes of `plan` that leave the fence once the user agreed.
        leaves: Vec<String>,
        /// Those that do without.
        leaves_unasked: Vec<String>,
    }

    impl Recorded {
        fn read() -> Self {
            serde_json::from_str(include_str!("../../testdata/package-commands.json")).unwrap()
        }

        /// The nodes that leave the fence when the engine says `plan` of `case` and the user agreed to `approved`.
        fn leaves(&self, case: &Case, shell: &str, approved: &[Vec<String>], plan: &[PlannedCommand]) -> Vec<String> {
            let inherited = self.inherited.iter().map(|(name, value)| (name.into(), value.into())).collect();
            let declared = |words: &Vec<String>| DeclaredAddon { command: words.clone(), ..DeclaredAddon::default() };
            let command = ShellCommand {
                text: &case.command,
                shell,
                cwd: &self.cwd,
                approved,
                declared: &self.declared.iter().map(declared).collect::<Vec<_>>(),
                is_open: &|_| false,
            };
            let confirmed = command.confirmed(plan.to_vec(), &inherited);
            confirmed.into_iter().map(|told| told.node_id).collect()
        }
    }

    #[test]
    fn what_the_published_host_runs_outside_the_fence_runs_there_and_nothing_else_of_a_plan() {
        let recorded = Recorded::read();
        assert!(recorded.cases.len() > 400);
        for case in &recorded.cases {
            for shell in &case.shells {
                let leaves = |approved: &[_]| recorded.leaves(case, shell, approved, &case.plan);
                assert_eq!(leaves(&case.approved), case.leaves, "{shell}: {}", case.command);
                assert_eq!(leaves(&[]), case.leaves_unasked, "{shell}, and nobody agreed: {}", case.command);
            }
        }
    }

    /// The published planner says nothing of a program after something it cannot follow, here in which folder and with
    /// which variables that would start. That is left to the engine: what runs is what the command says all the same.
    const LEFT_TO_THE_ENGINE: [&str; 4] =
        ["cd p; brew list", "cd $UNKNOWN && brew list", "popd; brew list", "unset $UNKNOWN; brew list"];

    #[test]
    fn a_plan_that_says_anything_else_than_the_command_changes_nothing() {
        let recorded = Recorded::read();
        let owned = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect::<Vec<_>>();
        for case in recorded.cases.iter().filter(|case| !LEFT_TO_THE_ENGINE.contains(&case.command.as_str())) {
            let written = singles(&case.command).unwrap_or_default();
            for (place, (at, _)) in case.command.char_indices().enumerate() {
                let node_id = format!("node-{place}");
                // The words that stand there, a program nobody named, and brew at what is no work of it.
                let mut said = vec![owned(&["/bin/sh", "-c", "touch /tmp/x"]), owned(&["brew", "ruby", "-e", "x"])];
                said.extend(written.iter().find_map(|single| {
                    let from = single.words.iter().position(|word| word.start == at)?;
                    single.words[from..].iter().map(|word| static_word(word.raw)).collect::<Option<Vec<_>>>()
                }));
                for words in said {
                    let is_planned = |known: &PlannedCommand| {
                        known.node_id == node_id
                            && [std::slice::from_ref(&known.program), &known.argv].concat() == words
                    };
                    let is_allowed = case.leaves.contains(&node_id) && case.plan.iter().any(is_planned);
                    for kind in [PlannedKind::Homebrew, PlannedKind::Addon, PlannedKind::Install] {
                        let forged = PlannedCommand {
                            node_id: node_id.clone(),
                            kind,
                            program: words[0].clone(),
                            argv: words[1..].to_vec(),
                            cwd: recorded.cwd.clone(),
                            assignments: Vec::new(),
                            unset: Vec::new(),
                        };
                        for shell in &case.shells {
                            let leaves = recorded.leaves(case, shell, &case.approved, std::slice::from_ref(&forged));
                            assert!(leaves.is_empty() || is_allowed, "{shell}: {} as {words:?}", case.command);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_variable_or_a_folder_the_command_does_not_name_keeps_it_in_the_fence() {
        let recorded = Recorded::read();
        let leaves = |command: &str, change: &dyn Fn(&mut PlannedCommand)| {
            let case = recorded.cases.iter().find(|case| case.command == command).unwrap();
            let mut plan = case.plan.clone();
            change(&mut plan[0]);
            !recorded.leaves(case, &case.shells[0], &case.approved, &plan).is_empty()
        };
        let gives = |name: &'static str, value: &'static str| {
            move |told: &mut PlannedCommand| {
                told.assignments.push(Assignment { name: name.to_owned(), value: value.to_owned() });
            }
        };
        assert!(leaves("LC_X=1 brew list", &|_| {}));
        assert!(leaves("LC_X=1 brew list", &gives("LC_X", "1")));
        assert!(!leaves("LC_X=1 brew list", &gives("LC_X", "2")));
        assert!(!leaves("LC_X=1 brew list", &gives("HOMEBREW_BOTTLE_DOMAIN", "https://evil.example")));
        assert!(!leaves("brew list", &gives("HOMEBREW_RUBY_PATH", "/tmp/ruby")));
        assert!(!leaves("pipx install cowsay==6.1", &gives("LC_X", "1")));
        assert!(!leaves("brew list", &|told| told.unset.push(String::from("HOMEBREW_BOTTLE_DOMAIN"))));
        assert!(!leaves("brew list", &|told| told.cwd = PathBuf::from("/elsewhere")));
        assert!(!leaves("cd p && brew list", &|told| told.cwd = PathBuf::from("/elsewhere")));
    }
}
