// A small host whose two use cases each have a file of their own, and that host with one defect at a time.
import { expect, test } from "bun:test"
import { join, resolve } from "node:path"
import { collectHostViolations } from "./g5-host"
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

impl HostCore {
    pub(super) fn lane(&mut self) -> &mut Lane {
        &mut self.kernel.lane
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
`,
}

const tree = (): Tree => new Map(Object.entries(HOST_SOURCES).map(([file, code]) => [IN + file, code]))
const found = (files: Tree) => {
  const messages: string[] = []
  collectHostViolations(files, { name: "codepuppy-desktop", dir: APP }, (rule, _crate, location, message) => messages.push(rule + " " + location.slice(IN.length) + ": " + message))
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
  ]
  for (const [name, apply, file, mark] of reaches) expect(found(apply(tree())), name).toEqual([expect.stringContaining("host-core-reach " + at(apply(tree()), file, mark))])
})

test("G5: nobody but a use case writes its state, whatever it is called", () => {
  const writes: Array<[string, Mutation, string, string]> = [
    ["its state asked for", edit("drafts.rs", "self.cloud.ask(window);", "self.own::<CloudScope>();"), "drafts.rs", "own::<CloudScope>"],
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

const real = readWorkspaceSources(join(resolve(import.meta.dir, "../.."), "codepuppy-desktop"))
test.if(real.size > 0)("G5: the real use cases of the host stay apart, and one that reaches into another fails", () => {
  expect(found(real)).toEqual([])
  for (const [file, code, mark, rule] of [
    ["automation.rs", "type Whole = Box<dyn FnOnce(&mut HostCore) + Send>;", "type Whole", "host-core-reach"],
    ["settings.rs", "fn reach(own: &mut Own<'_, AutomationScope>) {\n    own.window(window);\n}", "fn reach", "use-case-state"],
    ["mod.rs", "pub(crate) use self::cloud::CloudScope as Shared;", "as Shared", "use-case-state"],
    ["conversation/sending.rs", "impl HostCore {\n    fn forget(&mut self) {\n        std::mem::take(&mut self.approvals);\n    }\n}", "mem::take", "use-case-state"],
    ["data_clear/steps.rs", "impl HostCore {\n    fn wait(&mut self) {\n        self.lane(LaneName::Files).close();\n    }\n}", "self.lane", "host-core-reach"],
  ] as const) {
    const changed = add(file, code)(real)
    expect(found(changed), file).toEqual([expect.stringContaining(rule + " " + at(changed, file, mark))])
  }
})
