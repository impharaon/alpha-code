// A small host whose two use cases each have a file of their own, and that host with one defect at a time.
import { expect, test } from "bun:test"
import { join, resolve } from "node:path"
import planTables from "./baseline/plan-tables.json"
import { collectHostViolations, type HostCheckOptions, readHostUseCases } from "./g5-host"
import {
  analyzeHostMethods,
  compactHostMethods,
  compareHostScopes,
  enforcedMethodIndex,
  evaluateHintAnswer,
  HINT_ANSWERS,
  LOOKED_THROUGH,
  methodLineSpans,
  readPriorEnforcedMethods,
  REVIEWED_HINTS,
  type ReviewedHint,
} from "./g5-methods"
import { extractDesignScopes, type PlanTablesSnapshot } from "./plan-tables"
import { readWorkspaceSources } from "./rules"

type Tree = Map<string, string>
type Mutation = (tree: Tree) => Tree
const APP = "apps/desktop"
const IN = APP + "/src/application/"

/** The files of the host; `mod.rs` is added to the application module of a tree. */
export const HOST_SOURCES: Record<string, string> = {
  "mod.rs": `
mod cloud;
mod drafts;
mod receipts;
mod use_cases;

use std::cell::RefCell;
use std::rc::Rc;

use self::cloud::{CloudEffect, CloudScope};
use self::drafts::{DraftWindow, DraftsScope};

struct HostCore {
    kernel: Kernel,
    windows: Windows,
    drafts: DraftsScope,
    cloud: CloudScope,
}

pub struct DesktopHost {
    core: Rc<RefCell<HostCore>>,
}

impl DesktopHost {
    fn assemble() -> Self {
        let cloud = CloudScope::start();
        let core = HostCore { kernel: Kernel, windows: Windows, drafts: DraftsScope::default(), cloud };
        Self { core: Rc::new(RefCell::new(core)) }
    }
}

impl Kernel {
    pub(super) fn lane(&mut self) -> &mut Lane {
        &mut self.lane
    }
}

impl HostCore {
    pub(super) fn lane(&mut self) -> &mut Lane {
        self.windows.changed();
        self.kernel.lane()
    }
}

impl Drop for HostCore {
    fn drop(&mut self) {}
}
`,
  "receipts.rs": `use super::*;

pub(super) type Settle<S> = Box<dyn FnOnce(&mut Own<'_, S>, Standing, &mut Effects) + Send>;
`,
  "use_cases.rs": `use super::*;

pub(super) trait UseCase: Sized {
    fn own(core: &mut HostCore) -> Own<'_, Self>;
}

impl<S: UseCase> Own<'_, S> {
    pub(super) fn window(&mut self, window: u64) -> Option<&mut S::Window> {
        self.windows.get_mut(&window)
    }
}

macro_rules! use_cases {
    ($($case:ident($scope:ident, $window:ty, $effect:ty): $state:ident, $carry:ident;)+) => {
        $(impl UseCase for $scope {
            fn own(core: &mut HostCore) -> Own<'_, Self> {
                Own { state: &mut core.$state, windows: &mut core.windows }
            }
        })+
    };
}

use_cases! {
    Drafts(DraftsScope, DraftWindow, ()): drafts, drafts_effect;
    Cloud(CloudScope, (), CloudEffect): cloud, cloud_effect;
}
`,
  "drafts.rs": `use super::*;

#[derive(Default)]
pub(super) struct DraftsScope {
    revision: u64,
}

pub(crate) struct DraftWindow {
    text: String,
}

/// What a page is drawn from.
struct Page<'a> {
    cloud: &'a CloudScope,
}

impl HostCore {
    fn save(&mut self, window: u64) {
        let work = move || -> Settle<DraftsScope> { Box::new(move |own, _, _| own.revision += 1) };
        self.submit(work);
        self.drafts.revision += 1;
        self.cloud.ask(window);
        self.own::<CloudScope>().answered(window);
        if self.cloud == Page::none() {
            Self::told(&self.cloud);
        }
    }

    fn told(_: &CloudScope) {}
}

impl DesktopHost {
    pub fn press(&self, window: u64) {
        let mut guard = self.core.borrow_mut();
        let core = &mut *guard;
        core.save(window);
        core.drafts = DraftsScope::default();
    }
}
`,
  "cloud.rs": `use super::*;

#[derive(PartialEq)]
pub(super) struct CloudScope {
    asked: Vec<u64>,
}

pub(super) enum CloudEffect {
    Asked,
}

impl CloudScope {
    pub(super) fn start() -> Self {
        Self { asked: Vec::new() }
    }

    pub(super) fn ask(&mut self, window: u64) {
        self.last().push(window);
    }

    fn last(&mut self) -> &mut Vec<u64> {
        &mut self.asked
    }
}

impl Own<'_, CloudScope> {
    pub(super) fn answered(&mut self, window: u64) {
        self.closed(window);
    }

    fn closed(&mut self, window: u64) {
        self.asked.retain(|asked| *asked != window);
    }
}
`,
}

/** What of that host counts as looked through. It is a list of its own: which files of the application are on theirs says
 * nothing of a small host whose parts happen to be called the same. */
const SMALL = ["settings.rs"]

const tree = (): Tree => new Map(Object.entries(HOST_SOURCES).map(([file, code]) => [IN + file, code]))
const found = (files: Tree, options?: HostCheckOptions) => {
  const messages: string[] = []
  collectHostViolations(
    files,
    { name: "codepuppy-desktop", dir: APP },
    (rule, _crate, location, message) => messages.push(rule + " " + location.slice(IN.length) + ": " + message),
    { lookedThrough: SMALL, ...options },
  )
  return messages
}
/** Where `mark` is written last. */
const at = (files: Tree, file: string, mark: string) => {
  const code = files.get(IN + file)!
  expect(code, file).toContain(mark)
  return file + ":" + code.slice(0, code.lastIndexOf(mark)).split("\n").length + ": "
}
const add = (file: string, code: string): Mutation => files => new Map(files).set(IN + file, (files.get(IN + file) ?? "") + "\n" + code + "\n")
const edit = (file: string, from: string, to: string): Mutation => files => {
  expect(files.get(IN + file)).toContain(from)
  return new Map(files).set(IN + file, files.get(IN + file)!.replace(from, to))
}
const both = (...steps: Mutation[]): Mutation => files => steps.reduce((current, apply) => apply(current), files)

test("G5: the use cases of a host stay apart, and naming one to read it or in a test is no violation", () => {
  expect(found(tree())).toEqual([])
  for (const apply of [
    add("drafts.rs", "#[cfg(test)]\nmod tests {\n    fn all(core: &mut super::HostCore) -> &mut super::CloudScope {\n        &mut core.cloud\n    }\n}"),
    add("drafts/parts.rs", "impl DraftsScope {\n    fn forget(own: &mut Own<'_, DraftsScope>) {\n        **own = DraftsScope::default();\n    }\n}"),
    add("drafts.rs", "fn quota(state: &mut State) {\n    state.cloud = 1;\n    state.props.drafts = 2;\n}"),
  ]) expect(found(apply(tree()))).toEqual([])
})

test("G5: nobody hands the whole host on, whatever it is called", () => {
  const reaches: Array<[string, Mutation, string, string]> = [
    ["a receipt of the whole host", add("drafts.rs", "type Then = Box<dyn FnOnce(&mut HostCore) + Send>;"), "drafts.rs", "type Then"],
    ["an alias", add("drafts.rs", "type Everything = super::HostCore;\nfn keep(_: Settle<Everything>) {}"), "drafts.rs", "type Everything"],
    ["a renamed import", add("drafts.rs", "use super::HostCore as Everything;"), "drafts.rs", "as Everything"],
    ["a helper function", add("drafts.rs", "pub(super) fn reach(core: &mut HostCore, act: impl FnOnce()) {\n    act();\n}"), "drafts.rs", "fn reach(core"],
    ["a helper that makes room for it", add("drafts.rs", "fn reach(host: &DesktopHost) -> std::cell::RefMut<'_, HostCore> {\n    host.core.borrow_mut()\n}"), "drafts.rs", "RefMut"],
    ["a re-export", add("mod.rs", "pub(crate) use self::HostCore as Everything;"), "mod.rs", "as Everything"],
    ["a re-export of its own module", add("mod.rs", "mod inner {\n    pub(super) use super::HostCore;\n}"), "mod.rs", "use super::HostCore;"],
    ["a closure of a method", add("drafts.rs", "impl HostCore {\n    fn then(&mut self, act: impl FnOnce(&mut Self)) {\n        act(self);\n    }\n}"), "drafts.rs", "FnOnce(&mut Self)"],
    ["a trait of it", add("drafts.rs", "impl Reach for HostCore {}"), "drafts.rs", "impl Reach"],
    ["one of its methods as a value", add("drafts.rs", "fn later() -> usize {\n    HostCore::save as usize\n}"), "drafts.rs", "HostCore::save"],
    ["another handle on it", add("drafts.rs", "impl DesktopHost {\n    fn later(&self) {\n        keep(Rc::clone(&self.core));\n    }\n}"), "drafts.rs", "Rc::clone"],
    ["the inside of a macro", add("drafts.rs", "later!(|core: &mut HostCore| core.save(1));"), "drafts.rs", "later!"],
    ["a lane of the kernel", edit("drafts.rs", "        core.save(window);\n", "        core.lane().push(window);\n"), "drafts.rs", "core.lane()"],
    ["a lane asked of the kernel itself", edit("drafts.rs", "self.cloud.ask(window);", "self.kernel.lane().push(window);"), "drafts.rs", "self.kernel.lane()"],
  ]
  for (const [name, apply, file, mark] of reaches) expect(found(apply(tree())), name).toEqual([expect.stringContaining("host-core-reach " + at(apply(tree()), file, mark))])
})

test("G5: nobody but a use case writes its state, whatever it is called", () => {
  const writes: Array<[string, Mutation, string, string]> = [
    ["its state asked for", edit("drafts.rs", "self.cloud.ask(window);", "self.own::<CloudScope>();"), "drafts.rs", "own::<CloudScope>();"],
    ["its state asked for to write in its window", edit("drafts.rs", "self.cloud.ask(window);", "self.own::<CloudScope>().window(window);"), "drafts.rs", "own::<CloudScope>().window"],
    ["what its module keeps to itself", edit("drafts.rs", "self.cloud.ask(window);", "self.own::<CloudScope>().closed(window);"), "drafts.rs", "own::<CloudScope>().closed"],
    ["what no module offers", edit("drafts.rs", "self.cloud.ask(window);", "self.own::<CloudScope>().forget(window);"), "drafts.rs", "own::<CloudScope>().forget"],
    ["what another module says it offers", add("drafts.rs", "impl Own<'_, CloudScope> {\n    pub(super) fn forget(&mut self) {}\n}"), "drafts.rs", "impl Own<'_, CloudScope>"],
    ["a receipt of it", add("drafts.rs", "fn keep(_: Settle<CloudScope>) {}"), "drafts.rs", "fn keep("],
    ["what it keeps in a window", add("cloud.rs", "fn keep(_: &mut DraftWindow) {}"), "cloud.rs", "fn keep("],
    ["an alias", add("drafts.rs", "type Theirs = super::cloud::CloudScope;"), "drafts.rs", "type Theirs"],
    ["a renamed import", add("drafts.rs", "use super::cloud::CloudScope as Theirs;"), "drafts.rs", "as Theirs"],
    ["a re-export", add("mod.rs", "pub(super) use self::cloud::CloudScope as Theirs;"), "mod.rs", "as Theirs"],
    ["a re-export under its name", add("mod.rs", "pub(crate) use self::cloud::CloudScope;"), "mod.rs", "pub(crate) use self::cloud"],
    ["a helper function", add("cloud.rs", "pub(super) fn reach(own: Own<'_, CloudScope>) -> &mut Vec<u64> {\n    &mut own.asked\n}"), "cloud.rs", "fn reach(own"],
    ["a helper of the state", edit("cloud.rs", "    fn last(", "    pub(super) fn last("), "cloud.rs", "fn last("],
    ["a helper of the host", add("cloud.rs", "impl HostCore {\n    pub(super) fn asked(&mut self) -> &mut Vec<u64> {\n        &mut self.cloud.asked\n    }\n}"), "cloud.rs", "fn asked("],
    ["a member everybody can write", edit("cloud.rs", "    asked: Vec<u64>,", "    pub(super) asked: Vec<u64>,"), "cloud.rs", "pub(super) asked"],
    ["a member of its windows", edit("drafts.rs", "    text: String,", "    pub(crate) text: String,"), "drafts.rs", "pub(crate) text"],
    ["a new state", edit("drafts.rs", "self.cloud.ask(window);", "self.cloud = Default::default();"), "drafts.rs", "self.cloud = "],
    ["a new state by a local", edit("drafts.rs", "        core.save(window);\n", "        core.cloud = Default::default();\n"), "drafts.rs", "core.cloud = "],
    ["a new state on the spot", edit("drafts.rs", "        core.save(window);\n", "        self.core.borrow_mut().cloud = Default::default();\n"), "drafts.rs", ".cloud = "],
    ["its state taken", edit("drafts.rs", "self.cloud.ask(window);", "std::mem::take(&mut self.cloud);"), "drafts.rs", "mem::take"],
    ["its state lent", edit("drafts.rs", "self.cloud.ask(window);", "let theirs = &mut self.cloud;"), "drafts.rs", "let theirs"],
    ["a member of the host for everybody", edit("mod.rs", "    windows: Windows,\n", "    windows: Windows,\n    last_error: Option<u8>,\n"), "mod.rs", "last_error"],
  ]
  for (const [name, apply, file, mark] of writes) expect(found(apply(tree())), name).toEqual([expect.stringContaining("use-case-state " + at(apply(tree()), file, mark))])
})

test("G5: what is of one use case, or of none, is no method of the host", () => {
  const method = (body: string, file = "settings.rs") => add(file, "impl HostCore {\n    fn it(&mut self) {\n        " + body + "\n    }\n}")
  const misplaced: Array<[string, Mutation, string, string?]> = [
    ["one use case", method("self.cloud.ask(1);"), "cloud alone"],
    ["one use case and its windows", method("self.cloud.ask(1);\n        self.windows.redraw(1);"), "cloud alone"],
    ["one use case by its state", method("self.own::<CloudScope>().answered(1);"), "cloud alone"],
    ["one use case through another method", both(method("self.ask_cloud();"), add("drafts.rs", "impl HostCore {\n    fn ask_cloud(&mut self) {\n        self.cloud.ask(1);\n    }\n}")), "cloud alone"],
    ["the kernel", method("self.kernel.redraw();"), "kernel alone"],
    ["nothing", method("later(1);"), "no use case"],
    ["the windows", method("self.windows.redraw(1);"), "no use case"],
    ["one use case in a module below", method("self.cloud.ask(1);", "settings/rows.rs"), "cloud alone", "settings/rows.rs"],
  ]
  for (const [name, apply, why, file = "settings.rs"] of misplaced) {
    const files = apply(tree())
    expect(found(files), name).toEqual([expect.stringContaining("host-core-method " + at(files, file, "fn it("))])
    expect(found(files)[0], name).toContain(why)
  }
  for (const apply of [
    method("self.cloud.ask(1);\n        self.drafts.save(1);"),
    method("self.cloud.ask(1);\n        self.kernel.redraw();"),
    method("self.kernel.redraw();\n        self.windows.redraw(1);"),
    method("self.save(1);"),
    add("settings.rs", "impl DesktopHost {\n    fn it(&self) {\n        self.core.borrow_mut().cloud.ask(1);\n    }\n}"),
  ]) expect(found(apply(tree()))).toEqual([])
})

test("G5: a host that cannot be read passes nothing", () => {
  const unread: Array<[Mutation, string]> = [
    [edit("use_cases.rs", "use_cases! {\n    Drafts", "cases! {\n    Drafts"), "no use_cases! lists the use cases of the host"],
    [edit("mod.rs", "pub struct DesktopHost {", "pub struct Host {"), "DesktopHost keeps no RefCell of its state"],
    [edit("mod.rs", "struct HostCore {", "struct Core {"), "HostCore is not defined"],
    [edit("cloud.rs", "struct CloudScope {", "struct Clouds {"), "the state CloudScope of a use case has no module of its own"],
  ]
  for (const [apply, why] of unread) expect(found(apply(tree())), why).toContainEqual(expect.stringContaining(why))
  // Every defect counts, not the first of a file.
  expect(found(both(add("drafts.rs", "type One = HostCore;"), add("drafts.rs", "type Two = CloudScope;"))(tree()))).toHaveLength(2)
})

const repoRoot = resolve(import.meta.dir, "../..")
const real = readWorkspaceSources(join(repoRoot, "codepuppy-desktop"))
const realDesignScopes = (planTables as PlanTablesSnapshot).tables.designScopes ?? []

test("G5: B1 host-methods report scans every production file of src/application, sorts new first, and compact stays under 6000 chars", () => {
  const before = add("drafts.rs", "impl HostCore {\n    fn old_hint(&mut self) {\n        self.cloud.ask(1);\n    }\n}")(tree())
  const after = add("cloud.rs", "impl HostCore {\n    fn new_hint(&mut self) {\n        self.windows.redraw(1);\n    }\n}")(before)
  const report = analyzeHostMethods(after, { name: "codepuppy-desktop", dir: APP }, { lookedThrough: SMALL, priorFiles: before })
  expect(report.kind).toBe("report")
  expect(report.counts.totalFiles).toBe(Object.keys(HOST_SOURCES).length)
  expect(report.counts.totalHints).toBe(3)
  expect(report.counts.newHints).toBe(1)
  expect(report.counts.oldHints).toBe(2)
  expect(report.hints.map(h => `${h.file}::${h.method}:${h.age}:${h.useCase}`)).toEqual([
    "cloud.rs::new_hint:new:none",
    "drafts.rs::told:old:none",
    "drafts.rs::old_hint:old:cloud",
  ])
  const compact = compactHostMethods(report)
  expect(JSON.stringify(compact).length).toBeLessThan(6000)
  expect(compact.topHints.length + compact.omitted).toBe(report.hints.length)
})

test("G5: B2 five reviewed answers stand beside (file, method, touchDigest) and go void when what the method touches changes", () => {
  expect([...HINT_ANSWERS]).toEqual([
    "violation",
    "coordination of several domains",
    "window",
    "pure helper",
    "not clear",
  ])
  const withWin = add("settings.rs", "impl HostCore {\n    fn only_win(&mut self) {\n        self.windows.redraw(1);\n    }\n}")(tree())
  const baseReport = analyzeHostMethods(withWin, { name: "codepuppy-desktop", dir: APP }, { lookedThrough: SMALL })
  const hint = baseReport.hints.find(h => h.file === "settings.rs" && h.method === "only_win")!
  expect(hint).toBeDefined()
  expect(hint.touchDigest).toMatch(/^[0-9a-f]{16}$/)

  for (const exemptAnswer of ["coordination of several domains", "window", "pure helper"] as const) {
    const reviewed: ReviewedHint[] = [{ file: "settings.rs", method: "only_win", touchDigest: hint.touchDigest, answer: exemptAnswer, reason: "proved in one sentence" }]
    expect(evaluateHintAnswer("settings.rs", "only_win", hint.touchDigest, reviewed).exempt, exemptAnswer).toBe(true)
    expect(found(withWin, { reviewed }), exemptAnswer).toEqual([])
  }
  for (const failingAnswer of ["violation", "not clear"] as const) {
    const reviewed: ReviewedHint[] = [{ file: "settings.rs", method: "only_win", touchDigest: hint.touchDigest, answer: failingAnswer, reason: "triage" }]
    expect(evaluateHintAnswer("settings.rs", "only_win", hint.touchDigest, reviewed).exempt, failingAnswer).toBe(false)
    expect(found(withWin, { reviewed }), failingAnswer).toEqual([expect.stringContaining(`reviewed as "${failingAnswer}"`)])
  }

  // Mutating what `only_win` touches changes its touchDigest and voids the previously exempt answer.
  const mutated = edit("settings.rs", "self.windows.redraw(1);", "self.cloud.ask(1);")(withWin)
  const reviewed: ReviewedHint[] = [{ file: "settings.rs", method: "only_win", touchDigest: hint.touchDigest, answer: "window", reason: "window only" }]
  const mutatedReport = analyzeHostMethods(mutated, { name: "codepuppy-desktop", dir: APP }, { lookedThrough: SMALL, reviewed })
  expect(mutatedReport.voidAnswers).toHaveLength(1)
  expect(mutatedReport.voidAnswers[0]!.method).toBe("only_win")
  expect(mutatedReport.voidAnswers[0]!.actualDigest).not.toBe(hint.touchDigest)
  expect(found(mutated, { reviewed })).toEqual([expect.stringContaining('reviewed answer "window" is void')])
})

test("G5: B3 a method moved from an enforced file into an unlisted file is reported by name and never vanishes", () => {
  const before = add("settings.rs", "impl HostCore {\n    fn moved_method(&mut self) {\n        self.cloud.ask(1);\n        self.drafts.revision += 1;\n    }\n}")(tree())
  expect(found(before)).toEqual([])
  const priorEnforced = enforcedMethodIndex(before, { name: "codepuppy-desktop", dir: APP }, SMALL)
  expect(priorEnforced.get("moved_method")).toBe("settings.rs")

  // Move `moved_method` out of enforced `settings.rs` into unlisted `drafts.rs`.
  const after = add("drafts.rs", "impl HostCore {\n    fn moved_method(&mut self) {\n        self.cloud.ask(1);\n    }\n}")(tree())
  expect(found(after, { priorEnforced })).toEqual([
    expect.stringContaining("host-core-method " + at(after, "drafts.rs", "fn moved_method") + "moved_method moved from enforced settings.rs into unlisted drafts.rs"),
  ])
  const report = analyzeHostMethods(after, { name: "codepuppy-desktop", dir: APP }, { lookedThrough: SMALL, priorFiles: before })
  expect(report.movedFromEnforced).toEqual([expect.objectContaining({ method: "moved_method", from: "settings.rs", to: "drafts.rs" })])
  expect(report.hints.find(h => h.method === "moved_method")?.movedFromEnforced).toBe("settings.rs")
})

test("G5: B/C/D reading fails loudly, parens/macros cannot hide HostCore methods, and doc comments belong only to their own fn", () => {
  // B: empty workspace, unreadable host, unparseable Rust body, and non-git history all throw loudly.
  expect(() => analyzeHostMethods(new Map())).toThrow(/no Rust sources/)
  expect(() => analyzeHostMethods(new Map([[IN + "empty.rs", "fn x() {}"]]))).toThrow(/cannot parse desktop host/)
  expect(() => readPriorEnforcedMethods("/tmp")).toThrow(/cannot read git revision/)
  const broken = add("settings.rs", "impl HostCore {\n    fn broken(&mut self) { if }\n}")(tree())
  expect(() => found(broken)).toThrow(/failed to parse/)

  // C: parenthesized / deref / local-alias receiver cannot bypass single-domain enforcement or digest invalidation.
  for (const body of ["let _ = &(self).cloud;", "let _ = ((self)).cloud.ask(1);", "let _ = (*self).cloud;", "let me = self; me.cloud.ask(1);"]) {
    const paren = add("settings.rs", `impl HostCore {\n    fn sneaky(&mut self) {\n        ${body}\n    }\n}`)(tree())
    expect(found(paren), body).toEqual([expect.stringContaining("sneaky is a method of HostCore and touches cloud alone")])
  }
  // C: macro defining `impl HostCore` or invoked inside `impl HostCore` is refused.
  const macroImpl = add("runtimes/dispatch.rs", "macro_rules! gen_host { () => { impl HostCore { fn hidden(&self) { let _ = &self.cloud; } } }; }\ngen_host!();")(tree())
  expect(found(macroImpl)).toContainEqual(expect.stringContaining("macro gen_host mentions HostCore"))
  const macroInImpl = add("drafts.rs", "impl HostCore {\n    gen_methods!();\n}")(tree())
  expect(found(macroInImpl)).toContainEqual(expect.stringContaining("macro gen_methods! inside impl HostCore"))

  // D: methodLineSpans includes a method's own leading doc comment and NEVER attributes the next method's comment to the prior fn.
  const sample = [
    "impl HostCore {",
    "    /// Own comment of first.",
    "    fn first(&self) {",
    "        let _ = 1;",
    "    }",
    "",
    "    /// Next method doc comment.",
    "    /// Second line of next doc.",
    "    fn second(&self) {",
    "        let _ = 2;",
    "    }",
    "}",
  ].join("\n")
  expect(methodLineSpans(sample, "sample.rs")).toEqual([
    { name: "first", startLine: 2, endLine: 5 },
    { name: "second", startLine: 7, endLine: 11 },
  ])
})

test("G5: B4 scope reconciliation reads both use_cases.rs and Design §6.14 without a third list", () => {
  const sampleDesign = extractDesignScopes(`
### 6.14 模块内部结构与接口分工
| 组 | 状态 |
| --- | --- |
| Drafts | DraftsScope |
| Phantom | PhantomScope |
`)
  const cases = readHostUseCases(tree(), { name: "codepuppy-desktop", dir: APP })
  const diff = compareHostScopes(cases, sampleDesign)
  expect(diff.registered.map(s => s.name)).toEqual(["Drafts", "Cloud"])
  expect(diff.design.map(d => d.group)).toEqual(["Drafts", "Phantom"])
  expect(diff.missingOwnerRow.map(s => s.name)).toEqual(["Cloud"])
  expect(diff.missingScope.map(d => d.group)).toEqual(["Phantom"])
})

/** The list of the application without the files these cases take for ones that are only observed, so that they say the
 * same once such a file is on the list. */
const PARTLY = LOOKED_THROUGH.filter(file => !["cloud.rs", "models.rs", "system/papers.rs"].includes(file))
/** What is said of the application, by its own list. */
const foundReal = (files: Tree, options?: HostCheckOptions) => found(files, { lookedThrough: LOOKED_THROUGH, ...options })

test.if(real.size > 0)("G5: the real use cases of the host stay apart, and one that reaches into another fails", () => {
  expect(foundReal(real)).toEqual([])
  expect(LOOKED_THROUGH.filter(file => !real.has(IN + file))).toEqual([])
  expect(LOOKED_THROUGH).toContain("runtimes.rs")
  for (const [file, code, mark, rule] of [
    ["automation.rs", "type Whole = Box<dyn FnOnce(&mut HostCore) + Send>;", "type Whole", "host-core-reach"],
    ["settings.rs", "fn reach(own: &mut Own<'_, AutomationScope>) {\n    own.window(window);\n}", "fn reach", "use-case-state"],
    ["mod.rs", "pub(crate) use self::cloud::CloudScope as Shared;", "as Shared", "use-case-state"],
    ["conversation/sending.rs", "impl HostCore {\n    fn forget(&mut self) {\n        std::mem::take(&mut self.approvals);\n        self.models.is_known();\n    }\n}", "mem::take", "use-case-state"],
    ["startup.rs", "impl HostCore {\n    fn is_known(&self) -> bool {\n        self.models.is_known()\n    }\n}", "fn is_known", "host-core-method"],
    ["runtimes.rs", "impl HostCore {\n    fn leak_runtime(&self) -> bool {\n        self.runtimes.drawn.is_empty()\n    }\n}", "fn leak_runtime", "host-core-method"],
    ["shell.rs", "impl HostCore {\n    fn is_arranged(&self) -> bool {\n        self.shell.is_known\n    }\n}", "fn is_arranged", "host-core-method"],
    // It joins the windows with the kernel, so that all there is to say is what it changes of that.
    ["data_clear/steps.rs", "impl HostCore {\n    fn wait(&mut self) {\n        self.windows.ids();\n        self.kernel.lane(LaneName::Files).close();\n    }\n}", "self.kernel.lane", "host-core-reach"],
  ] as const) {
    const changed = add(file, code)(real)
    expect(foundReal(changed), file).toEqual([expect.stringContaining(rule + " " + at(changed, file, mark))])
  }
  // A listed module covers its folder: the same method without the second use case is found there for where it stands, too.
  expect(LOOKED_THROUGH).toContain("conversation.rs")
  const astray = add("conversation/sending.rs", "impl HostCore {\n    fn forget(&mut self) {\n        std::mem::take(&mut self.approvals);\n    }\n}")(real)
  expect(foundReal(astray)).toEqual([
    expect.stringMatching(/^host-core-method conversation\/sending\.rs:\d+: forget .*touches approvals alone/),
    expect.stringContaining("use-case-state " + at(astray, "conversation/sending.rs", "mem::take")),
  ])

  // B2 real workspace: mutating reviewed `runtimes_effect` (enforced) voids its digest and fails G5;
  // so does `shows_account`, whose file is enforced as well, via `(self).cloud`. `open_uninstall_help` is in a file that is only observed:
  // its answer is void in the report, and the gate stays scoped to enforced files.
  const voidedRuntime = edit("runtimes.rs", "match effect {}", "let _ = &self.runtimes;\n        match effect {}")(real)
  expect(foundReal(voidedRuntime)).toEqual([expect.stringContaining('runtimes_effect')])
  expect(foundReal(voidedRuntime)[0]).toContain("void")
  const parenVoid = edit("account/overview.rs", "!self.windows.on_page(Surface::Account).is_empty()", "let _ = &(self).cloud;\n        !self.windows.on_page(Surface::Account).is_empty()")(real)
  expect(LOOKED_THROUGH).toContain("account/overview.rs")
  expect(foundReal(parenVoid)).toEqual([expect.stringMatching(/^host-core-method account\/overview\.rs:\d+: shows_account .*reviewed answer "window" is void/)])
  const observedVoid = edit("system/papers.rs", "self.windows.ask_system(window, SystemAsk::OpenLink(UNINSTALL_URL", "let _ = &(self).cloud;\n        self.windows.ask_system(window, SystemAsk::OpenLink(UNINSTALL_URL")(real)
  expect(PARTLY).not.toContain("system/papers.rs")
  expect(foundReal(observedVoid, { lookedThrough: PARTLY })).toEqual([])
  for (const [changed, file, method] of [[parenVoid, "account/overview.rs", "shows_account"], [observedVoid, "system/papers.rs", "open_uninstall_help"]] as const) {
    expect(analyzeHostMethods(changed, { name: "codepuppy-desktop", dir: APP }).voidAnswers, file).toEqual([expect.objectContaining({ file, method })])
  }
  // C real workspace: `(self).models` in enforced `startup.rs` is caught identically to `self.models`.
  const parenStartup = add("startup.rs", "impl HostCore {\n    fn paren_models(&self) -> bool {\n        (self).models.is_known()\n    }\n}")(real)
  expect(foundReal(parenStartup)).toEqual([expect.stringContaining("paren_models")])

  // B3 real workspace RED CASE 1: moving an enforced method out of `startup.rs` into unlisted `models.rs` fails by name.
  const priorEnforced = enforcedMethodIndex(real, { name: "codepuppy-desktop", dir: APP }, PARTLY)
  expect(priorEnforced.get("restore_models")).toBe("startup.rs")
  const movedReal = both(
    edit("startup.rs", "    fn restore_models(", "    fn _removed_restore_models("),
    add("models.rs", "impl HostCore {\n    fn restore_models(&mut self) {\n        let _ = &self.models;\n    }\n}"),
  )(real)
  expect(foundReal(movedReal, { lookedThrough: PARTLY, priorEnforced })).toContainEqual(expect.stringContaining("restore_models moved from enforced startup.rs into unlisted models.rs"))

  // A file that only its parent covers keeps its methods as well: none of them leaves unseen, and the record names it.
  const covered = "conversation/composer.rs"
  expect(LOOKED_THROUGH).not.toContain(covered)
  expect(priorEnforced.get("chat_folder")).toBe(covered)
  const leftFolder = both(
    edit(covered, "fn chat_folder(", "fn _removed_chat_folder("),
    add("models.rs", "impl HostCore {\n    fn chat_folder(&self) {\n        let _ = &self.models;\n    }\n}"),
  )(real)
  expect(foundReal(leftFolder, { lookedThrough: PARTLY, priorEnforced })).toContainEqual(expect.stringContaining("chat_folder moved from enforced conversation/composer.rs into unlisted models.rs"))
  const partly = analyzeHostMethods(leftFolder, { name: "codepuppy-desktop", dir: APP }, { lookedThrough: PARTLY, priorFiles: real })
  expect(partly.movedFromEnforced).toContainEqual(expect.objectContaining({ method: "chat_folder", from: covered, to: "models.rs" }))
  expect(partly.enforcedFiles).toContain(covered)
  expect(partly.enforcedFiles).toHaveLength(partly.counts.enforcedFiles)

  // B3 real workspace RED CASE 2: placing a `settings`-only method in unlisted `models.rs` is caught by enforced-scope guard even without priorEnforced.
  const leakedScope = add("models.rs", "impl HostCore {\n    fn moved_from_settings(&mut self) {\n        let _ = &self.settings;\n    }\n}")(real)
  expect(foundReal(leakedScope, { lookedThrough: PARTLY })).toEqual([expect.stringContaining("moved_from_settings")])

  // B4 real workspace: 17 registered scopes in use_cases.rs match all 17 rows in Design §6.14 (Sites & ToolRules present).
  const realCases = readHostUseCases(real, { name: "codepuppy-desktop", dir: APP })
  const scopes = compareHostScopes(realCases, realDesignScopes)
  expect(scopes.registered).toHaveLength(17)
  expect(scopes.design).toHaveLength(17)
  expect(scopes.missingOwnerRow).toEqual([])
  expect(scopes.missingScope).toEqual([])
  // Removing a row from Design §6.14 or adding an extra registered scope immediately reports the drift.
  const droppedSites = compareHostScopes(realCases, realDesignScopes.filter(d => !d.aliases.includes("Sites")))
  expect(droppedSites.missingOwnerRow.map(s => s.name)).toEqual(["Sites"])
  const droppedCase = compareHostScopes(realCases.filter(c => c.name !== "ToolRules"), realDesignScopes)
  expect(droppedCase.missingScope.map(d => d.group)).toEqual([expect.stringContaining("ToolRules")])

  // B1 real workspace report: live mutation coverage (never fixes today's hint total), 0 enforced violations, 0 void answers, compact < 6000 chars.
  const report = analyzeHostMethods(real, { name: "codepuppy-desktop", dir: APP }, { designScopes: realDesignScopes })
  const allAppRs = [...real.keys()].filter(f => f.startsWith(IN) && f.endsWith(".rs") && !/(?:^|\/)tests\.rs$|_test\.rs$|\/tests\//.test(f))
  expect(report.counts.totalFiles).toBe(allAppRs.length)
  expect(report.counts.enforcedViolations).toBe(0)
  expect(report.counts.voidAnswers).toBe(0)
  expect(report.counts.movedFromEnforced).toBe(0)
  const withAddedHint = add("models.rs", "impl HostCore {\n    fn synthetic_probe_hint(&self) { let _ = &self.models; }\n}")(real)
  const mutatedReport = analyzeHostMethods(withAddedHint, { name: "codepuppy-desktop", dir: APP }, { designScopes: realDesignScopes })
  expect(mutatedReport.counts.totalHints).toBe(report.counts.totalHints + 1)
  expect(mutatedReport.hints).toContainEqual(expect.objectContaining({ file: "models.rs", method: "synthetic_probe_hint" }))
  expect(REVIEWED_HINTS.length).toBeGreaterThanOrEqual(4)
  expect(JSON.stringify(compactHostMethods(report)).length).toBeLessThan(6000)
})
