import { buildWriteScopeRequest, buildWriteScopeReply, parseWriteScopeReply } from "../../../ext/host/main/codepuppy-sidecar-messages"
import { buildPackageManagerControlRequest, buildPackageManagerControlReply, parsePackageManagerControlReply } from "../../../ext/host/main/codepuppy-sidecar-messages"
// REQ-234 `#1529` I6:parentPort `codepuppy.*` 消息族封闭 —— 只认三种 ext → main 的形状,其余(含未知 alpha.* type、
// main → ext 方向、形状不对)一律 undefined,由收方丢弃。
import { describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { FrameCase, FrameInput } from "../../../../scripts/native-architecture/wire"
import goldenVectors from "../../../../scripts/native-architecture/wire/golden-vectors.json"
import { buildUnattendedLive, buildUnattendedAck, parseUnattendedLive, parseUnattendedAck } from "../../../ext/host/main/codepuppy-sidecar-messages"
import {
  buildHubRequestQuery,
  buildHubRequestReply,
  buildHubViewReply,
  buildHubViewRequest,
  buildReloadReport,
  buildReloadRequest,
  isCodePuppySidecarMessage,
  isHubRequestId,
  parseCodePuppySidecarInbound,
  parseHubRequestReply,
  parseHubViewReply,
  parseReloadRequest,
  type HubView,
} from "../../../ext/host/main/codepuppy-sidecar-messages"

test("prepared package-manager wire accepts only host identity and private binary input", () => {
  // #2000 C1: the approval evidence is word lists; anything else is not an authorization.
  const input = { fenced: true as const, shellID: "sh_1", sessionID: "ses_1", messageID: "msg_1", callID: "call_1", command: "brew --prefix", cwd: "/project", shell: "/bin/sh", approvedCommands: [["pipx", "install", "cowsay"]] }
  const request = buildPackageManagerControlRequest(1, { op: "authorize", input })
  expect(parseCodePuppySidecarInbound(request)).toEqual(request)
  const { approvedCommands: _, ...unapproved } = input
  for (const forged of [{ ...input, env: {} }, { ...input, approved: true }, { ...input, callID: undefined }, unapproved, { ...input, approvedCommands: [[]] }, { ...input, approvedCommands: ["pipx install cowsay"] }, { ...input, approvedCommands: [["pipx", 1]] }]) expect(parseCodePuppySidecarInbound({ ...request, request: { op: "authorize", input: forged } })).toBeUndefined()
  const { sessionID, messageID, callID, cwd } = input
  const folders = { sessionID, messageID, callID, commands: ["npm i -g x"], cwd, switchedOn: true as const, allowedForGood: true as const, again: [{ messageID: "msg_0", callID: "call_0" }] }
  const asked = buildPackageManagerControlRequest(3, { op: "folders", input: folders })
  expect(parseCodePuppySidecarInbound(asked)).toEqual(asked)
  for (const forged of [{ ...folders, allowedForGood: false }, { ...folders, again: [{ callID: "call_0" }] }, { ...folders, again: "call_0" }]) expect(parseCodePuppySidecarInbound({ ...asked, request: { op: "folders", input: forged } })).toBeUndefined()
  const lease = { executionID: "execution", nodes: [{ nodeID: "node" }], helperService: "service", executionSource: "source", shellPrivateInput: { fd: 3, data: new Uint8Array([10]) } }
  const reply = buildPackageManagerControlReply(1, { ok: true, lease })
  expect(parsePackageManagerControlReply(reply)).toEqual(reply)
  for (const privateInput of [{ fd: 10, data: lease.shellPrivateInput.data }, { fd: 3, data: "secret" }]) expect(parsePackageManagerControlReply({ ...reply, result: { ok: true, lease: { ...lease, shellPrivateInput: privateInput } } })).toBeUndefined()
  for (const op of [{ op: "bind" as const, executionID: "execution", pid: 42 }, { op: "finish" as const, executionID: "execution" }, { op: "cancel" as const, executionID: "execution", reason: "timeout" as const }]) {
    expect(parseCodePuppySidecarInbound(buildPackageManagerControlRequest(2, op))).toEqual(buildPackageManagerControlRequest(2, op))
    expect(parseCodePuppySidecarInbound(buildPackageManagerControlRequest(2, { ...op, argv: [] } as never))).toBeUndefined()
  }
})

test("无人值守快照和回执成对解析,坏输入与反方向消息被丢弃", () => {
  const live = buildUnattendedLive({ seq: 1, nonce: "random-nonce", sessions: [{ sessionID: "ses_a", promptID: "msg_a" }] })
  const ack = buildUnattendedAck(live.seq, live.nonce)
  expect(parseUnattendedLive(live)).toEqual(live)
  expect(parseUnattendedAck(ack)).toEqual(ack)
  expect(parseCodePuppySidecarInbound(ack)).toEqual(ack)
  expect(parseCodePuppySidecarInbound(live)).toBeUndefined()
  expect(parseUnattendedLive(ack)).toBeUndefined()
  for (const bad of [null, [], { ...live, seq: NaN }, { ...live, nonce: "" }, { ...live, sessions: [null] }, { ...live, sessions: [{ sessionID: "s", promptID: 1 }] }, { ...live, sessions: [{ sessionID: "s", promptID: "m", agent: false }] }])
    expect(parseUnattendedLive(bad)).toBeUndefined()
  expect(parseUnattendedAck({ ...ack, seq: 1.5 })).toBeUndefined()
  expect(parseUnattendedAck({ ...ack, nonce: false })).toBeUndefined()
})

describe("codepuppy-sidecar-messages — 入站只认三种(I6)", () => {
  test("三种 ext → main 的消息按合同解析;多余字段不进结果", () => {
    expect(
      parseCodePuppySidecarInbound({
        type: "codepuppy.hub.view.request",
        id: 3,
        directory: "/work/a",
        sessionID: "ses_1",
        agent: "build",
        query: "pdf",
        extra: "dropped",
      }),
    ).toEqual({ type: "codepuppy.hub.view.request", id: 3, directory: "/work/a", sessionID: "ses_1", agent: "build", query: "pdf" })
    expect(parseCodePuppySidecarInbound({ type: "codepuppy.hub.request.request", id: 4, requestId: "req_abcdefgh" })).toEqual({
      type: "codepuppy.hub.request.request",
      id: 4,
      requestId: "req_abcdefgh",
    })
    expect(
      parseCodePuppySidecarInbound({
        type: "codepuppy.reload.report",
        generation: 7,
        scope: { directory: "/work/a" },
        outcome: "waiting",
        directories: ["/work/a"],
        error: "2 session(s) busy",
      }),
    ).toEqual({
      type: "codepuppy.reload.report",
      generation: 7,
      scope: { directory: "/work/a" },
      outcome: "waiting",
      directories: ["/work/a"],
      error: "2 session(s) busy",
    })
  })

  test("未知 alpha.* type、main → ext 方向、形状不对:一律 undefined", () => {
    const rejected: unknown[] = [
      { type: "codepuppy.hub.install", id: 1, catalogId: "mcp:x" },
      { type: "codepuppy.reload.request", generation: 1, scope: "global", items: [], reason: "x" },
      { type: "codepuppy.hub.view.reply", id: 1, view: { directory: "/", rows: [], warnings: [] } },
      { type: "codepuppy.hub.view.request", id: -1, directory: "/work" },
      { type: "codepuppy.hub.view.request", id: 1.5, directory: "/work" },
      { type: "codepuppy.hub.view.request", id: 1, directory: "" },
      { type: "codepuppy.hub.view.request", id: 1, directory: "/work", sessionID: 7 },
      { type: "codepuppy.hub.request.request", id: 1, requestId: "short" },
      { type: "codepuppy.hub.request.request", id: 1, requestId: "has space in it" },
      { type: "codepuppy.reload.report", generation: 1, scope: "everything", outcome: "reloaded", directories: [] },
      { type: "codepuppy.reload.report", generation: 1, scope: { directory: "/a", extra: 1 }, outcome: "reloaded", directories: [] },
      { type: "codepuppy.reload.report", generation: 1, scope: "global", outcome: "maybe", directories: [] },
      { type: "codepuppy.reload.report", generation: 1, scope: "global", outcome: "reloaded", directories: [3] },
      null,
      "codepuppy.hub.view.request",
      [],
    ]
    for (const message of rejected) expect(parseCodePuppySidecarInbound(message)).toBeUndefined()
  })

  test("族判定只看 alpha. 前缀:write-probe / ready 等既有消息不属于本族", () => {
    expect(isCodePuppySidecarMessage({ type: "codepuppy.anything" })).toBe(true)
    expect(isCodePuppySidecarMessage({ type: "write-probe-result", id: 1, outcome: "writable" })).toBe(false)
    expect(isCodePuppySidecarMessage({ type: "ready" })).toBe(false)
    expect(isCodePuppySidecarMessage(undefined)).toBe(false)
  })

  test("requestId 形状冻结:8–64 位 [A-Za-z0-9_-]", () => {
    expect(isHubRequestId("abcd1234")).toBe(true)
    expect(isHubRequestId("A_b-".repeat(16))).toBe(true)
    expect(isHubRequestId("abc1234")).toBe(false)
    expect(isHubRequestId("x".repeat(65))).toBe(false)
    expect(isHubRequestId("abcd/1234")).toBe(false)
    expect(isHubRequestId(12345678)).toBe(false)
  })

  test("main 构造的重载请求过得了 ext 侧的严格解析;force 只有 true 一种取值", () => {
    const built = buildReloadRequest({
      generation: 2,
      origin: "user-reload-now",
      scope: { directory: "/work/a" },
      items: [{ id: "skill:writer", scope: "global" }],
      reason: "installed skill writer",
      force: true,
    })
    expect(parseReloadRequest(built)).toEqual(built)
    expect(parseReloadRequest(buildReloadRequest({ generation: 3, origin: "ledger-commit", scope: "global", items: [], reason: "x" }))).toEqual({
      type: "codepuppy.reload.request",
      generation: 3,
      origin: "ledger-commit",
      scope: "global",
      items: [],
      reason: "x",
    })
    expect(parseReloadRequest({ ...built, force: false })).toBeUndefined()
    expect(parseReloadRequest({ ...built, items: [{ id: "x", scope: "everywhere" }] })).toBeUndefined()
  })

  // DESIGN-v033-core-reliability §4.4(#1919):每个请求带来源;强制只属于用户的「立即重载」。
  test("重载请求带来源:缺来源、未知来源、非「立即重载」带 force 一律作废", () => {
    const built = buildReloadRequest({ generation: 4, origin: "credential-recovery", scope: "global", items: [], reason: "x" })
    expect(built.origin).toBe("credential-recovery")
    expect(parseReloadRequest(built)?.origin).toBe("credential-recovery")
    const { origin: _origin, ...missing } = built
    expect(parseReloadRequest(missing)).toBeUndefined()
    expect(parseReloadRequest({ ...built, origin: "anything" })).toBeUndefined()
    expect(parseReloadRequest({ ...built, force: true })).toBeUndefined()
    expect(parseReloadRequest({ ...built, origin: "user-reload-now", force: true })?.force).toBe(true)
  })
})

// `#1531`:ext 那一侧 —— ext 建的三种过得了 main 的入站解析;main 建的两种应答过得了 ext 的解析,形状不对一律作废。
describe("codepuppy-sidecar-messages — ext 侧 build/parse(#1531)", () => {
  const view: HubView = {
    directory: "/work/a",
    rows: [
      {
        id: "skill:writer",
        scope: "global",
        name: "writer",
        kind: "skill",
        displayName: "Writer",
        description: "writes",
        installed: true,
        enabled: true,
        state: "reload-pending",
        stateReason: { code: "reload-waiting", detail: "1 session(s) busy" },
        authorization: "none",
        agentNote: "本会话权限未核验",
      },
      { id: "mcp:x", scope: null, name: "x", kind: "mcp", displayName: "X", description: "", installed: false, enabled: false, state: "not-installed", authorization: "secret:TOKEN" },
    ],
    warnings: ["w"],
  }

  test("ext 建的三种 ext → main 消息逐字过 main 的入站解析", () => {
    const request = buildHubViewRequest({ id: 9, directory: "/work/a", sessionID: "ses_1", agent: "build", query: "" })
    expect(parseCodePuppySidecarInbound(request)).toEqual(request)
    const query = buildHubRequestQuery(10, "req_abcdefgh")
    expect(parseCodePuppySidecarInbound(query)).toEqual(query)
    const report = buildReloadReport({ generation: 4, scope: { directory: "/work/a" }, outcome: "failed", directories: ["/work/a"], error: "reload failed" })
    expect(parseCodePuppySidecarInbound(report)).toEqual(report)
  })

  test("main 建的两种应答逐字过 ext 的解析(含 error 臂与 record:null)", () => {
    for (const reply of [buildHubViewReply(1, { view }), buildHubViewReply(2, { error: "boom" })]) expect(parseHubViewReply(reply)).toEqual(reply)
    const record = { requestId: "req_abcdefgh", packageId: "claude:x", stage: "committed" as const }
    for (const reply of [
      buildHubRequestReply(3, { record }),
      buildHubRequestReply(4, { record: null }),
      buildHubRequestReply(5, { error: "boom" }),
      buildHubRequestReply(6, { record: { requestId: "req_abcdefgh", stage: "failed", outcome: { ok: false, code: "unknown-id", detail: "no" } } }),
    ])
      expect(parseHubRequestReply(reply)).toEqual(reply)
  })

  test("应答里任何一处形状不对 ⇒ 整条作废(不交给 agent 半个视图)", () => {
    const bad = (patch: Record<string, unknown>) => ({ ...view.rows[0], ...patch })
    const rejectedViews: unknown[] = [
      { type: "codepuppy.hub.view.reply", id: 1, view: { ...view, rows: [bad({ state: "maybe" })] } },
      { type: "codepuppy.hub.view.reply", id: 1, view: { ...view, rows: [bad({ scope: "everywhere" })] } },
      { type: "codepuppy.hub.view.reply", id: 1, view: { ...view, rows: [bad({ stateReason: { code: "nope" } })] } },
      { type: "codepuppy.hub.view.reply", id: 1, view: { ...view, rows: [bad({ installed: "yes" })] } },
      { type: "codepuppy.hub.view.reply", id: 1, view: { ...view, warnings: [3] } },
      { type: "codepuppy.hub.view.reply", id: -1, view },
      { type: "codepuppy.hub.request.reply", id: 1, view },
    ]
    for (const message of rejectedViews) expect(parseHubViewReply(message)).toBeUndefined()
    const rejectedRecords: unknown[] = [
      { type: "codepuppy.hub.request.reply", id: 1, record: { requestId: "short", catalogId: "x", stage: "committed" } },
      { type: "codepuppy.hub.request.reply", id: 1, record: { requestId: "req_abcdefgh", catalogId: "x", stage: "installed" } },
      { type: "codepuppy.hub.request.reply", id: 1, record: { requestId: "req_abcdefgh", catalogId: "x", stage: "committed", scope: "elsewhere" } },
      { type: "codepuppy.hub.request.reply", id: 1 },
      { type: "codepuppy.hub.view.reply", id: 1, record: null },
    ]
    for (const message of rejectedRecords) expect(parseHubRequestReply(message)).toBeUndefined()
  })

  test("#1533:可选 priceNote 逐字保留;缺席不造字段;非字符串拒绝整条应答", () => {
    for (const priceNote of ["预留 US$1.00,按实际用量结算", "", undefined]) {
      const priced = { ...view, rows: [{ ...view.rows[0]!, ...(priceNote === undefined ? {} : { priceNote }) }] }
      expect(parseHubViewReply(buildHubViewReply(1, { view: priced }))).toEqual(buildHubViewReply(1, { view: priced }))
    }
    for (const priceNote of [null, 1, {}, []])
      expect(parseHubViewReply({ type: "codepuppy.hub.view.reply", id: 1, view: { ...view, rows: [{ ...view.rows[0], priceNote }] } })).toBeUndefined()
  })
})

test("A3 source search and install messages round-trip only opaque IDs and reject caller-supplied locations of content", async () => {
  const contract = await import("../../../ext/host/main/codepuppy-sidecar-messages")
  const search = contract.buildSourcesSearchRequest({ id: 7, directory: "/work/a", query: "playwright" })
  expect(contract.parseCodePuppySidecarInbound(search)).toEqual(search)
  const install = contract.buildHubInstallRequest({ id: 8, requestId: "request_a3", directory: "/work/a", sessionID: "ses_1", agent: "build", ref: { kind: "id", id: "cand_main_issued" }, scope: "all-projects" })
  expect(contract.parseCodePuppySidecarInbound(install)).toEqual(install)
  expect(contract.parseCodePuppySidecarInbound({ ...install, ref: { kind: "id", id: "cand_main_issued", url: "https://not-an-issued-definition.example/plugin" } })).toBeUndefined()
  expect(contract.parseCodePuppySidecarInbound({ ...install, scope: "choose-route" })).toBeUndefined()
  // #2000 R2 #1:批准的那张卡的摘要随请求到 main。
  const bound = { ...install, shown: "sha256:" + "b".repeat(64) }
  expect(contract.parseCodePuppySidecarInbound(bound)).toEqual(bound)
  expect(contract.parseCodePuppySidecarInbound({ ...install, shown: 7 })).toBeUndefined()
  // #2000:自制插件也由 main 做安装计划,批准的那张卡的摘要同样随请求到 main。
  const own = { ...install, ref: { kind: "created" as const, draft: { searchId: "search_a3", name: "own", description: "d", files: [{ path: "skills/a/SKILL.md", text: "x" }] } }, shown: "sha256:" + "d".repeat(64) }
  expect(contract.parseCodePuppySidecarInbound(own)).toEqual(own)
  expect(contract.parseHubInstallReply(contract.buildHubInstallReply(8, { accepted: true }))).toEqual({ type: "codepuppy.hub.install.reply", id: 8, accepted: true })
})

test("D3 created refs round-trip without a draft content cap, and malformed file shapes are discarded", () => {
  const message = {
    type: "codepuppy.hub.install.request", id: 31, requestId: "request_created_transport",
    directory: "/project", sessionID: "ses_created", agent: "build", scope: "this-project",
    ref: { kind: "created", draft: { searchId: "search_owned", name: "own-report", description: "Own report", files: [{ path: "skills/report/SKILL.md", text: "x".repeat(131072) }] } },
  }
  expect(parseCodePuppySidecarInbound(message)).toEqual(message)
  expect(parseCodePuppySidecarInbound({ ...message, ref: { ...message.ref, draft: { ...message.ref.draft, files: [{ path: "skills/report/SKILL.md", text: false }] } } })).toBeUndefined()
})

test("R13 B3 package authorization messages reject malformed inputs and credential-bearing projections", async () => {
  const messages = await import("../../../ext/host/main/codepuppy-sidecar-messages")
  const request = messages.buildPackageAuthorizationQuery(1, "claude:github")
  expect(messages.parseCodePuppySidecarInbound(request)).toEqual(request)
  for (const bad of [{ ...request, packageId: "" }, { ...request, packageId: {} }, { ...request, secret: "rejected" }])
    expect(messages.parseCodePuppySidecarInbound(bad)).toBeUndefined()
  const item = { kind: "mcp-oauth" as const, componentId: "mcp", prerequisiteId: "oauth", serviceName: "Docs", label: "Docs", authenticated: false, status: "needs_auth" }
  const reply = messages.buildPackageAuthorizationReply(1, { ok: true, packageId: "claude:github", items: [item] })
  expect(messages.parsePackageAuthorizationReply(reply)).toEqual(reply)
  for (const bad of [{ ...reply, result: { ok: true, packageId: "claude:github", items: [{ ...item, path: "/private" }] } }, { ...reply, result: { ok: true, packageId: "claude:github", items: [{ ...item, authenticated: "false" }] } }])
    expect(messages.parsePackageAuthorizationReply(bad)).toBeUndefined()
})

// SPEC-engine-config-fence BR-03 / DESIGN-engine-config-fence §4.5:工具策略改写经这条窄通道交给 main 写。请求与应答各自一对 build / parse,
// 形状不对一律 undefined;这两种消息由 server.ts 接收链上自己的那一环处理,不进 hub 的入站族。
test("I-13 tool policy write: requests (save / reset) and replies (ok / ok with backup / error) round-trip; malformed shapes are discarded; the request is not part of the hub inbound family", async () => {
  const messages = await import("../../../ext/host/main/codepuppy-sidecar-messages")
  const partition = { account: "acct:1", workspace: "/work/a" }
  const records = [{ selector: { level: "tool", canonical: "builtin::shell" }, state: "disabled" }] as never
  const save = messages.buildToolPolicyWriteRequest({ id: 4, op: "save", partition, records })
  expect(save).toEqual({ type: "codepuppy.tool-policy.write.request", id: 4, op: "save", partition, records })
  expect(messages.parseToolPolicyWriteRequest(save)).toEqual(save)
  const reset = messages.buildToolPolicyWriteRequest({ id: 5, op: "reset", partition })
  expect(reset).toEqual({ type: "codepuppy.tool-policy.write.request", id: 5, op: "reset", partition })
  expect(messages.parseToolPolicyWriteRequest(reset)).toEqual(reset)
  for (const bad of [
    { ...save, id: -1 },
    { ...save, op: "delete" },
    { ...save, partition: { account: "acct:1" } },
    { ...save, partition: { ...partition, extra: "x" } },
    { ...save, records: "all" },
    { ...save, records: [null] },
    { ...reset, records: [] },
    { ...save, type: "codepuppy.tool-policy.write.reply" },
    "codepuppy.tool-policy.write.request",
  ])
    expect(messages.parseToolPolicyWriteRequest(bad), JSON.stringify(bad)).toBeUndefined()
  expect(messages.parseCodePuppySidecarInbound(save)).toBeUndefined()

  for (const reply of [
    messages.buildToolPolicyWriteReply(4, { ok: true }),
    messages.buildToolPolicyWriteReply(5, { ok: true, backup: "/d/x.json.quarantined-1" }),
    messages.buildToolPolicyWriteReply(6, { error: "EACCES: permission denied, open '/d/x.json.tmp'" }),
  ])
    expect(messages.parseToolPolicyWriteReply(reply)).toEqual(reply)
  expect(messages.buildToolPolicyWriteReply(4, { ok: true })).toEqual({ type: "codepuppy.tool-policy.write.reply", id: 4, ok: true })
  for (const bad of [
    { type: "codepuppy.tool-policy.write.reply", id: 4, ok: "yes" },
    { type: "codepuppy.tool-policy.write.reply", id: 4, ok: true, backup: 3 },
    { type: "codepuppy.tool-policy.write.reply", id: 4, error: "" },
    { type: "codepuppy.tool-policy.write.reply", id: 4 },
    { type: "codepuppy.tool-policy.write.request", id: 4, ok: true },
  ])
    expect(messages.parseToolPolicyWriteReply(bad), JSON.stringify(bad)).toBeUndefined()
})

test("package option and version states round trip while sensitive values never enter the reply", async () => {
  const messages = await import("../../../ext/host/main/codepuppy-sidecar-messages")
  const base = { componentId: "bundle:settings", prerequisiteId: "debug", serviceName: "service", label: "Debug", kind: "option" as const, key: "DEBUG", type: "boolean" as const, description: "Source description", required: false, sensitive: false, configured: true, value: false }
  const reply = messages.buildPackageAuthorizationReply(7, { ok: true, packageId: "claude:settings", items: [base, { ...base, key: "SECRET", type: "string", sensitive: true, value: "DO_NOT_RETURN_THIS_VALUE" }, { kind: "mcp-version", componentId: "mcp:tool", prerequisiteId: "version", serviceName: "tool", label: "Tool", key: "mcp:tool", token: "tool@latest", value: "2.0.0", suggestion: "2.0.0" }] })
  expect(messages.parsePackageAuthorizationReply(reply)).toEqual(reply)
  expect(JSON.stringify(reply)).not.toContain("DO_NOT_RETURN_THIS_VALUE")
  expect(reply.result).toMatchObject({ items: [{ value: false }, { sensitive: true }, { value: "2.0.0", suggestion: "2.0.0" }] })
  const invalid = structuredClone(reply)
  if (!invalid.result.ok) throw Error("expected state")
  Object.assign(invalid.result.items[1]!, { value: "DO_NOT_RETURN_THIS_VALUE" })
  expect(messages.parsePackageAuthorizationReply(invalid)).toBeUndefined()
})


test("external write scope has one read-only contract and rejects malformed or granting messages", () => {
  const targets = [{ absolute: "/outside/a", directory: "/outside" }]
  const query = buildWriteScopeRequest(1, { access: "write", targets })
  expect(parseCodePuppySidecarInbound(query)).toEqual(query)
  const reply = buildWriteScopeReply(1, { revision: 3, targets: [{ absolute: targets[0]!.absolute, outcome: "needs-approval", realDirectory: "/private/outside", kind: "directory" }] })
  expect(parseWriteScopeReply(reply)).toEqual(reply)
  // v7 BR-11: a folder R4 can never grant is its own outcome; the raw path is echoed, the real directory travels beside it.
  const ineligible = buildWriteScopeReply(2, { revision: 3, targets: [{ absolute: "/Users/me/link/../f", outcome: "ineligible", realDirectory: "/Users/me", kind: "directory" }] })
  expect(parseWriteScopeReply(ineligible)).toEqual(ineligible)
  // v8 BR-08: a new path directly in HOME is approved as itself; the location may be a file.
  const newPath = buildWriteScopeReply(3, { revision: 3, targets: [{ absolute: "/Users/me/note.txt", outcome: "needs-approval", realDirectory: "/Users/me/note.txt", kind: "new-path" }] })
  expect(parseWriteScopeReply(newPath)).toEqual(newPath)
  for (const bad of [{ ...query, register: true }, { ...query, targets: [{ absolute: "relative", directory: "/outside" }] }, { ...query, access: "execute" }, { ...query, id: -1 }]) expect(parseCodePuppySidecarInbound(bad)).toBeUndefined()
  for (const target of [
    { absolute: "/outside/a", outcome: "granted", realDirectory: "/outside", kind: "directory" }, { absolute: "/outside/a", outcome: "needs-approval", kind: "directory" },
    { absolute: "/outside/a", outcome: "needs-approval", realDirectory: "outside", kind: "directory" }, { absolute: "/outside/a", outcome: "needs-approval", realDirectory: "/outside", kind: "directory", register: true },
    // The v7 three-key shape and an unknown kind are refused whole.
    { absolute: "/outside/a", outcome: "needs-approval", realDirectory: "/outside" }, { absolute: "/outside/a", outcome: "needs-approval", realDirectory: "/outside", kind: "home" },
  ])
    expect(parseWriteScopeReply({ ...reply, result: { revision: 3, targets: [target] } })).toBeUndefined()
  expect(parseCodePuppySidecarInbound(reply)).toBeUndefined()
})
import { parseDocumentRuntimeMessage } from "../../../ext/host/main/codepuppy-sidecar-messages"
test("document runtime notifications validate phase, progress and generation without accepting malformed payloads", () => {
  const value = { type: "codepuppy.document.runtime.changed", sidecarGeneration: 2, sequence: 3, state: { phase: "preparing", stage: "download", received: 30, total: 100 } }
  expect(parseDocumentRuntimeMessage(value)).toEqual(value)
  for (const changed of [{ sidecarGeneration: -1 }, { sequence: 0.5 }, { state: { phase: "ready" } }, { state: { phase: "preparing", stage: "download", received: -1 } }]) expect(parseDocumentRuntimeMessage({ ...value, ...changed })).toBeUndefined()
})

test("native source sync round-trips and drops malformed shapes", async () => {
  const { buildNativeFileSync, buildNativeFileSyncReply, parseNativeFileSync, parseNativeFileSyncReply, parseCodePuppySidecarInbound } = await import("../../../ext/host/main/codepuppy-sidecar-messages")
  const source = { file: "/p/.opencode/plugins/x.js", kind: "plugin" as const, entry: "x.js", target: "/p/.opencode/plugins/x.js", active: true }
  const sync = buildNativeFileSync({ id: 3, directory: "/p", sources: [source] })
  expect(sync).toEqual({ type: "codepuppy.package.source", operation: "sync", id: 3, directory: "/p", sources: [source] })
  expect(parseCodePuppySidecarInbound(JSON.parse(JSON.stringify(sync)))).toEqual(sync)
  expect(parseNativeFileSync({ ...sync, sources: [{ ...source, active: "yes" }] })).toBeUndefined()
  expect(parseNativeFileSync({ ...sync, sources: [{ ...source, kind: "hook" }] })).toBeUndefined()
  expect(parseNativeFileSync({ ...sync, operation: "add" })).toBeUndefined()
  expect(parseNativeFileSync({ ...sync, extra: 1 })).toBeUndefined()
  const state = { file: source.file, kind: source.kind, entry: source.entry, target: source.target, desiredState: "disabled" as const, removed: false }
  const reply = buildNativeFileSyncReply(3, { states: [state] })
  expect(reply).toEqual({ id: 3, ok: true, states: [state] })
  expect(parseNativeFileSyncReply(JSON.parse(JSON.stringify(reply)))).toEqual(reply)
  expect(parseNativeFileSyncReply(buildNativeFileSyncReply(3, { code: "write-failed", message: "no" }))).toEqual({ id: 3, ok: false, code: "write-failed", message: "no" })
  expect(parseNativeFileSyncReply({ id: 3, ok: true, states: [{ ...state, removed: "no" }] })).toBeUndefined()
  expect(parseNativeFileSyncReply({ id: 3, ok: false, code: "boom", message: "x" })).toBeUndefined()
})

// Fast layer, #1994: the snapshot notice carries a revision and nothing else; the sidecar derives the file from its own root.
test("runtime snapshot notice accepts only a type and a non-negative integer revision", async () => {
  const { parseRuntimeSnapshotChanged } = await import("../../../ext/host/main/codepuppy-sidecar-messages")
  expect(parseRuntimeSnapshotChanged({ type: "codepuppy.runtime-snapshot.changed", revision: 0 })).toEqual({ type: "codepuppy.runtime-snapshot.changed", revision: 0 })
  expect(parseRuntimeSnapshotChanged({ type: "codepuppy.runtime-snapshot.changed", revision: 42 })).toEqual({ type: "codepuppy.runtime-snapshot.changed", revision: 42 })
  for (const bad of [null, "x", { type: "codepuppy.runtime-snapshot.changed" }, { type: "codepuppy.runtime-snapshot.changed", revision: -1 }, { type: "codepuppy.runtime-snapshot.changed", revision: 1.5 }, { type: "codepuppy.runtime-snapshot.changed", revision: "1" },
    { type: "codepuppy.runtime-snapshot.changed", revision: 1, path: "/elsewhere/runtime-snapshot.json" }, { type: "codepuppy.runtime-snapshot.change", revision: 1 }])
    expect(parseRuntimeSnapshotChanged(bad)).toBeUndefined()
})

// #1994 AC-01:agent 读状态、诊断与安装主题的三条消息;坏形状整条作废。
test("#1994 hub status / diagnostics / install-subject round-trip; malformed shapes are discarded", async () => {
  const m = await import("../../../ext/host/main/codepuppy-sidecar-messages")
  expect(m.parseCodePuppySidecarInbound(m.buildHubStatusRequest({ id: 1, directory: "/w", packageId: "package:github", kind: "mcp" }))).toEqual({ type: "codepuppy.hub.status.request", id: 1, directory: "/w", packageId: "package:github", kind: "mcp" })
  expect(m.parseCodePuppySidecarInbound({ type: "codepuppy.hub.status.request", id: 1, directory: "/w", extra: 1 })).toBeUndefined()
  expect(m.parseCodePuppySidecarInbound(m.buildHubInstallSubjectRequest(2, "package:github"))).toEqual({ type: "codepuppy.hub.install-subject.request", id: 2, ref: "package:github" })
  const item = { packageId: "package:github", scopeKey: "", state: "needs_auth", actions: ["authorize"], operation: "idle", observation: "current" as const }
  expect(m.parseHubStatusReply(m.buildHubStatusReply(1, { items: [item] }))).toEqual({ type: "codepuppy.hub.status.reply", id: 1, items: [item] })
  expect(m.parseHubStatusReply({ type: "codepuppy.hub.status.reply", id: 1, items: [{ ...item, observation: "maybe" }] })).toBeUndefined()
  const subject = m.buildHubInstallSubjectReply(2, { ok: true, subject: { name: "GitHub", source: "catalog" }, referenceDigest: "sha256:" + "a".repeat(64) })
  expect(m.parseHubInstallSubjectReply(subject)).toEqual(subject)
  expect(m.parseHubInstallSubjectReply({ ...subject, subject: { name: "GitHub", source: "anywhere" } })).toBeUndefined()
  expect(m.parseHubInstallSubjectReply(m.buildHubInstallSubjectReply(2, { ok: false, code: "unknown_entry" }))).toMatchObject({ ok: false, code: "unknown_entry" })
})

// #2000:审批卡的种类、「内容」「需要」随安装主题过界;任何一项形状不对 ⇒ 整条作废(卡上说「来源待核实」,不写半份)。
test("#2000 install-subject reply carries kind, contents and needs across the boundary; a malformed one is discarded", async () => {
  const m = await import("../../../ext/host/main/codepuppy-sidecar-messages")
  const subject = { name: "Supabase", source: "catalog" as const, kind: "mcp" as const, contents: { connectors: 1, tools: 12 }, needs: ["sign-in" as const] }
  const reply = m.buildHubInstallSubjectReply(3, { ok: true, subject, referenceDigest: "sha256:" + "a".repeat(64) })
  expect(m.parseHubInstallSubjectReply(JSON.parse(JSON.stringify(reply)))).toEqual({ type: "codepuppy.hub.install-subject.reply", id: 3, ok: true, subject, referenceDigest: "sha256:" + "a".repeat(64) })
  for (const bad of [{ kind: "theme" }, { contents: { connectors: -1 } }, { contents: { widgets: 2 } }, { contents: { tools: 1.5 } }, { needs: ["payment"] }, { needs: "sign-in" }, { publisher: "acme" }])
    expect([bad, m.parseHubInstallSubjectReply({ ...reply, subject: { ...subject, ...bad } })]).toEqual([bad, undefined])
  // 出品方随主题过界(卡上「来源」写它)。
  const published = m.buildHubInstallSubjectReply(4, { ok: true, subject: { ...subject, publisher: "official" }, referenceDigest: "sha256:" + "a".repeat(64) })
  expect(m.parseHubInstallSubjectReply(JSON.parse(JSON.stringify(published)))).toMatchObject({ ok: true, subject: { publisher: "official" } })
})

test("#1994 the diagnostics ring takes only the closed secret-mask fields from the ext's stderr line", async () => {
  const { secretMaskDiagnosticsIn } = await import("../../../ext/host/main/codepuppy-sidecar-messages")
  const line = (record: Record<string, unknown>) => "[@codepuppy/ext] " + JSON.stringify(record)
  const good = { event: "secret-mask.failed", phase: "read", errorCode: "EIO", sourceKind: "shell-capture", outcome: "call-hidden", tool: "shell" }
  expect(secretMaskDiagnosticsIn("noise\n" + line(good), 5)).toEqual([{ at: 5, ...good } as never])
  // 多出来的键、带空格的长文本、别的事件:一律丢弃,原文与路径进不了诊断环。
  expect(secretMaskDiagnosticsIn(line({ ...good, message: "sk-live-123" }), 5)).toEqual([])
  expect(secretMaskDiagnosticsIn(line({ ...good, errorCode: "/Users/me/.env not readable" }), 5)).toEqual([])
  expect(secretMaskDiagnosticsIn(line({ ...good, event: "other" }), 5)).toEqual([])
})

// The golden vectors of the pipe between the native desktop and the engine, at the engine's end. The desktop runs the same
// list in `codepuppy-desktop/tests/contracts/wire_golden/mod.rs`, and G3 checks that it stays whole.
const GENERATION = 2
function bytesOf(frame: FrameInput) {
  if ("raw" in frame) return Buffer.from(frame.raw, "hex")
  const payload = "text" in frame ? Buffer.from(frame.text, "utf8") : Buffer.from(frame.hex, "hex")
  const header = Buffer.alloc(5)
  header.writeUInt8(frame.kind, 0)
  header.writeUInt32BE(payload.length, 1)
  return Buffer.concat([header, payload])
}

/** What the engine's end of the pipe makes of `frames`: the real bridge in a real process, with an entry that says what reached it. */
function received(entry: string, frames: FrameInput[]) {
  const start: FrameInput = { kind: 1, text: JSON.stringify({ v: 1, generation: GENERATION, requestId: 1, kind: "start", type: "start" }) }
  const bridge = readFileSync(join(import.meta.dir, "../../../../codepuppy-desktop/crates/codepuppy-engine/assets/pipe-parent-port.mjs"), "utf8")
  const run = spawnSync("node", ["--eval", bridge, "--", entry], { input: Buffer.concat([start, ...frames].map(one => (Buffer.isBuffer(one) ? one : bytesOf(one)))), timeout: 120_000 })
  const sent: Array<{ kind: number; payload: Buffer }> = []
  for (let at = 0; at < run.stdout.length; ) {
    const end = at + 5 + run.stdout.readUInt32BE(at + 1)
    sent.push({ kind: run.stdout[at]!, payload: run.stdout.subarray(at + 5, end) })
    at = end
  }
  const fatal = sent.filter(frame => frame.kind === 1).map(frame => JSON.parse(frame.payload.toString("utf8")))
  if (run.status !== 0) {
    expect(fatal).toMatchObject([{ kind: "fatal-startup-error", code: "pipe-protocol" }])
    return "refused"
  }
  expect(fatal).toEqual([])
  const reached = run.stderr.toString("utf8").split("\n").filter(Boolean).map(line => JSON.parse(line))
  expect(reached.filter(message => message.type === "start" || message.type === "stop")).toHaveLength(2)
  if (reached.some(message => message.note === "frame")) return "delivered"
  const onChannel = (kind: number) => sent.filter(frame => frame.kind === kind && frame.payload.readUInt32BE(4) === 1)
  // A duplicate ends the stream as a protocol error; the first one was granted its credit.
  if (onChannel(5).some(frame => frame.payload[8] === 3)) return "closed"
  return onChannel(4).length ? "opened" : "nothing"
}

test("golden vectors: the engine end of the pipe takes, ignores and refuses the same frames as the desktop", () => {
  const scratch = mkdtempSync(join(tmpdir(), "wire-golden-"))
  try {
    const entry = join(scratch, "entry.mjs")
    writeFileSync(entry, 'process.parentPort.on("message", ({ data }) => console.error(JSON.stringify(data)))\n')
    for (const one of goldenVectors.frames as FrameCase[]) {
      // A frame that is not whole and one of another generation look the same from here: nothing happens.
      const expected = one.outcome === "ignored" || one.outcome === "incomplete" ? "nothing" : one.outcome
      expect(received(entry, one.frames), one.case).toBe(expected)
    }
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
})

// R2: the header alone routes and fences a control message, so one that is not whole ends the process instead of being
// guessed at. Rust reads the same header in `ControlEnvelopeHeader::parse`.
test("a control message whose envelope header is malformed is refused as a pipe-protocol error, never delivered or ignored", () => {
  const scratch = mkdtempSync(join(tmpdir(), "wire-header-"))
  try {
    const entry = join(scratch, "entry.mjs")
    writeFileSync(entry, 'process.parentPort.on("message", ({ data }) => console.error(JSON.stringify(data)))\n')
    const whole = { v: 1, generation: GENERATION, requestId: 3, kind: "note", type: "note", note: "frame" }
    const text = (changed: Record<string, unknown>): FrameInput => ({ kind: 1, text: JSON.stringify({ ...whole, ...changed }) })
    expect(received(entry, [text({})]), "the whole header").toBe("delivered")
    expect(received(entry, [text({ requestId: 0 })]), "request 0 is a request id").toBe("delivered")
    expect(received(entry, [text({ generation: 0xffffffff })]), "the last generation is another one, not a malformed one").toBe("nothing")
    const malformed: Record<string, FrameInput> = {
      "version missing": text({ v: undefined }),
      "version of another protocol": text({ v: 2 }),
      "version as text": text({ v: "1" }),
      "generation missing": text({ generation: undefined }),
      "generation 0": text({ generation: 0 }),
      "generation negative": text({ generation: -1 }),
      "generation fractional": text({ generation: 2.5 }),
      "generation as text": text({ generation: "2" }),
      "generation null": text({ generation: null }),
      "generation beyond 32 bits": text({ generation: 2 ** 32 }),
      "requestId missing": text({ requestId: undefined }),
      "requestId negative": text({ requestId: -1 }),
      "requestId fractional": text({ requestId: 0.5 }),
      "requestId as text": text({ requestId: "3" }),
      "requestId null": text({ requestId: null }),
      "requestId beyond what JSON numbers keep apart": text({ requestId: 2 ** 53 }),
      "kind missing": text({ kind: undefined }),
      "kind empty": text({ kind: "" }),
      "kind a number": text({ kind: 7 }),
      "kind a list": text({ kind: ["note"] }),
      "kind with a control character": text({ kind: "note\n" }),
      "kind longer than 128": text({ kind: "k".repeat(129) }),
      "null instead of an object": { kind: 1, text: "null" },
      "a list instead of an object": { kind: 1, text: JSON.stringify([1, GENERATION, 3, "note"]) },
      "an empty list": { kind: 1, text: "[]" },
      "a number instead of an object": { kind: 1, text: "1" },
      "text instead of an object": { kind: 1, text: '"note"' },
      "a truth value instead of an object": { kind: 1, text: "true" },
    }
    const outcome = (frame: FrameInput) => {
      try {
        return received(entry, [frame])
      } catch {
        return "crashed without saying why"
      }
    }
    const outcomes = Object.fromEntries(Object.entries(malformed).map(([name, frame]) => [name, outcome(frame)]))
    expect(outcomes).toEqual(Object.fromEntries(Object.keys(malformed).map(name => [name, "refused"])))
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
}, 60_000)

// R2 again, on the bytes themselves: what `JSON.parse` would repair, overwrite or round away before anybody looks at it.
// `ControlEnvelopeHeader::parse` refuses each of these on the desktop's side.
test("a control message whose bytes or header lexemes are not strict is refused before it is parsed", () => {
  const scratch = mkdtempSync(join(tmpdir(), "wire-lexemes-"))
  try {
    const entry = join(scratch, "entry.mjs")
    writeFileSync(entry, 'process.parentPort.on("message", ({ data }) => console.error(JSON.stringify(data)))\n')
    const raw = (text: string): FrameInput => ({ kind: 1, text })
    const header = (changed: Partial<Record<"v" | "generation" | "requestId" | "kind", string>>) => {
      const whole = { v: "1", generation: String(GENERATION), requestId: "3", kind: '"note"', ...changed }
      return raw(`{"v":${whole.v},"generation":${whole.generation},"requestId":${whole.requestId},"kind":${whole.kind},"type":"note","note":"frame"}`)
    }
    const twice = (member: string) => raw(`{"v":1,"generation":${GENERATION},"requestId":3,"kind":"note",${member},"type":"note","note":"frame"}`)
    const body = Buffer.from(`{"v":1,"generation":${GENERATION},"requestId":3,"kind":"note","type":"note","note":"frame","text":"?"}`)
    const invalid = (bytes: number[]) => {
      const at = body.lastIndexOf("?")
      return { kind: 1, hex: Buffer.concat([body.subarray(0, at), Buffer.from(bytes), body.subarray(at + 1)]).toString("hex") } as FrameInput
    }

    // What only looks like a second or an odd header member is the message's own.
    const delivered: Record<string, FrameInput> = {
      "the whole header": header({}),
      "spaces between the tokens": raw(` {\n "v" : 1 , "generation":\t${GENERATION}, "requestId" : 3 ,"kind":"note","type":"note","note":"frame" } `),
      "header names inside the body": raw(`{"v":1,"generation":${GENERATION},"requestId":3,"kind":"note","type":"note","note":"frame","inner":{"v":2,"v":1.5,"requestId":[1.0,{"kind":7}]},"list":["kind",{"generation":1e0}]}`),
      "quotes, brackets and escapes inside a string": raw(`{"text":"\\"requestId\\":1.0,{[\\\\","v":1,"generation":${GENERATION},"requestId":3,"kind":"note","type":"note","note":"frame"}`),
      "numbers of the body as they like": raw(`{"v":1,"generation":${GENERATION},"requestId":3,"kind":"note","type":"note","note":"frame","ratio":-1.5e3}`),
      "text beyond ASCII": raw(`{"v":1,"generation":${GENERATION},"requestId":3,"kind":"note","type":"note","note":"frame","text":"你好 🐶"}`),
    }
    const refused: Record<string, FrameInput> = {
      "a byte that starts nothing": invalid([0xff]),
      "a sequence cut short": invalid([0xe4, 0xbd]),
      "an overlong encoding": invalid([0xc0, 0xaf]),
      "half a surrogate pair": invalid([0xed, 0xa0, 0x80]),
      "a byte order mark": { kind: 1, hex: Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), body]).toString("hex") },
      "two of v": twice('"v":1'),
      "two of generation": twice(`"generation":${GENERATION}`),
      "two of requestId": twice('"requestId":3'),
      "two of kind": twice('"kind":"note"'),
      "a second requestId that corrects the first": raw(`{"v":1,"generation":${GENERATION},"requestId":"bad","requestId":1,"kind":"note","type":"note","note":"frame"}`),
      "a second requestId spelled with an escape": twice('"request\\u0049d":3'),
      "v as 1.0": header({ v: "1.0" }),
      "v as 1e0": header({ v: "1e0" }),
      "generation as 2.0": header({ generation: "2.0" }),
      "generation as 2e0": header({ generation: "2e0" }),
      "requestId as 1.0": header({ requestId: "1.0" }),
      "requestId as 1e0": header({ requestId: "1e0" }),
      "requestId as 1E+0": header({ requestId: "1E+0" }),
      "requestId as -0": header({ requestId: "-0" }),
      "requestId as +1": header({ requestId: "+1" }),
      "requestId as 01": header({ requestId: "01" }),
      "nothing after the object may follow": raw(`{"v":1,"generation":${GENERATION},"requestId":3,"kind":"note","type":"note","note":"frame"}{}`),
      "an object that does not end": raw(`{"v":1,"generation":${GENERATION},"requestId":3,"kind":"note"`),
      "a string that does not end": raw(`{"v":1,"generation":${GENERATION},"requestId":3,"kind":"note`),
    }
    const outcome = (frame: FrameInput) => {
      try {
        return received(entry, [frame])
      } catch {
        return "crashed without saying why"
      }
    }
    const outcomes = (frames: Record<string, FrameInput>) => Object.fromEntries(Object.entries(frames).map(([name, frame]) => [name, outcome(frame)]))
    const all = (frames: Record<string, FrameInput>, said: string) => Object.fromEntries(Object.keys(frames).map(name => [name, said]))
    expect(outcomes(delivered)).toEqual(all(delivered, "delivered"))
    expect(outcomes(refused)).toEqual(all(refused, "refused"))
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
}, 60_000)

test("the first control message sets the generation only with a whole header", () => {
  const bridge = readFileSync(join(import.meta.dir, "../../../../codepuppy-desktop/crates/codepuppy-engine/assets/pipe-parent-port.mjs"), "utf8")
  const secret = "sk-first-message"
  const sent = (frame: FrameInput) => {
    const run = spawnSync("node", ["--eval", bridge, "--", "/nowhere/entry.mjs"], { input: bytesOf(frame), timeout: 120_000 })
    expect(run.stdout.toString("utf8") + run.stderr.toString("utf8")).not.toContain(secret)
    return { status: run.status, said: JSON.parse(run.stdout.subarray(5, 5 + run.stdout.readUInt32BE(1)).toString("utf8")) }
  }
  const first = (changed: Record<string, unknown>) =>
    sent({ kind: 1, text: JSON.stringify({ v: 1, generation: GENERATION, requestId: 1, kind: "start", type: "start", password: secret, ...changed }) })
  const refused = { status: 1, said: { v: 1, kind: "fatal-startup-error", code: "pipe-protocol" } }
  for (const changed of [{ generation: undefined }, { generation: "2" }, { generation: 0 }, { requestId: -1 }, { kind: 5 }])
    expect(first(changed), JSON.stringify(changed)).toMatchObject(refused)
  // The start message itself, in the bytes it came in.
  const start = (header: string) => Buffer.from(`{${header},"kind":"start","type":"start","password":"sk-first-message"}`)
  const cut = Buffer.concat([Buffer.from('{"v":1,"generation":1,"requestId":1,"kind":"start","password":"sk-first-message'), Buffer.from([0xff]), Buffer.from('"}')])
  const starts = { duplicate: start('"v":1,"generation":1,"requestId":"bad","requestId":1'), fraction: start('"v":1,"generation":1,"requestId":1.0'), bytes: cut }
  for (const [name, payload] of Object.entries(starts)) expect(sent({ kind: 1, hex: payload.toString("hex") }), name).toMatchObject(refused)
}, 120_000)
