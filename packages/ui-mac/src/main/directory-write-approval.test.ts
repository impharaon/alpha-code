import { writeLayerFile } from "../../../ext/host/main/layer-file"
import { expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync, statSync, symlinkSync, unlinkSync, renameSync } from "node:fs"
import { join } from "node:path"
import { tmpdir } from "node:os"
import { createDirectoryWriteApproval } from "./directory-write-approval"
import { bootFenceWorkspaceTruth } from "./process-fence-workspaces"
import { fenceRealpath, processFenceRulesCover, type ProcessFenceWriteRules } from "../../../ext/host/main/process-fence-profile"
import { plannedWritableTarget, planWriteApproval } from "./process-fence-plan"
import type { DirectoryAccessTarget } from "../../../ext/host/shared/directory-write-approval"
import { requestFingerprint } from "../shared/permission-fingerprint"
import { toPermissionRequest } from "../shared/engine-types"
import sample from "../../test-fixtures/engine-samples/permission-asked.json"
import type { SidecarListener } from "./server"
import { readFileSync, writeFileSync } from "node:fs"

async function disk(run: (value: Awaited<ReturnType<typeof fixture>>) => Promise<void>) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "directory-approval-")))
  try { await run(await fixture(root)) } finally { rmSync(root, { recursive: true, force: true }) }
}
async function fixture(root: string) {
  const home = join(root, "home"), state = join(root, "state"), outside = join(root, "outside"), protectedRoot = join(home, ".config/opencode")
  for (const path of [home, state, outside, protectedRoot]) mkdirSync(path, { recursive: true })
  const eligibility = { homeDir: home, appStateRoot: state, configFenceRoots: () => [protectedRoot], realpath: realpathSync.native, isDirectory: (path: string) => statSync(path).isDirectory() }
  const tracker = bootFenceWorkspaceTruth({ truthPath: join(state, "workspaces.json"), eligibility, store: {}, fs: { ...{ readFileSync, writeFileSync, renameSync, mkdirSync, rmSync }, writeLayerFile }, log: () => {}, onWritableChanged: () => {} })
  const granted = new Set<string>()
  const issued: [string, string | undefined][] = []
  let fail = false
  let scope: "protected" | "needs-approval" = "needs-approval"
  /** Runs while the sidecar is still resolving the write scope (the engine may cancel or time out the request meanwhile). */
  let whileScoping: (() => void) | undefined
  // R6 stand-in: a target under a granted location reads as writable, as main's own ledger answers.
  const covered = (path: string) => [...granted].some((root) => path === root || path.startsWith(`${root}/`))
  // A row covering a location's contents but not its node (`^<location>/.+`): "directory" yes, "file" no, as the profile answers.
  const contentsOnly = new Set<string>()
  // A rendered rule set this generation also applies (D22: a one-level row such as W21's `^<pnpm>/[^/]+$`), read as server.ts reads it.
  let rules: ProcessFenceWriteRules | undefined
  // server.ts readWriteScope for a target that is not frozen: a granted location reads as writable; otherwise R4's own judgement
  // names the folder and kind the card shows and grants (a new path directly in HOME as itself, a refused target as ineligible).
  const answerFor = (target: DirectoryAccessTarget) => {
    const answer = (outcome: "protected" | "writable" | "ineligible" | "needs-approval", realDirectory = plannedWritableTarget(target.directory, (p) => fenceRealpath(p)).target, kind: "directory" | "new-path" = "directory") => ({ absolute: target.absolute, outcome, realDirectory, kind })
    if (scope === "protected") return answer("protected")
    if (covered(target.absolute)) return answer("writable")
    const judged = planWriteApproval(eligibility, target)
    if (!judged.eligible) return answer("ineligible", judged.directory)
    return judged.kind === "new-path" ? answer("needs-approval", judged.root, "new-path") : answer("needs-approval")
  }
  const writes = (path: string, kind: "directory" | "file" | "reach" = "directory") => covered(path) || [...contentsOnly].some((root) => path.startsWith(`${root}/`) || (kind !== "file" && path === root)) || (!!rules && processFenceRulesCover(rules, path, kind))
  const sidecar: SidecarListener = { fenced: true, generationWrites: writes, grantWrite: async (path, kind) => { issued.push([path, kind]); if (fail) return { outcome: "failed", detail: "consume failed" }; granted.add(path); return { outcome: "granted" } }, probeWrite: async () => ({ outcome: "unknown" }), projectConfigView: async () => undefined, permissionRequest: async () => undefined, readWriteScope: async (input) => (whileScoping?.(), { revision: 1, targets: input.targets.map(answerFor) }), stop: async () => {}, kill: () => {} }
  let generation: SidecarListener | null = sidecar
  // Real engine sample, projected by production translator. Only this feature's own id/action/targets are substituted.
  const requests = new Map<string, ReturnType<typeof toPermissionRequest>>()
  let request: ReturnType<typeof toPermissionRequest> | undefined
  /** Runs on every read of the engine's request (R4 reads it again right before preparing each folder). */
  let onCurrent: (() => void) | undefined
  /** Runs after main prepared a folder and before it registers it (the real tracker otherwise). */
  let beforeRegister: ((directory: string) => void) | undefined
  const approvalTracker = { ...tracker, userOpened: { register: (target: Parameters<typeof tracker.userOpened.register>[0]) => (beforeRegister?.(target.directory), tracker.userOpened.register(target)), has: tracker.userOpened.has } }
  const manager = createDirectoryWriteApproval({ eligibility, tracker: approvalTracker, sidecar: () => generation, current: async (_sessionID, requestID) => (onCurrent?.(), requests.get(requestID)) })
  /** The engine's request for `absolute` in `directory` (a write in a folder, or `{ P, HOME }` for a new path in HOME). */
  const describe = async (directory: string, absolute = join(directory, "a.txt"), id = sample.frame.data.id) => {
    request = toPermissionRequest({ ...sample.frame.data, id, action: "external_directory", resources: [directory+"/*"], save: [directory+"/*"], metadata: { directoryAccess: { access: "write", targets: [{ absolute, directory }] } } })
    requests.set(request.id, request)
    return { server: "sidecar", requestID: request.id, sessionID: request.sessionID, requestFingerprint: await requestFingerprint(request), targets: request.metadata.directoryAccess.targets }
  }
  return { root, home, state, outside, protectedRoot, tracker, manager, granted, issued, describe, writes, contentsOnly: (path: string) => { contentsOnly.add(path) }, calls: () => issued.length, scope: (value: typeof scope) => { scope = value }, fail: (value: boolean) => { fail = value }, expire: () => { requests.clear() }, change: () => { request!.metadata.changed = true }, generation: () => { generation = { ...sidecar } }, whileScoping: (run: (() => void) | undefined) => { whileScoping = run }, rules: (value: ProcessFenceWriteRules | undefined) => { rules = value }, onCurrent: (run: (() => void) | undefined) => { onCurrent = run }, beforeRegister: (run: ((directory: string) => void) | undefined) => { beforeRegister = run } }
}

test("directory approval binds the displayed real directory and prepares only the missing target", async () => disk(async (f) => {
  const link = join(f.root, "alias"); symlinkSync(f.outside, link)
  for (const directory of [link, join(f.root, "not-yet/child")]) {
    const input = await f.describe(directory)
    const description = await f.manager.describeDirectoryAccess(input, 7)
    expect(description.targets[0]!.realDirectory).toBe(directory === link ? f.outside : directory)
    expect(f.tracker.userOpened.has("sidecar", directory)).toBe(false)
    const approval = { ...input, decisionID: directory, decision: "once" as const, snapshotID: description.snapshotID }
    expect(await f.manager.approveDirectoryWrite(approval, 7)).toEqual({ outcome: "granted" })
    expect(await f.manager.approveDirectoryWrite(approval, 7)).toEqual({ outcome: "granted" })
    expect(f.tracker.carriedWorkspaces()).toContain(description.targets[0]!.realDirectory)
    expect(f.granted.has(description.targets[0]!.realDirectory)).toBe(true)
  }
  expect(f.calls()).toBe(2)
  expect(f.granted.has(join(f.root, "not-yet"))).toBe(false)
}))

// D19 (R4): a missing folder whose contents this generation writes but whose node it cannot create. Its "directory" answer is
// yes, yet the engine could not make it: main creates it, and nothing needs signing.
test("a missing folder the fence covers inside but not as a node is still created by main", async () => disk(async (f) => {
  const location = join(f.outside, "made")
  f.contentsOnly(location)
  expect([f.writes(location, "file"), f.writes(location, "directory")]).toEqual([false, true])
  const input = await f.describe(location), description = await f.manager.describeDirectoryAccess(input, 7)
  expect(description.targets[0]!.realDirectory).toBe(location)
  expect(existsSync(location)).toBe(false)
  expect(await f.manager.approveDirectoryWrite({ ...input, decisionID: "contents-only", decision: "once", snapshotID: description.snapshotID }, 7)).toEqual({ outcome: "granted" })
  expect(statSync(location).isDirectory()).toBe(true)
  expect(f.calls()).toBe(0)
}))

test("directory approval rejects re-pointing, replaced identities, stale requests and wrong generations before registration", async () => disk(async (f) => {
  const link = join(f.root, "alias"); symlinkSync(f.outside, link)
  const input = await f.describe(link), shown = await f.manager.describeDirectoryAccess(input, 7)
  const approval = { ...input, decisionID: "decision", decision: "once" as const, snapshotID: shown.snapshotID }
  expect(await f.manager.approveDirectoryWrite({ ...approval, decisionID: "wrong-renderer" }, 8)).toEqual({ outcome: "conflict" })
  const elsewhere = join(f.root, "elsewhere");mkdirSync(elsewhere)
  unlinkSync(link);symlinkSync(elsewhere, link)
  expect(await f.manager.approveDirectoryWrite(approval, 7)).toEqual({ outcome: "conflict" })
  expect(f.calls()).toBe(0)
  unlinkSync(link);symlinkSync(f.outside, link)
  const next = await f.manager.describeDirectoryAccess(input, 7)
  f.change()
  expect(await f.manager.approveDirectoryWrite({ ...approval, snapshotID: next.snapshotID, decisionID: "changed" }, 7)).toEqual({ outcome: "conflict" })
  const replacedInput = await f.describe(f.outside), replaced = await f.manager.describeDirectoryAccess(replacedInput, 7)
  renameSync(f.outside, f.outside+"-old");mkdirSync(f.outside)
  expect(await f.manager.approveDirectoryWrite({ ...replacedInput, snapshotID: replaced.snapshotID, decision: "once", decisionID: "replaced" }, 7)).toEqual({ outcome: "conflict" })
  const fresh = await f.describe(f.outside), generation = await f.manager.describeDirectoryAccess(fresh, 7)
  f.generation()
  expect(await f.manager.approveDirectoryWrite({ ...fresh, snapshotID: generation.snapshotID, decision: "once", decisionID: "generation" }, 7)).toEqual({ outcome: "conflict" })
  const expired = await f.manager.describeDirectoryAccess(fresh, 7);f.expire()
  expect(await f.manager.approveDirectoryWrite({ ...fresh, snapshotID: expired.snapshotID, decision: "once", decisionID: "expired" }, 7)).toEqual({ outcome: "expired" })
  expect(f.calls()).toBe(0);expect(f.tracker.carriedWorkspaces()).toEqual([])
}))

// Codex review round 1, finding 2 (S2): the request can be cancelled or time out, or change, while the sidecar resolves the write
// scope. Nothing is prepared, registered or granted for a request that is no longer the one the user approved.
test("a request cancelled or changed while the write scope is resolved gets no folder, registration or grant", async () => disk(async (f) => {
  for (const [name, during, outcome] of [["cancelled", () => f.expire(), "expired"], ["changed", () => f.change(), "conflict"]] as const) {
    const directory = join(f.root, `${name}/child`)
    const input = await f.describe(directory), shown = await f.manager.describeDirectoryAccess(input, 7)
    f.whileScoping(during)
    expect(await f.manager.approveDirectoryWrite({ ...input, snapshotID: shown.snapshotID, decisionID: name, decision: "once" }, 7)).toEqual({ outcome })
    f.whileScoping(undefined)
    expect(existsSync(directory)).toBe(false)
  }
  expect(f.calls()).toBe(0)
  expect(f.tracker.carriedWorkspaces()).toEqual([])
}))

test("directory approval keeps protected locations closed and retries a native failure without replying allow", async () => disk(async (f) => {
  // SPEC v8: in HOME, an entry that already exists is HOME's refusal (a new one is approved as itself, below).
  writeFileSync(join(f.home, "a.txt"), "keep")
  for (const directory of [f.home, f.state, f.protectedRoot]) {
    const input = await f.describe(directory), shown = await f.manager.describeDirectoryAccess(input, 7)
    expect(await f.manager.approveDirectoryWrite({ ...input, snapshotID: shown.snapshotID, decisionID: directory, decision: "once" }, 7)).toMatchObject({ outcome: "failed" })
  }
  expect(readFileSync(join(f.home, "a.txt"), "utf8")).toBe("keep")
  const input = await f.describe(f.outside), shown = await f.manager.describeDirectoryAccess(input, 7)
  const approval = { ...input, snapshotID: shown.snapshotID, decisionID: "retry", decision: "once" as const }
  f.scope("protected")
  expect(await f.manager.approveDirectoryWrite({ ...approval, decisionID: "protected-file" }, 7)).toEqual({ outcome: "failed", reason: "protected-config" })
  expect(f.calls()).toBe(0)
  f.scope("needs-approval")
  f.fail(true)
  expect(await f.manager.approveDirectoryWrite(approval, 7)).toEqual({ outcome: "failed", reason: "grant-failed" })
  expect(f.granted.size).toBe(0)
  f.fail(false)
  expect(await f.manager.approveDirectoryWrite(approval, 7)).toEqual({ outcome: "granted" })
  expect(f.calls()).toBe(2)
}))

// SPEC v8 BR-08 (design v7 NP3/NP4): a path directly in HOME that does not exist yet is shown and granted as itself —
// never created first, never registered as an opened folder, carried as a new path.
test("a new path directly in HOME is granted as itself: nothing created, nothing registered, carried as a new path", async () => disk(async (f) => {
  for (const name of ["note.txt", "newfolder"]) {
    const path = join(f.home, name)
    const input = await f.describe(f.home, path, `per_new_${name}`), shown = await f.manager.describeDirectoryAccess(input, 7)
    const home = statSync(f.home, { bigint: true })
    expect(shown.targets[0]).toMatchObject({ realDirectory: path, dev: String(home.dev), ino: String(home.ino) })
    expect(await f.manager.approveDirectoryWrite({ ...input, snapshotID: shown.snapshotID, decisionID: name, decision: "once" }, 7)).toEqual({ outcome: "granted" })
    expect(existsSync(path)).toBe(false)
    expect(f.tracker.userOpened.has("sidecar", path)).toBe(false)
  }
  expect(f.issued).toEqual([[join(f.home, "note.txt"), "new-path"], [join(f.home, "newfolder"), "new-path"]])
  expect(f.tracker.carriedNewPaths()).toEqual([join(f.home, "note.txt"), join(f.home, "newfolder")])
  expect(f.tracker.carriedWorkspaces()).toEqual([])
  // Inside the granted new folder: already writable, nothing more is issued.
  mkdirSync(join(f.home, "newfolder"))
  const inside = await f.describe(join(f.home, "newfolder"), join(f.home, "newfolder", "sub", "b"), "per_inside"), shown = await f.manager.describeDirectoryAccess(inside, 7)
  expect(await f.manager.approveDirectoryWrite({ ...inside, snapshotID: shown.snapshotID, decisionID: "inside", decision: "once" }, 7)).toEqual({ outcome: "granted" })
  expect(f.calls()).toBe(2)
}))

// design v7 §6 evidence 12 (R1-F1): P is created by an unfenced process after main read it as new — before the card is
// described, or after it is shown (a conflict, then the refreshed card). Every arm ends at HOME's sentence: P is never
// created, registered or granted as a folder.
test("a new path created meanwhile, as a folder or a file, before the card or after it is shown, ends at HOME's refusal", async () => disk(async (f) => {
  const make = (path: string, as: "folder" | "file") => (as === "folder" ? mkdirSync(path) : writeFileSync(path, "theirs"))
  for (const when of ["before-describe", "after-shown"] as const) for (const as of ["folder", "file"] as const) {
    const path = join(f.home, `${when}-${as}`), id = `per_${when}_${as}`.replaceAll("-", "_")
    const input = await f.describe(f.home, path, id)
    if (when === "before-describe") make(path, as)
    let shown = await f.manager.describeDirectoryAccess(input, 7)
    if (when === "after-shown") {
      expect(shown.targets[0]!.realDirectory).toBe(path)
      make(path, as)
      expect(await f.manager.approveDirectoryWrite({ ...input, snapshotID: shown.snapshotID, decisionID: `${id}_first`, decision: "once" }, 7)).toEqual({ outcome: "conflict" })
      shown = await f.manager.describeDirectoryAccess(input, 7)
    }
    expect({ when, as, shown: shown.targets[0]!.realDirectory }).toEqual({ when, as, shown: f.home })
    expect({ when, as, result: await f.manager.approveDirectoryWrite({ ...input, snapshotID: shown.snapshotID, decisionID: id, decision: "once" }, 7) }).toEqual({ when, as, result: { outcome: "failed", reason: "home-or-app-state" } })
    expect(f.tracker.userOpened.has("sidecar", path)).toBe(false)
    if (as === "file") expect(readFileSync(path, "utf8")).toBe("theirs")
    else expect(readdirSync(path)).toEqual([])
  }
  expect(f.calls()).toBe(0)
  expect([...f.tracker.carriedWorkspaces(), ...f.tracker.carriedNewPaths()]).toEqual([])
  // Contrast: the same existing folder offered as `{ P, P }` is today's folder rule and would be granted — why AB3 must carry
  // `{ P, HOME }` for a new path (design v7 §4.2).
  const folder = join(f.home, "before-describe-folder"), asFolder = await f.describe(folder, folder, "per_as_folder"), shown = await f.manager.describeDirectoryAccess(asFolder, 7)
  expect(await f.manager.approveDirectoryWrite({ ...asFolder, snapshotID: shown.snapshotID, decisionID: "as-folder", decision: "once" }, 7)).toEqual({ outcome: "granted" })
  expect(f.issued).toEqual([[folder, undefined]])
}))

// design v7 §5 concurrency, §6 evidence 9: two sessions refused at the same new path. A is approved and its re-run creates the
// file; B's card, clicked afterwards, reads the path as writable and is granted without a second issue.
test("a second card for a new path another card already granted is granted without issuing again", async () => disk(async (f) => {
  const path = join(f.home, "note2.txt")
  const a = await f.describe(f.home, path, "per_session_a"), shownA = await f.manager.describeDirectoryAccess(a, 7)
  const b = await f.describe(f.home, path, "per_session_b"), shownB = await f.manager.describeDirectoryAccess(b, 7)
  expect(await f.manager.approveDirectoryWrite({ ...a, snapshotID: shownA.snapshotID, decisionID: "a", decision: "once" }, 7)).toEqual({ outcome: "granted" })
  writeFileSync(path, "written by A's re-run")
  expect(await f.manager.approveDirectoryWrite({ ...b, snapshotID: shownB.snapshotID, decisionID: "b", decision: "once" }, 7)).toEqual({ outcome: "granted" })
  expect(f.issued).toEqual([[path, "new-path"]])
}))

// DESIGN-engine-config-fence D22 (I-88): main signs a folder when no **ancestor** can be rewritten — by this generation's rules or
// by a root another generation of this run had — checks that before it creates anything, and registers the path itself
// (`exact`), never where a link swapped in meanwhile points. The folder's own node being rewritable does not stop the signing.
const pattern = (path: string) => path.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
/** R4 reads the request once after the click (before re-judging the card) and again right before preparing each folder. */
const onPrepare = (f: Awaited<ReturnType<typeof fixture>>, run: () => void) => {
  let reads = 0
  f.onCurrent(() => { if (++reads === 2) run() })
}
/** Another generation of this run, answering through the rules its applied profile carries (server.ts generationWrites). */
const earlier = (rules: ProcessFenceWriteRules) =>
  ({ fenced: true, generationWrites: (path: string, kind: "directory" | "file" | "reach" = "directory") => processFenceRulesCover(rules, path, kind) }) as unknown as SidecarListener

test("D22 ①: a folder right under a one-level writable row (W21's `^<pnpm>/[^/]+$`) is created, registered and signed", async () => disk(async (f) => {
  const pnpm = join(f.outside, "pnpm"), project = join(pnpm, "proj")
  mkdirSync(pnpm)
  f.rules({ allow: [{ kind: "regex", value: `^${pattern(pnpm)}/[^/]+$` }], deny: [] })
  // Premises: this generation can make or replace the node, not write inside it; no ancestor is rewritable.
  expect([f.writes(project, "file"), f.writes(project, "directory"), f.writes(pnpm, "file"), f.writes(f.outside, "file")]).toEqual([true, false, false, false])
  const input = await f.describe(project), shown = await f.manager.describeDirectoryAccess(input, 7)
  expect(shown.targets[0]!.realDirectory).toBe(project)
  expect(await f.manager.approveDirectoryWrite({ ...input, snapshotID: shown.snapshotID, decisionID: "pnpm-proj", decision: "once" }, 7)).toEqual({ outcome: "granted" })
  expect(statSync(project).isDirectory()).toBe(true)
  expect(f.issued).toEqual([[project, undefined]])
  expect(f.writes(join(project, "a.txt"), "file")).toBe(true)
}))

test("D22 ②: the prepared folder swapped for a link to elsewhere before it is registered ⇒ refused, nothing signed elsewhere", async () => disk(async (f) => {
  // Code review r1 M1: the same failure whether the link points at an ordinary folder, HOME or a protected configuration location.
  for (const [name, elsewhere] of [["outside", f.outside], ["home", f.home], ["config", f.protectedRoot]] as const) {
    const work = join(f.root, `work-${name}`), location = join(work, "P")
    mkdirSync(work)
    const input = await f.describe(location, join(location, "a.txt"), `per_swapped_${name}`), shown = await f.manager.describeDirectoryAccess(input, 7)
    f.beforeRegister((directory) => {
      if (directory !== location) return
      rmSync(location, { recursive: true })
      symlinkSync(elsewhere, location)
    })
    const result = await f.manager.approveDirectoryWrite({ ...input, snapshotID: shown.snapshotID, decisionID: `swapped-${name}`, decision: "once" }, 7)
    expect({ name, result }).toEqual({ name, result: { outcome: "failed", reason: "grant-failed" } })
    expect(f.tracker.userOpened.has("sidecar", elsewhere)).toBe(false)
  }
  expect(f.issued).toEqual([])
  expect(f.tracker.carriedWorkspaces()).toEqual([])
}))

test("D22 ③: an intermediate component this generation can rewrite, swapped for a link before main prepares ⇒ nothing created outside", async () => disk(async (f) => {
  const work = join(f.root, "work"), middle = join(work, "x"), location = join(middle, "new")
  mkdirSync(middle, { recursive: true })
  f.rules({ allow: [{ kind: "regex", value: `^${pattern(work)}/[^/]+$` }], deny: [] })
  expect([f.writes(middle, "file"), f.writes(location, "file"), f.writes(location, "directory")]).toEqual([true, false, false])
  const input = await f.describe(location), shown = await f.manager.describeDirectoryAccess(input, 7)
  expect(shown.targets[0]!.realDirectory).toBe(location)
  onPrepare(f, () => {
    rmSync(middle, { recursive: true })
    symlinkSync(f.outside, middle)
  })
  const result = await f.manager.approveDirectoryWrite({ ...input, snapshotID: shown.snapshotID, decisionID: "middle-link", decision: "once" }, 7)
  expect(existsSync(join(f.outside, "new"))).toBe(false)
  expect(f.issued).toEqual([])
  expect(result).toEqual({ outcome: "failed", reason: "grant-failed" })
}))

test("D22 ④: a folder whose parent this generation can rewrite ⇒ grant-failed, and main does not create it", async () => disk(async (f) => {
  const work = join(f.root, "work"), middle = join(work, "x"), location = join(middle, "loc")
  mkdirSync(middle, { recursive: true })
  f.rules({ allow: [{ kind: "regex", value: `^${pattern(work)}/[^/]+$` }], deny: [] })
  const input = await f.describe(location), shown = await f.manager.describeDirectoryAccess(input, 7)
  const result = await f.manager.approveDirectoryWrite({ ...input, snapshotID: shown.snapshotID, decisionID: "parent-rewritable", decision: "once" }, 7)
  expect(existsSync(location)).toBe(false)
  expect(result).toEqual({ outcome: "failed", reason: "grant-failed" })
  expect(f.issued).toEqual([])
}))

test("D22 ⑥: a root another generation of this run had covers the folder's parent, this generation's rules do not ⇒ not created, grant-failed", async () => disk(async (f) => {
  const root = join(f.root, "earlier"), middle = join(root, "x"), location = join(middle, "new")
  mkdirSync(middle, { recursive: true })
  f.tracker.noteGeneration(earlier({ allow: [{ kind: "subpath", value: root }], deny: [] }), [root], [])
  expect(f.writes(middle, "file")).toBe(false)
  const input = await f.describe(location), shown = await f.manager.describeDirectoryAccess(input, 7)
  // A survivor of that generation swaps the parent for a link while the card waits.
  onPrepare(f, () => {
    rmSync(middle, { recursive: true })
    symlinkSync(f.outside, middle)
  })
  const result = await f.manager.approveDirectoryWrite({ ...input, snapshotID: shown.snapshotID, decisionID: "earlier-generation", decision: "once" }, 7)
  expect(existsSync(join(f.outside, "new"))).toBe(false)
  expect(f.issued).toEqual([])
  expect(result).toEqual({ outcome: "failed", reason: "grant-failed" })
}))

// Code review r1 (F3): another generation is asked through its own rules, its deny blocks included. A workspace it carried whose
// node its profile froze (the protected-location parent literal, D23: a protected file lies under `<W>/conf`) could not be
// rewritten by it, so a folder inside that workspace is created. A carried root its rules do not show (an issue still in flight)
// keeps reading as a subpath: its parent stays rewritable and nothing is created.
test("D22 ⑦: a workspace another generation carried with its own node frozen does not stop a folder inside it; one in flight still does", async () => disk(async (f) => {
  const work = join(f.root, "work"), location = join(work, "conf"), flight = join(f.root, "flight"), inFlight = join(flight, "conf")
  for (const path of [work, flight]) mkdirSync(path)
  const rules: ProcessFenceWriteRules = { allow: [{ kind: "subpath", value: work }], deny: [{ kind: "literal", value: work }, { kind: "literal", value: location }, { kind: "literal", value: join(location, "cp.env") }] }
  f.tracker.noteGeneration(earlier(rules), [work], [])
  f.tracker.noteGeneration(earlier({ allow: [], deny: [] }), [flight], [])
  f.rules(rules)
  const input = await f.describe(location), shown = await f.manager.describeDirectoryAccess(input, 7)
  expect(await f.manager.approveDirectoryWrite({ ...input, snapshotID: shown.snapshotID, decisionID: "earlier-frozen", decision: "once" }, 7)).toEqual({ outcome: "granted" })
  expect(statSync(location).isDirectory()).toBe(true)
  const pending = await f.describe(inFlight), card = await f.manager.describeDirectoryAccess(pending, 7)
  expect(await f.manager.approveDirectoryWrite({ ...pending, snapshotID: card.snapshotID, decisionID: "earlier-in-flight", decision: "once" }, 7)).toEqual({ outcome: "failed", reason: "grant-failed" })
  expect(existsSync(inFlight)).toBe(false)
  expect(f.issued).toEqual([])
}))
