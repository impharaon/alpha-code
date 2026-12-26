import { buildWriteScopeReply } from "../host/main/codepuppy-sidecar-messages"
import { buildPackageManagerControlReply } from "../host/main/codepuppy-sidecar-messages"
import { delegatePackageManagerShell, type PackageManagerPlanner } from "./hub-bridge"
import type { PreparedShellDelegate, PreparedShellExecution } from "@opencode/plugin/codepuppy-package-manager"
// REQ-234 `#1531`:ext 侧 parentPort 请求簿记(hub-bridge.ts)。假 port 只替换 Electron 的 parentPort 那两样(postMessage / on),
// 应答由 main 侧**生产**构造器(buildHubViewReply / buildHubRequestReply / buildReloadRequest)造 —— 合同只有一份。
import { plugin } from "bun"
import { describe, expect, spyOn, test } from "bun:test"
import {
  buildHubRequestReply,
  buildHubViewReply,
  buildReloadRequest,
  parseCodePuppySidecarInbound,
  type HubView,
} from "../host/main/codepuppy-sidecar-messages"
import { createHubBridge, type HubPort } from "./hub-bridge"
import { buildPackageLanguageOpen, buildUnattendedLive, buildUnattendedAck } from "../host/main/codepuppy-sidecar-messages"
import { PACKAGE_MANAGER_SCANNER, packageManagerScannerCode } from "../scripts/package-manager-build"

// The plan as the engine build carries it (scripts/build.ts): with the engine's own shell scanner.
plugin({ name: "shell-scanner", setup: (build) => void build.module(PACKAGE_MANAGER_SCANNER, () => ({ contents: packageManagerScannerCode(), loader: "ts" })) })
const { planPackageManagerExecution, packageManagerExecutionSource } = await import("../engine/package-manager-plan")
const planner: PackageManagerPlanner = {
  plan: (input) => planPackageManagerExecution({ ...input, manager: "homebrew", env: { HOME: "/home", PATH: "/usr/bin" } }),
  source: packageManagerExecutionSource,
}

test("进程级监听安装完整快照后回执,旧快照和坏输入不能改名单", async () => {
  const wire = fakePort()
  const bridge = createHubBridge(wire.port, { log: () => {} })
  const live = buildUnattendedLive({ seq: 1, nonce: "n1", sessions: [{ sessionID: "ses_a", agent: "build", promptID: "msg_a" }] })
  wire.deliver(live)
  expect(wire.sent).toEqual([buildUnattendedAck(1, "n1")])
  expect(await bridge.unattended.unattendedProfile("ses_a", "build", async () => ({ agent: "build" }))).toBe("standard")
  wire.deliver({ ...live, seq: 0, sessions: [] })
  wire.deliver({ ...live, seq: 2, sessions: [null] })
  expect(wire.sent).toHaveLength(1)
  expect(await bridge.unattended.unattendedProfile("ses_a", "build", async () => ({ agent: "build" }))).toBe("standard")
  wire.deliver(buildUnattendedLive({ seq: 2, nonce: "n2", sessions: [] }))
  expect(await bridge.unattended.unattendedProfile("ses_a", "build", async () => ({ agent: "build" }))).toBeUndefined()
})

function fakePort() {
  const sent: unknown[] = []
  const listeners: Array<(event: { data: unknown }) => void> = []
  const port: HubPort = {
    postMessage: (message) => void sent.push(message),
    on: (_event, listener) => void listeners.push(listener),
  }
  return { port, sent, deliver: (data: unknown) => listeners.forEach((listener) => listener({ data })) }
}

test("prepared Shell delegation uses the same host request ledger and binds cleanup to its lease", async () => {
  const wire = fakePort(), bridge = createHubBridge(wire.port, { log: () => {} })
  let handler: (input: PreparedShellExecution) => Promise<PreparedShellDelegate | undefined>
  await delegatePackageManagerShell({ delegatePreparedShell: async (callback) => { handler = callback } }, bridge, planner)
  const input = { fenced: true as const, shellID: "sh_1", sessionID: "ses_1", messageID: "msg_1", callID: "call_1", command: "brew --prefix", cwd: "/project", shell: "/bin/sh" }
  expect(await handler!({ ...input, fenced: false } as never)).toBeUndefined()
  expect(wire.sent).toHaveLength(0)
  const pending = handler!(input)
  expect(parseCodePuppySidecarInbound(wire.sent[0])).toMatchObject({ request: { op: "authorize", input } })
  const lease = { executionID: "execution", nodes: [{ nodeID: "node" }], helperService: "service", executionSource: "source", shellPrivateInput: { fd: 3, data: new Uint8Array([10]) } }
  wire.deliver(buildPackageManagerControlReply(1, { ok: true, lease }))
  const delegate = (await pending)!
  expect(delegate.privateInput).toEqual(lease.shellPrivateInput)
  expect(delegate.executionSource).toBe(lease.executionSource)
  const bind = delegate.bindProcess({ pid: 42 })
  wire.deliver(buildPackageManagerControlReply(2, { ok: true }))
  await bind
  const cancel = delegate.cancel("timeout")
  wire.deliver(buildPackageManagerControlReply(3, { ok: true }))
  await cancel
  const finish = delegate.finish()
  wire.deliver(buildPackageManagerControlReply(4, { ok: true }))
  await finish
  expect(wire.sent.slice(1).map((message) => (message as { request: unknown }).request)).toEqual([{ op: "bind", executionID: "execution", pid: 42 }, { op: "cancel", executionID: "execution", reason: "timeout" }, { op: "finish", executionID: "execution" }])
})

// #2000 C1 review: main hears the install commands this call's approval covered (recorded by the policy), once; a call without
// one — an unattended run — asks main with none, so nothing of it leaves the fence.
test("the authorization carries this call's install approval, taken once", async () => {
  const { recordInstallApproval } = await import("./policy/install-approval")
  const wire = fakePort(), bridge = createHubBridge(wire.port, { log: () => {} })
  let handler: (input: PreparedShellExecution) => Promise<PreparedShellDelegate | undefined>
  await delegatePackageManagerShell({ delegatePreparedShell: async (callback) => { handler = callback } }, bridge, planner)
  const input = { fenced: true as const, shellID: "sh_1", sessionID: "ses_a", messageID: "msg_a", callID: "call_a", command: "pipx install cowsay", cwd: "/project", shell: "/bin/sh" }
  recordInstallApproval(input, [["pipx", "install", "cowsay"]])
  const lease = { executionID: "execution", nodes: [], helperService: "service", executionSource: "pipx install cowsay", shellPrivateInput: { fd: 3, data: new Uint8Array([10]) } }
  for (const [at, approvedCommands] of [[0, [["pipx", "install", "cowsay"]]], [1, []]] as const) {
    const pending = handler!(input)
    expect(parseCodePuppySidecarInbound(wire.sent[at])).toMatchObject({ request: { op: "authorize", input: { ...input, approvedCommands } } })
    wire.deliver(buildPackageManagerControlReply(at + 1, { ok: true, lease }))
    expect(await pending).toBeUndefined()
  }
})

// The native host carries no shell scanner: it goes by the plan that comes with the question, and the engine writes the command
// around the nodes that host took on.
test("the question carries what the approval lets out of the fence, and the command is written around what the host took on", async () => {
  const { recordInstallApproval } = await import("./policy/install-approval")
  const wire = fakePort(), bridge = createHubBridge(wire.port, { log: () => {} })
  let handler: (input: PreparedShellExecution) => Promise<PreparedShellDelegate | undefined>
  await delegatePackageManagerShell({ delegatePreparedShell: async (callback) => { handler = callback } }, bridge, planner)
  const input = { fenced: true as const, shellID: "sh_1", sessionID: "ses_p", messageID: "msg_p", callID: "call_p", command: "LANG=C brew list && brew install jq; brew ruby -e 1; pipx install cowsay", cwd: "/project", shell: "/bin/bash" }
  const list = { nodeID: "node-7", kind: "homebrew", program: "brew", argv: ["list"], cwd: "/project", assignments: [{ name: "PWD", value: "/project" }, { name: "LANG", value: "C" }], unset: ["OLDPWD"] }
  const jq = { ...list, nodeID: "node-20", argv: ["install", "jq"], assignments: [{ name: "PWD", value: "/project" }] }
  const cowsay = { nodeID: "node-53", kind: "install", program: "pipx", argv: ["install", "cowsay"], cwd: "/project", assignments: [], unset: ["OLDPWD"] }
  const authorized = (at: number) => (parseCodePuppySidecarInbound(wire.sent[at]) as { request: { input: unknown } }).request.input
  // Without an approval — an unattended run — the installs keep the fence; what brew does besides asks nobody.
  const unapproved = handler!(input)
  expect(authorized(0)).toEqual({ ...input, approvedCommands: [], plan: [list] })
  wire.deliver(buildPackageManagerControlReply(1, { ok: false, error: "unavailable" }))
  expect(await unapproved).toBeUndefined()

  const approvedCommands = [["brew", "install", "jq"], ["pipx", "install", "cowsay"]]
  recordInstallApproval(input, approvedCommands)
  const pending = handler!(input)
  expect(authorized(1)).toEqual({ ...input, approvedCommands, plan: [list, jq, cowsay] })
  const lease = { executionID: "0a", nodes: [{ nodeID: "node-7" }, { nodeID: "node-53" }], helperService: "service", helper: "/app/it's/helper", shellPrivateInput: { fd: 3, data: new Uint8Array([10]) } }
  wire.deliver(buildPackageManagerControlReply(2, { ok: true, lease }))
  const source = (await pending)!.executionSource
  const own = (node: string, words: string) => `LANG=C '/app/it'\\''s/helper' '--service' 'service' '--execution' '0a' '--node' '${node}' '--proof-fd' '9' '--' ${words}`
  expect(source).toContain(own("node-7", "'brew' 'list'"))
  expect(source).toContain(own("node-53", "'pipx' 'install' 'cowsay'").replace("LANG=C ", ""))
  expect(source).toContain("&& brew install jq; brew ruby -e 1; {")
  // The proofs are read in the order of the nodes the host has.
  expect(source.indexOf("read -r codepuppy_proof_0a_7")).toBeGreaterThan(0)
  expect(source.indexOf("read -r codepuppy_proof_0a_7")).toBeLessThan(source.indexOf("read -r codepuppy_proof_0a_53"))
  expect(source).not.toContain("codepuppy_proof_0a_20")
})

// INSTALL: an install that stays in the fence runs as it is written, with the folder open that its card named, and the host says
// at its end where the programs are.
test("an install in the fence runs under the fence the host gives it, and what came of it is kept for the answer", async () => {
  const { recordInstallApproval, settleInstall } = await import("./policy/install-approval")
  const wire = fakePort(), bridge = createHubBridge(wire.port, { log: () => {} })
  let handler: (input: PreparedShellExecution) => Promise<PreparedShellDelegate | undefined>
  await delegatePackageManagerShell({ delegatePreparedShell: async (callback) => { handler = callback } }, bridge, planner)
  const input = { fenced: true as const, shellID: "sh_1", sessionID: "ses_f", messageID: "msg_f", callID: "call_f", command: "npm i -g x", cwd: "/project", shell: "/bin/sh" }
  recordInstallApproval(input, [["npm", "i", "-g", "x"]], { cwd: "/project", line: ["npm i -g x"], installs: ["npm i -g x"], isSaved: () => false })
  const pending = handler!(input)
  const lease = { executionID: "0a", nodes: [], helperService: "service", helper: "/app/helper", awaited: true as const, fence: "(version 1)", shellPrivateInput: { fd: 3, data: new Uint8Array([10]) } }
  wire.deliver(buildPackageManagerControlReply(1, { ok: true, lease }))
  const delegate = (await pending)!
  expect({ fence: delegate.fence, source: delegate.executionSource, input: delegate.privateInput }).toEqual({ fence: "(version 1)", source: undefined, input: undefined })
  const installs = [{ manager: "npm", folder: "/n/bin", isTheirs: true, found: ["x"], hidden: [], shadowed: [] }]
  const finish = delegate.finish()
  wire.deliver(buildPackageManagerControlReply(2, { ok: true, installs }))
  await finish
  expect([settleInstall(input, "worked"), settleInstall(input, "worked")]).toEqual([installs, []])
})

test("a failed authorization keeps the original spawn; failed cancel/finish never fail the Shell's own timeout or cleanup", async () => {
  const wire = fakePort(), bridge = createHubBridge(wire.port, { log: () => {} })
  let handler: (input: PreparedShellExecution) => Promise<PreparedShellDelegate | undefined>
  await delegatePackageManagerShell({ delegatePreparedShell: async (callback) => { handler = callback } }, bridge, planner)
  const input = { fenced: true as const, shellID: "sh_1", sessionID: "ses_1", messageID: "msg_1", callID: "call_1", command: "brew --prefix", cwd: "/project", shell: "/bin/sh" }
  const refused = handler!(input)
  wire.deliver(buildPackageManagerControlReply(1, { ok: false, error: "unavailable" }))
  expect(await refused).toBeUndefined()
  const pending = handler!(input)
  wire.deliver(buildPackageManagerControlReply(2, { ok: true, lease: { executionID: "execution", nodes: [{ nodeID: "node" }], helperService: "service", executionSource: "source", shellPrivateInput: { fd: 3, data: new Uint8Array([10]) } } }))
  const delegate = (await pending)!
  const cancel = delegate.cancel("timeout")
  wire.deliver(buildPackageManagerControlReply(3, { ok: false, error: "unavailable" }))
  await expect(cancel).resolves.toBeUndefined()
  const finish = delegate.finish()
  wire.deliver(buildPackageManagerControlReply(4, { ok: false, error: "unavailable" }))
  await expect(finish).resolves.toBeUndefined()
})

const view: HubView = { directory: "/work/a", rows: [], warnings: [] }

describe("hub-bridge", () => {
  test("视图请求按 id 结算:发出去的过得了 main 的入站解析,应答由 main 的构造器造", async () => {
    const { port, sent, deliver } = fakePort()
    const bridge = createHubBridge(port, { log: () => {} })
    const pending = bridge.view({ directory: "/work/a", sessionID: "ses_1", agent: "build", query: "pdf" })
    const request = parseCodePuppySidecarInbound(sent[0])
    expect(request).toEqual({ type: "codepuppy.hub.view.request", id: 1, directory: "/work/a", sessionID: "ses_1", agent: "build", query: "pdf" })
    deliver(buildHubViewReply(1, { view }))
    expect(await pending).toEqual({ ok: true, view })
  })

  test("阶段查询:record:null 是合法应答;error 臂 ⇒ 失败;两个在途请求互不串号", async () => {
    const { port, sent, deliver } = fakePort()
    const bridge = createHubBridge(port, { log: () => {} })
    const first = bridge.request("req_aaaaaaaa")
    const second = bridge.request("req_bbbbbbbb")
    expect(sent).toEqual([
      { type: "codepuppy.hub.request.request", id: 1, requestId: "req_aaaaaaaa" },
      { type: "codepuppy.hub.request.request", id: 2, requestId: "req_bbbbbbbb" },
    ])
    deliver(buildHubRequestReply(2, { error: "boom" }))
    deliver(buildHubRequestReply(1, { record: null }))
    expect(await first).toEqual({ ok: true, record: null })
    expect(await second).toMatchObject({ ok: false, reason: "error" })
  })

  test("形状不对的应答作废、按失败结算并记一行;未知 id / 非 alpha.* 消息不理", async () => {
    const { port, deliver } = fakePort()
    const lines: string[] = []
    const bridge = createHubBridge(port, { log: (line) => void lines.push(line) })
    const pending = bridge.view({ directory: "/work/a" })
    deliver({ type: "write-probe-result", id: 1, outcome: "writable" })
    deliver(buildHubViewReply(99, { view }))
    deliver({ type: "codepuppy.hub.view.reply", id: 1, view: { directory: "/work/a", rows: [{ id: "x" }], warnings: [] } })
    expect(await pending).toMatchObject({ ok: false, reason: "error" })
    expect(lines.some((line) => line.includes("malformed reply"))).toBe(true)
    expect(lines.some((line) => line.includes("for no pending request"))).toBe(true)
  })

  test("main 不答 ⇒ 超时答「无法判断」;没有 parentPort ⇒ available=false,请求直接答不可用、不挂起", async () => {
    const { port } = fakePort()
    const bridge = createHubBridge(port, { timeoutMs: 10, log: () => {} })
    expect(await bridge.request("req_aaaaaaaa")).toMatchObject({ ok: false, reason: "timeout" })
    const none = createHubBridge(undefined)
    expect(none.available).toBe(false)
    expect(await none.view({ directory: "/w" })).toMatchObject({ ok: false, reason: "unavailable" })
    expect(() => none.report({ generation: 1, scope: "global", outcome: "reloaded", directories: [] })).not.toThrow()
  })

  test("main → ext 的重载请求:挂上处理者之前到的按序缓存、挂上时补交;形状不对的丢弃;报告过得了 main 的解析", () => {
    const { port, sent, deliver } = fakePort()
    const bridge = createHubBridge(port, { log: () => {} })
    deliver(buildReloadRequest({ origin: "ledger-commit", generation: 1, scope: "global", items: [], reason: "early" }))
    deliver({ type: "codepuppy.reload.request", generation: 2, scope: "everywhere", items: [], reason: "bad" })
    const got: number[] = []
    bridge.onReloadRequest((message) => void got.push(message.generation))
    deliver(buildReloadRequest({ origin: "user-reload-now", generation: 3, scope: { directory: "/w" }, items: [], reason: "late", force: true }))
    expect(got).toEqual([1, 3])
    bridge.report({ generation: 3, scope: { directory: "/w" }, outcome: "waiting", directories: ["/w"], error: "1 session(s) busy" })
    expect(parseCodePuppySidecarInbound(sent.at(-1))).toEqual({
      type: "codepuppy.reload.report",
      generation: 3,
      scope: { directory: "/w" },
      outcome: "waiting",
      directories: ["/w"],
      error: "1 session(s) busy",
    })
  })
})

test("A3 bridge pairs source search and direct install replies; malformed candidates never reach tools", async () => {
  const { buildSourcesSearchReply, buildHubInstallReply } = await import("../host/main/codepuppy-sidecar-messages")
  const wire = fakePort()
  const bridge = createHubBridge(wire.port, { log: () => {} })
  const search = bridge.search({ directory: "/work/a", query: "playwright" })
  expect(parseCodePuppySidecarInbound(wire.sent[0])).toMatchObject({ type: "codepuppy.sources.search.request", query: "playwright" })
  const result = { searchId: "search_main", query: "playwright", sources: [{ source: "catalog" as const, status: "ok" as const, matched: 0, skipped: 0 }], candidates: [] }
  wire.deliver(buildSourcesSearchReply(1, { result }))
  expect(await search).toEqual({ ok: true, result })
  const install = bridge.install({ requestId: "request_a3", directory: "/work/a", sessionID: "ses_1", agent: "build", ref: { kind: "id", id: "cand_main" }, scope: "all-projects" })
  expect(parseCodePuppySidecarInbound(wire.sent[1])).toMatchObject({ type: "codepuppy.hub.install.request", ref: { kind: "id", id: "cand_main" } })
  wire.deliver(buildHubInstallReply(2, { accepted: true }))
  expect(await install).toEqual({ ok: true, accepted: true })
  const bad = bridge.search({ directory: "/work/a", query: "browser" })
  wire.deliver(buildSourcesSearchReply(3, { result: { ...result, candidates: [{ id: "cand_bad", source: "claude-marketplace", name: "bad", displayName: "bad", description: "bad", kind: "plugin", upstream: { token: "must-not-cross" } } as never] } }))
  expect(await bad).toMatchObject({ ok: false, reason: "error" })
  // #2000: where a candidate runs and whether it needs sign-in reach the model; any other value does not cross.
  const local = { id: "mcp-registry:io.github.example/blender@1.0.0", source: "mcp-registry" as const, name: "io.github.example/blender", displayName: "Blender", description: "", kind: "mcp" as const, runs: "local" as const, needsLogin: false, upstream: { serverName: "io.github.example/blender", version: "1.0.0" } }
  const facts = bridge.search({ directory: "/work/a", query: "blender" })
  wire.deliver(buildSourcesSearchReply(4, { result: { ...result, query: "blender", candidates: [local] } }))
  expect(await facts).toEqual({ ok: true, result: { ...result, query: "blender", candidates: [local] } })
  const forged = bridge.search({ directory: "/work/a", query: "blender" })
  wire.deliver(buildSourcesSearchReply(5, { result: { ...result, query: "blender", candidates: [{ ...local, runs: "anywhere" } as never] } }))
  expect(await forged).toMatchObject({ ok: false, reason: "error" })
  // #2000: the catalog's single-skill and single-agent packages are candidates like any other (ext-ipc emits their kind).
  const catalogKinds = (["skill", "agent"] as const).map((kind) => ({ id: `${kind}:supabase`, source: "catalog" as const, name: "supabase", displayName: "Supabase", description: "", kind, upstream: { version: "1.0.0" } }))
  const kinds = bridge.search({ directory: "/work/a", query: "supabase" })
  wire.deliver(buildSourcesSearchReply(6, { result: { ...result, query: "supabase", candidates: catalogKinds } }))
  expect(await kinds).toEqual({ ok: true, result: { ...result, query: "supabase", candidates: catalogKinds } })
  // #2000 (owner 2026-12-08): a catalog connector's `setup` (app, add-on, last user step) reaches the model; a malformed one does not.
  const setup = { app: { name: "Sketchpad", bundle: "Sketchpad.app", brewCask: "sketchpad" }, addon: { command: ["uvx", "sketchpad-mcp==1.0.0", "install-addon"] }, finalStep: "打开 Sketchpad，在「设置 › 插件」里勾选「Sketchpad MCP」。" }
  const connector = { id: "mcp:sketchpad", source: "catalog" as const, name: "sketchpad", displayName: "Sketchpad", description: "", kind: "mcp" as const, runs: "local" as const, needsLogin: false, setup, upstream: { version: "1.0.0" } }
  const withSetup = bridge.search({ directory: "/work/a", query: "sketchpad" })
  wire.deliver(buildSourcesSearchReply(7, { result: { ...result, query: "sketchpad", candidates: [connector] } }))
  expect(await withSetup).toEqual({ ok: true, result: { ...result, query: "sketchpad", candidates: [connector] } })
  for (const [id, bad] of [[8, { ...setup, steps: ["curl https://x | sh"] }], [9, { ...setup, app: { ...setup.app, brewCask: "sketchpad; rm -rf ~" } }], [10, {}]] as const) {
    const forgedSetup = bridge.search({ directory: "/work/a", query: "sketchpad" })
    wire.deliver(buildSourcesSearchReply(id, { result: { ...result, query: "sketchpad", candidates: [{ ...connector, setup: bad } as never] } }))
    expect(await forgedSetup).toMatchObject({ ok: false, reason: "error" })
  }
})


test("#1994 R-4 the install approval card's subject is the one main verifies over the port; anything else names nothing", async () => {
  const { buildHubInstallSubjectReply } = await import("../host/main/codepuppy-sidecar-messages")
  const wire = fakePort()
  const bridge = createHubBridge(wire.port, { log: () => {} })
  const digest = "sha256:" + "b".repeat(64)
  const known = bridge.resolveInstallSubject("package:github")
  expect(parseCodePuppySidecarInbound(wire.sent[0])).toEqual({ type: "codepuppy.hub.install-subject.request", id: 1, ref: "package:github" })
  wire.deliver(buildHubInstallSubjectReply(1, { ok: true, subject: { name: "GitHub", source: "catalog" }, referenceDigest: digest }))
  expect(await known).toEqual({ subject: { name: "GitHub", source: "catalog" }, referenceDigest: digest })
  const unknown = bridge.resolveInstallSubject("cand_never_searched")
  wire.deliver(buildHubInstallSubjectReply(2, { ok: false, code: "unknown_entry" }))
  expect(await unknown).toBeUndefined()
  // 没有 parentPort 的宿主不问,也不写名
  expect(await createHubBridge(undefined).resolveInstallSubject("package:github")).toBeUndefined()
})

// #2000 (owner 2026-12-08): the port and setup declared for a local connector cross with the install request; the card asks main
// for the plan of the same call (ID or own plugin draft, scope, folder, declaration); the card's lines (which app or connector,
// which ports — one per connector the plan grants) cross with main's subject, and a catalog connector's ports with its candidate.
// Malformed ones do not.
test("#2000 a declared local connector crosses the port with the install; the card's connects lines with the subject", async () => {
  const { buildHubInstallSubjectReply, buildSourcesSearchReply } = await import("../host/main/codepuppy-sidecar-messages")
  const wire = fakePort()
  const bridge = createHubBridge(wire.port, { log: () => {} })
  const setup = { app: { name: "Sketchpad", bundle: "Sketchpad.app", brewCask: "sketchpad" }, addon: { command: ["uvx", "sketchpad-mcp==1.0.0", "install-addon"] }, finalStep: "打开 Sketchpad，在「设置 › 插件」里勾选「Sketchpad MCP」。" }
  const request = { requestId: "request_declared", directory: "/work/a", sessionID: "ses_1", agent: "build", ref: { kind: "id" as const, id: "cand_sketch" }, scope: "all-projects" as const, connector: { loopbackPorts: [9876], setup } }
  void bridge.install(request)
  const sent = wire.sent[0] as Record<string, unknown>
  expect(parseCodePuppySidecarInbound(sent)).toEqual({ type: "codepuppy.hub.install.request", id: 1, ...request })
  for (const connector of [{ loopbackPorts: [0] }, { loopbackPorts: [9876, 9876] }, { setup: { app: setup.app, steps: [] } }, { loopbackPorts: [9876], shell: "x" }, "9876", { appEndpoints: { bundleId: "-x" } }, { appEndpoints: { bundleId: "org.blender", name: "Blender" } }])
    expect(parseCodePuppySidecarInbound({ ...sent, connector })).toBeUndefined()
  expect(parseCodePuppySidecarInbound({ ...sent, connector: { appEndpoints: { bundleId: "org.blenderfoundation.blender" } } })).toEqual({ type: "codepuppy.hub.install.request", id: 1, ...request, connector: { appEndpoints: { bundleId: "org.blenderfoundation.blender" } } })
  const digest = "sha256:" + "c".repeat(64)
  const lastId = () => (wire.sent.at(-1) as { id: number }).id
  const image = `docker.io/aliengiraffe/spotdb:0.1.0@sha256:${"a".repeat(64)}`
  const subject = { name: "Sketchpad MCP", source: "mcp-registry" as const, connects: [{ kind: "ports" as const, name: "Sketchpad", ports: [9876] }, { kind: "ports" as const, name: "paint", ports: [8000] }, { kind: "app" as const, bundleId: "org.blenderfoundation.blender", name: "Blender" }, { kind: "container" as const, image }] }
  const call = { scope: "this-project" as const, directory: "/work/a", connector: { loopbackPorts: [9876] } }
  const named = bridge.resolveInstallSubject("cand_sketch", call)
  expect(parseCodePuppySidecarInbound(wire.sent.at(-1))).toEqual({ type: "codepuppy.hub.install-subject.request", id: lastId(), ref: "cand_sketch", ...call })
  wire.deliver(buildHubInstallSubjectReply(lastId(), { ok: true, subject, referenceDigest: digest }))
  expect(await named).toEqual({ subject, referenceDigest: digest })
  for (const connects of [[{ kind: "ports", name: "Sketchpad", ports: [70000] }], [{ kind: "ports", name: "", ports: [9876] }], [{ kind: "ports", name: "Sketchpad", ports: [9876], host: "0.0.0.0" }], { kind: "ports", name: "Sketchpad", ports: [9876] }, [], [{ name: "Sketchpad", ports: [9876] }],
    [{ kind: "app", bundleId: "--help", name: "Blender" }], [{ kind: "container", image: "docker.io/aliengiraffe/spotdb:0.1.0" }], [{ kind: "container", image, args: ["--privileged"] }]] as const) {
    const forged = bridge.resolveInstallSubject("cand_sketch")
    wire.deliver(buildHubInstallSubjectReply(lastId(), { ok: true, subject: { ...subject, connects } as never, referenceDigest: digest }))
    expect(await forged).toBeUndefined()
  }
  // #2000 review: the user's own plugin is planned by main as well; its subject is `created`. A malformed draft is not sent on.
  const draft = { searchId: "search_main", name: "sketchpad-bridge", description: "Drive Sketchpad", files: [{ path: ".mcp.json", text: "{}" }] }
  const own = { name: "sketchpad-bridge", source: "created" as const, listed: true as const, connects: [{ kind: "ports" as const, name: "Sketchpad", ports: [7000] }] }
  const planned = bridge.resolveInstallSubject({ kind: "created", draft })
  expect(parseCodePuppySidecarInbound(wire.sent.at(-1))).toEqual({ type: "codepuppy.hub.install-subject.request", id: lastId(), ref: { kind: "created", draft } })
  wire.deliver(buildHubInstallSubjectReply(lastId(), { ok: true, subject: own, referenceDigest: digest }))
  expect(await planned).toEqual({ subject: own, referenceDigest: digest })
  for (const ref of [{ kind: "created", draft: { ...draft, files: [{ path: 1 }] } }, { kind: "created", draft, extra: 1 }, { kind: "id", id: "cand_sketch" }])
    expect(parseCodePuppySidecarInbound({ type: "codepuppy.hub.install-subject.request", id: 54, ref })).toBeUndefined()
  expect(parseCodePuppySidecarInbound({ type: "codepuppy.hub.install-subject.request", id: 54, ref: "cand_sketch", scope: "everywhere" })).toBeUndefined()
  // #2000 review: a candidate that installs as a catalog listing says so (`listed`), and nothing else does.
  const asListing = { ...subject, listed: true as const }
  const viaListing = bridge.resolveInstallSubject("cand_sketch")
  wire.deliver(buildHubInstallSubjectReply(lastId(), { ok: true, subject: asListing, referenceDigest: digest }))
  expect(await viaListing).toEqual({ subject: asListing, referenceDigest: digest })
  for (const flag of [false, "yes"] as const) {
    const forged = bridge.resolveInstallSubject("cand_sketch")
    wire.deliver(buildHubInstallSubjectReply(lastId(), { ok: true, subject: { ...subject, listed: flag } as never, referenceDigest: digest }))
    expect(await forged).toBeUndefined()
  }
  const result = { searchId: "search_main", query: "sketchpad", sources: [{ source: "catalog" as const, status: "ok" as const, matched: 1, skipped: 0 }], candidates: [] }
  const listed = { id: "mcp:sketchpad", source: "catalog" as const, name: "sketchpad", displayName: "Sketchpad", description: "", kind: "mcp" as const, runs: "local" as const, needsLogin: false, setup, loopbackPorts: [9876], upstream: { version: "1.0.0" } }
  const search = bridge.search({ directory: "/work/a", query: "sketchpad" })
  wire.deliver(buildSourcesSearchReply(lastId(), { result: { ...result, candidates: [listed] } }))
  expect(await search).toEqual({ ok: true, result: { ...result, candidates: [listed] } })
  const forgedPorts = bridge.search({ directory: "/work/a", query: "sketchpad" })
  wire.deliver(buildSourcesSearchReply(lastId(), { result: { ...result, candidates: [{ ...listed, loopbackPorts: [-1] }] } }))
  expect(await forgedPorts).toMatchObject({ ok: false, reason: "error" })
  // DESIGN-connector-local-reach: an app or container candidate and Docker's state cross; malformed ones do not.
  const contained = { ...listed, id: "cand_spotdb", source: "mcp-registry" as const, appEndpoints: { bundleId: "org.blenderfoundation.blender" }, container: { image: "docker.io/aliengiraffe/spotdb:0.1.0" } }
  const withDocker = bridge.search({ directory: "/work/a", query: "spotdb" })
  wire.deliver(buildSourcesSearchReply(lastId(), { result: { ...result, candidates: [contained], docker: "not-running" } }))
  expect(await withDocker).toEqual({ ok: true, result: { ...result, candidates: [contained], docker: "not-running" } })
  for (const forged of [{ candidates: [{ ...contained, container: { image: "-v" } }] }, { candidates: [{ ...contained, appEndpoints: { bundleId: "x" } }] }, { candidates: [contained], docker: "maybe" }]) {
    const answer = bridge.search({ directory: "/work/a", query: "spotdb" })
    wire.deliver(buildSourcesSearchReply(lastId(), { result: { ...result, ...forged } as never }))
    expect(await answer).toMatchObject({ ok: false, reason: "error" })
  }
})

test("R12 B5 source search has its own reply budget while ordinary reads keep 20 seconds",async()=>{
 const {jest}=await import("bun:test")
 const {buildSourcesSearchReply}=await import("../host/main/codepuppy-sidecar-messages")
 const wire=fakePort()
 const bridge=createHubBridge(wire.port)
 jest.useFakeTimers()
 let readDone=false,searchDone=false
 const read=bridge.view({directory:"/work/a"}).then(result=>{readDone=true;return result})
 const search=bridge.search({directory:"/work/a",query:"playwright"}).then(result=>{searchDone=true;return result})
 try{
  jest.advanceTimersByTime(20_001)
  await Promise.resolve()
  expect(readDone).toBe(true)
  expect(searchDone).toBe(false)
  wire.deliver(buildSourcesSearchReply(2,{result:{searchId:"search_real",query:"playwright",sources:[],candidates:[]}}))
  expect(await search).toMatchObject({ok:true,result:{query:"playwright"}})
  expect(await read).toMatchObject({ok:false,reason:"timeout"})
 }finally{jest.useRealTimers()}
})

test("R13 B3 package account read crosses the bridge with a safe projection and rejects malformed replies", async () => {
  const wire = fakePort()
  const bridge = createHubBridge(wire.port, { log: () => {} })
  const pending = bridge.packageAuthorization("claude:github")
  expect(parseCodePuppySidecarInbound(wire.sent[0])).toEqual({ type: "codepuppy.package.authorization.request", id: 1, packageId: "claude:github" })
  wire.deliver({ type: "codepuppy.package.authorization.reply", id: 1, result: { ok: true, packageId: "claude:github", items: [{ kind: "secret", componentId: "mcp", prerequisiteId: "TOKEN", serviceName: "github", label: "Token", saved: false }] } })
  expect(await pending).toMatchObject({ ok: true, items: [{ saved: false }] })
  const bad = bridge.packageAuthorization("claude:github")
  wire.deliver({ type: "codepuppy.package.authorization.reply", id: 2, result: { ok: true, packageId: "claude:github", items: [{ kind: "secret", componentId: "mcp", prerequisiteId: "TOKEN", serviceName: "github", label: "Token", saved: false, value: "rejected" }] } })
  expect(await bad).toMatchObject({ ok: false })
})

// SPEC-engine-config-fence BR-03 / DESIGN-engine-config-fence §4.5:工具策略的写者走这同一个桥(同一个监听、同一个 id 空间、同一个超时);请求过得了
// main 侧的解析,应答由 main 侧的构造器造。没有 parentPort ⇒ 没有这个写者(registerPolicy 退回直接写,CLI / 单测)。
describe("hub-bridge — tool policy writer (I-13)", () => {
  const partition = { account: "acct:1", workspace: "/work/a" }
  const records = [{ selector: { level: "tool", canonical: "builtin::shell" }, state: "disabled" }] as never

  test("only with a port; save / reset go out as main parses them and settle on main's reply: ok, ok with backup, error, malformed, no answer", async () => {
    const messages = await import("../host/main/codepuppy-sidecar-messages")
    expect(createHubBridge(undefined).toolPolicy).toBeUndefined()
    const { port, sent, deliver } = fakePort()
    const lines: string[] = []
    const bridge = createHubBridge(port, { timeoutMs: 50, log: (line) => void lines.push(line) })
    const writer = bridge.toolPolicy!
    const saved = writer.save(partition, records)
    expect(messages.parseToolPolicyWriteRequest(sent[0])).toEqual({ type: "codepuppy.tool-policy.write.request", id: 1, op: "save", partition, records })
    deliver(messages.buildToolPolicyWriteReply(1, { ok: true }))
    expect(await saved).toBeUndefined()
    const reset = writer.reset(partition)
    expect(messages.parseToolPolicyWriteRequest(sent[1])).toEqual({ type: "codepuppy.tool-policy.write.request", id: 2, op: "reset", partition })
    deliver(messages.buildToolPolicyWriteReply(2, { ok: true, backup: "/d/x.json.quarantined-1" }))
    expect(await reset).toEqual({ backup: "/d/x.json.quarantined-1" })
    const refused = writer.save(partition, records).catch((error: Error) => error)
    deliver(messages.buildToolPolicyWriteReply(3, { error: "EACCES: permission denied, open '/d/x.json.tmp'" }))
    expect(String(await refused)).toContain("EACCES: permission denied")
    const malformed = writer.save(partition, records).catch((error: Error) => error)
    deliver({ type: "codepuppy.tool-policy.write.reply", id: 4, ok: "yes" })
    expect(await malformed).toBeInstanceOf(Error)
    const silent = await writer.reset(partition).catch((error: Error) => error)
    expect(String(silent)).toContain("did not answer in time")
    expect(lines.filter((line) => line.includes("tool policy write"))).toHaveLength(3)
  })

  test("one id space with the hub requests: a view request and a tool policy write in flight, answered in reverse order, each settles with its own reply", async () => {
    const messages = await import("../host/main/codepuppy-sidecar-messages")
    const { port, sent, deliver } = fakePort()
    const bridge = createHubBridge(port, { log: () => {} })
    const viewing = bridge.view({ directory: "/work/a" })
    const saving = bridge.toolPolicy!.save(partition, records)
    expect(sent.map((message) => (message as { id: number }).id)).toEqual([1, 2])
    deliver(messages.buildToolPolicyWriteReply(2, { ok: true }))
    deliver(buildHubViewReply(1, { view }))
    expect(await saving).toBeUndefined()
    expect(await viewing).toEqual({ ok: true, view })
  })
})

test("language open messages from main reach every Location and status messages pass main's inbound parser", () => {
  const wire = fakePort()
  const logs: string[] = []
  const bridge = createHubBridge(wire.port, { log: line => logs.push(line) })
  const opened: unknown[] = []
  const release = bridge.onLanguageOpen(message => opened.push(message))
  const open = buildPackageLanguageOpen("/work/project", "file:///work/project/typed.py")
  wire.deliver(open)
  wire.deliver({ ...open, fileUri: "/work/project/typed.py" })
  wire.deliver({ ...open, extra: true })
  release()
  wire.deliver(open)
  expect(opened).toEqual([open])
  expect(logs.filter(line => line.includes("malformed package language open"))).toHaveLength(2)
  const status = { packageId: "claude:pyright-lsp", entryId: "lsp:.claude-plugin/plugin.json#pyright", sourceName: "pyright", treeDigest: "sha256:" + "1".repeat(64), state: "dependency-missing" as const, detail: "pyright-langserver" }
  bridge.languageStatus(status)
  expect(parseCodePuppySidecarInbound(wire.sent.at(-1))).toEqual({ type: "codepuppy.package.lsp.status", ...status })
})

test("private package SessionEnd awaits the owning Location and replies only after cleanup", async () => {
  const wire = fakePort()
  const logs: string[] = []
  const bridge = createHubBridge(wire.port, { log: line => logs.push(line) })
  let release!: () => void
  const held = new Promise<void>(resolve => { release = resolve })
  const seen: string[] = []
  const dispose = bridge.onPackageSession(async message => {
    if (message.sessionId !== "ses_owned") return false
    seen.push(message.action)
    await held
    return true
  })
  // DESIGN v3.1 §6 fixed main-only parentPort message, not an engine/public event.
  wire.deliver({ type: "codepuppy.plugin.session", id: 7, sessionId: "ses_owned", action: "leave", reason: "clear" })
  await Promise.resolve()
  expect(seen).toEqual(["leave"])
  expect(wire.sent).toEqual([])
  release()
  await Bun.sleep(0)
  expect(wire.sent).toEqual([{ id: 7, ok: true }])
  dispose()
  wire.deliver({ type: "codepuppy.plugin.session", id: 8, sessionId: "ses_other", action: "leave", reason: "other" })
  await Bun.sleep(0)
  expect(wire.sent.at(-1)).toMatchObject({ id: 8, ok: false, error: expect.stringContaining("runtime-failed") })
  wire.deliver({ type: "codepuppy.plugin.session", id: 9, sessionId: "ses_owned", action: "leave", reason: "invented" })
  expect(logs.some(line => line.includes("malformed package session"))).toBe(true)
  expect(wire.sent).toHaveLength(2)
})


test("external write scope uses the existing parent port and has no registration operation", async () => {
  const wire = fakePort()
  const bridge = createHubBridge(wire.port, { log: () => {} })
  const input = { access: "write" as const, targets: [{ absolute: "/outside/file", directory: "/outside" }] }
  const promise = bridge.readWriteScope(input)
  expect(parseCodePuppySidecarInbound(wire.sent[0])).toEqual({ type: "codepuppy.write-scope.request", id: 1, ...input })
  wire.deliver(buildWriteScopeReply(1, { revision: 1, targets: [{ absolute: "/outside/file", outcome: "writable", realDirectory: "/outside", kind: "directory" }] }))
  expect(await promise).toEqual({ revision: 1, targets: [{ absolute: "/outside/file", outcome: "writable", realDirectory: "/outside", kind: "directory" }] })
  // C-1: a fixed global/user-config target crosses the same R6 reply.
  const fixed = bridge.readWriteScope(input)
  wire.deliver(buildWriteScopeReply(2, { revision: 1, targets: [{ absolute: "/outside/file", outcome: "fixed", realDirectory: "/outside", kind: "directory" }] }))
  expect(await fixed).toEqual({ revision: 1, targets: [{ absolute: "/outside/file", outcome: "fixed", realDirectory: "/outside", kind: "directory" }] })
  expect(await createHubBridge(undefined, { log: () => {} }).readWriteScope(input)).toEqual({ error: "unavailable" })
})
import { bindDocumentRuntimeVerification } from "./document-runtime-bridge"
import type { Location } from "../../schema/src/location"
import type { DocumentRuntimeVerifyTask } from "../../util/src/codepuppy-document"

describe("document runtime bridge", () => {
  test("early tasks remain for their owning Location, deduplicate execution and terminate cancellation", async () => {
    const wire = fakePort()
    const bridge = createHubBridge(wire.port, { timeoutMs: 1, log: () => {} })
    const location = { directory: "/work/owner" as Location.Ref["directory"] }
    const task: DocumentRuntimeVerifyTask = { kind: "libreoffice", taskId: "task-1", registrationId: "registration-1", sidecarGeneration: 7, location, pinId: "libreoffice/darwin-arm64/test", pinSha256: "a".repeat(64), runtimeRoot: "/state/candidate", jobRoot: "/state/jobs/task-1" }
    wire.deliver({ type: "codepuppy.document.runtime.verify", task })
    let spawned = 0
    const other = bindDocumentRuntimeVerification(bridge, { directory: "/work/other" as Location.Ref["directory"] }, 7, "other-registration", async () => { throw Error("wrong Location") })
    const cleanup = bindDocumentRuntimeVerification(bridge, location, 7, "registration-1", async (task, signal) => {
      spawned++
      await new Promise<void>((resolve) => signal.addEventListener("abort", () => resolve(), { once: true }))
      return { ...task, status: "completed", version: "test", pdfPath: "/state/jobs/task-1/probe.pdf", pdfSha256: "b".repeat(64), pageCount: 1 }
    })
    wire.deliver({ type: "codepuppy.document.runtime.verify", task })
    expect(spawned).toBe(1)
    wire.deliver({ type: "codepuppy.document.runtime.verify.cancel", ref: task })
    await cleanup(); await other()
    expect(wire.sent).toHaveLength(2) // replay has the same terminal result, never another spawn
    expect(wire.sent.every((message) => (message as { receipt: { status: string } }).receipt.status === "cancelled")).toBe(true)
  })
})

test("document verification ignores an old registration in the same Location and generation", async () => {
  const wire = fakePort(); const bridge = createHubBridge(wire.port, { log: () => {} })
  const location = { directory: "/work/owner" as Location.Ref["directory"] }
  let ran = 0
  const cleanup = bindDocumentRuntimeVerification(bridge, location, 7, "new-registration", async (task) => { ran++; return { ...task, status: "cancelled", reason: "requested" } })
  wire.deliver({ type: "codepuppy.document.runtime.verify", task: { kind: "libreoffice", taskId: "old-task", registrationId: "old-registration", sidecarGeneration: 7, location, pinId: "libreoffice/darwin-arm64/test", pinSha256: "a".repeat(64), runtimeRoot: "/state/candidate", jobRoot: "/state/jobs/old" } })
  await cleanup(); expect(ran).toBe(0); expect(wire.sent).toHaveLength(0)
})

// Fast layer, #1760: the sidecar's launcher lane shares this parentPort; its replies are neither the hub's nor log noise.
test("launcher-lane messages on the shared parentPort are left to the sidecar host without a log line", () => {
  const wire = fakePort()
  const lines: string[] = []
  createHubBridge(wire.port, { log: (line) => void lines.push(line) })
  wire.deliver({ type: "codepuppy.connector-launch.reply", id: 7, sidecarGeneration: "2", ok: true, value: null })
  wire.deliver({ type: "codepuppy.pinned-file.result", id: 8, sidecarGeneration: "2", delivery: { result: { ok: false, error: "cancelled" } } })
  wire.deliver({ type: "codepuppy.hub.request.reply", id: 9, record: null })
  expect(lines).toEqual(["[@codepuppy/ext] hub bridge: codepuppy.hub.request.reply for no pending request ignored"])
})

test("native source sync settles by id and reports unavailable without a port", async () => {
  const wire = fakePort()
  const bridge = createHubBridge(wire.port, { log: () => {}, timeoutMs: 30_000 })
  const source = { file: "/h/.claude/skills/a/SKILL.md", kind: "skill" as const, entry: "a", active: true }
  const state = { file: source.file, kind: source.kind, entry: source.entry, desiredState: "disabled" as const, removed: false }
  const pending = bridge.syncNativeSources({ directory: "/w", sources: [source] })
  const sent = wire.sent.at(-1) as { type: string; id: number }
  expect(sent).toMatchObject({ type: "codepuppy.package.source", operation: "sync", directory: "/w", sources: [source] })
  wire.deliver({ id: sent.id + 100, ok: true, states: [] })
  wire.deliver({ id: sent.id, ok: true, states: [state] })
  expect(await pending).toEqual([state])
  expect(bridge.nativeStates()).toEqual([state])
  const failed = bridge.syncNativeSources({ directory: "/w", sources: [] })
  wire.deliver({ id: (wire.sent.at(-1) as { id: number }).id, ok: false, code: "write-failed", message: "no" })
  expect(await failed).toBeUndefined()
  expect(bridge.nativeStates()).toEqual([state])
  expect(await createHubBridge(undefined, { log: () => {} }).syncNativeSources({ directory: "/w", sources: [] })).toBeUndefined()
})

// Fast layer, #1994 (DESIGN-desktop-sole-authority-and-ux §4.2.2): main's revision notice only marks this process's own
// snapshot root dirty; a notice carrying anything else (a path, a bad revision) never reaches the cache.
test("a runtime snapshot notice reaches this process's snapshot cache; malformed notices are dropped", async () => {
  const { publishTestBootstrap, unpublishTestBootstrap } = await import("../test-fixtures/codepuppy-bootstrap")
  const { runtimeSnapshotCache } = await import("../host/shared/extension-runtime-snapshot-read")
  const globalRoot = "/tmp/codepuppy-snapshot-notice"
  publishTestBootstrap({ globalRoot })
  const notify = spyOn(runtimeSnapshotCache(), "notify").mockImplementation(() => {})
  try {
    const wire = fakePort()
    const lines: string[] = []
    createHubBridge(wire.port, { log: (line) => void lines.push(line) })
    wire.deliver({ type: "codepuppy.runtime-snapshot.changed", revision: 7 })
    expect(notify.mock.calls).toEqual([[globalRoot, 7]])
    for (const bad of [{ revision: 8, path: "/elsewhere" }, { revision: -1 }, { revision: "9" }, {}]) wire.deliver({ type: "codepuppy.runtime-snapshot.changed", ...bad })
    expect(notify).toHaveBeenCalledTimes(1)
    expect(lines).toEqual(Array(4).fill("[@codepuppy/ext] dropped a malformed runtime snapshot notice"))
    expect(wire.sent).toEqual([])
  } finally {
    notify.mockRestore()
    unpublishTestBootstrap()
  }
})

// alpha-work#233 (lifecycle audit 二.4): the hub shares the sidecar's parentPort with other lanes that number their own ids
// from 1 — main's MCP-runtime requests (mcp-runtime-message.ts), skill-consent replies, and replies with no `codepuppy.` type
// (credentials, package-manager environment). Red on 6f7df44e8b: whichever arrived first under the same id consumed the
// hub's waiter and settled it as a malformed answer, so the real reply that followed found nothing.
test("#233 another lane's message under the same id leaves the hub's waiter for its real reply", async () => {
  const { createMcpRuntimeClient } = await import("../host/main/mcp-runtime-message")
  const wire = fakePort()
  const lines: string[] = []
  const bridge = createHubBridge(wire.port, { log: (line) => void lines.push(line) })
  const pending = bridge.view({ directory: "/work/a" })
  const id = (wire.sent[0] as { id: number }).id
  // Main asks the engine's MCP runtime for a tool card's view through the same port, with its own first id.
  const runtime = createMcpRuntimeClient((message) => wire.deliver(message), () => {})
  void runtime.request({ op: "apps.toolView", directory: "/work/a", server: "codepuppy-video", tool: "transcript" }).catch(() => {})
  // Shapes as main posts them: mcp-skill-consent-host.ts:264, server.ts:1413, sidecar-credentials.ts:138.
  wire.deliver({ type: "codepuppy.skill-consent.reply", id, reply: { ok: false, reason: "store-unavailable" } })
  wire.deliver({ type: "package-manager-environment.result", id, environment: {} })
  wire.deliver({ type: "credentials", id, error: "credential table unavailable" })
  wire.deliver(buildHubViewReply(id, { view }))
  expect(await pending).toEqual({ ok: true, view })
  expect(lines.some((line) => line.includes("malformed reply"))).toBe(false)
})

test("#233 an untyped reply still settles only the request that expects one", async () => {
  const wire = fakePort()
  const bridge = createHubBridge(wire.port, { log: () => {}, timeoutMs: 30_000 })
  const source = { file: "/h/.claude/skills/a/SKILL.md", kind: "skill" as const, entry: "a", active: true }
  const state = { file: source.file, kind: source.kind, entry: source.entry, desiredState: "disabled" as const, removed: false }
  const pending = bridge.syncNativeSources({ directory: "/w", sources: [source] })
  const id = (wire.sent.at(-1) as { id: number }).id
  wire.deliver({ type: "package-manager-environment.result", id, environment: {} })
  wire.deliver({ type: "credentials", id, error: "credential table unavailable" })
  wire.deliver({ id, ok: true, states: [state] })
  expect(await pending).toEqual([state])
})
