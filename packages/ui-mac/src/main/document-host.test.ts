import { afterEach, describe, expect, test, spyOn } from "bun:test"
import { lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type {
  DocumentCaller,
  DocumentEnvironment,
  DocumentHost,
  RenderResult,
  DeferredDocumentCheck,
  DocumentRuntimeState,
} from "../../../util/src/codepuppy-document"
import { SessionNotFoundError } from "../../../protocol/src/errors"
import { createDocumentRenderer } from "../../../ext/src/document-render"
import { subscribeDocumentChecks } from "../../../ext/src/document-check"
import { createDocumentRuntime } from "./document-runtime"
import { createDocumentChecks } from "../../../ext/host/main/document-checks"
import { SessionMessage } from "../../../schema/src/session-message"
import { createDocumentHost } from "./document-host"
import { e9EngineWrites } from "../../test-component/e9-engine-writes.fixture"
import { createDocumentMainBridge } from "./document-host-bridge"
import { createDocumentHostBridge } from "../../../ext/src/document-host-bridge"
import { createHubBridge, type HubPort } from "../../../ext/src/hub-bridge"
import { engineAuthorization } from "../../../ext/host/main/engine-authorization"

const roots: string[] = []
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})
function fixture() {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "document-host-")))
  roots.push(root)
  const caller = { location: { directory: root }, sessionID: "ses_document" } as DocumentCaller
  const resources = {
    python: process.execPath,
    node: process.execPath,
    nodeModules: root,
    skills: root,
    templates: root,
    fonts: root,
  }
  const runtime = {
    subscribe: () => () => {},
    query: () => ({ phase: "preparing", stage: "download" }),
    subscribeRuntimeVerify: () => async () => {},
    pythonEnvironment: async () => ({ CODEPUPPY_DOCUMENT_HOST: join(root, "host.json") }),
  } as never
  return { root, caller, resources, runtime }
}
// One real engine page of projected user messages (plan.md r6 one-time evidence, route-after-compaction.json): a staged
// attachment part keeps its name and the base64 data of its StagedAttachmentMeta.
const CAPTURED_ATTACHMENT = {
  data: "eyJ2IjoxLCJuYW1lIjoi5YWs5Y+45qih5p2/LnBwdHgiLCJtaW1lIjoiYXBwbGljYXRpb24vdm5kLm9wZW54bWxmb3JtYXRzLW9mZmljZWRvY3VtZW50LnByZXNlbnRhdGlvbm1sLnByZXNlbnRhdGlvbiIsInNpemUiOjMzMjc5LCJwYXRoIjoiYXR0YWNobWVudHMvMGE2ZDJiOGUtNmYwZS00YTUyLTlhMGMtNWM3ZDhjMWYyZTNhL+WFrOWPuOaooeadvy5wcHR4IiwicmVhZGVyIjoicG93ZXJwb2ludCJ9",
  mime: "text/plain",
  source: { type: "inline" },
  name: "codepuppy-attachment.json",
}
function sessionMessagesRoute(pages: Record<string, { data: unknown[]; cursor: { previous: string | null; next: string | null } }>, status = 200) {
  const seen: { url: URL; authorization: string | null; directory: string | null }[] = []
  const server = Bun.serve({
    hostname: "127.0.0.1",
    port: 0,
    fetch(request) {
      const url = new URL(request.url)
      seen.push({ url, authorization: request.headers.get("authorization"), directory: request.headers.get("x-opencode-directory") })
      if (status !== 200) return new Response("unavailable", { status })
      return Response.json(pages[url.searchParams.get("cursor") ?? "first"] ?? { data: [], cursor: { previous: null, next: null } })
    },
  })
  return { url: `http://127.0.0.1:${server.port}`, seen, stop: () => server.stop(true) }
}
describe("document host", () => {
  test("userFiles reads every page of the session's user messages and returns only staged attachments and the latest naming message", async () => {
    const f = fixture()
    const word = Buffer.from(JSON.stringify({ v: 1, name: "要求.docx", mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document", size: 12, path: "attachments/1b7e3c9f-0d1a-4b2c-8e3f-6a5b4c3d2e1f/要求.docx", reader: "word" })).toString("base64")
    const route = sessionMessagesRoute({
      first: { data: [
        { id: "msg_2229b30ea001RSZ3sHRfP9uM2M", time: { created: 1795876925699 }, text: "按这份模板做汇报，另参考 docs/company.pptx", files: [CAPTURED_ATTACHMENT], type: "user" },
        { id: "msg_2229b3139001iBHFaEs2mGbaai", time: { created: 1795876925755 }, text: "继续", type: "user" },
      ], cursor: { previous: "p1", next: "c1" } },
      c1: { data: [
        { id: "msg_2229b4000001aaaaaaaaaaaaaa", time: { created: 1795876925800 }, text: "还是用 docs/company.pptx。", files: [{ ...CAPTURED_ATTACHMENT, data: word }, { data: "bm90IGpzb24=", mime: "text/plain", source: { type: "inline" }, name: "codepuppy-attachment.json" }], type: "user" },
      ], cursor: { previous: "p2", next: "c2" } },
    })
    try {
      const value = createDocumentHost({
        authorize: () => {},
        resources: async () => f.resources,
        runtime: f.runtime,
        chromium: async () => { throw Error("not an HTML case") },
        writes: () => true, documentRuntimeRoot: join(f.root, "runtime"),
        engine: async () => ({ url: route.url, username: "opencode", password: "engine-secret" }),
      })
      const templatePath = join(f.root, "docs/company.pptx")
      expect(await value.host.userFiles({ caller: f.caller, templatePath })).toEqual([
        { via: "attachment", messageID: "msg_2229b30ea001RSZ3sHRfP9uM2M", path: join(f.root, ".codepuppy/attachments/0a6d2b8e-6f0e-4a52-9a0c-5c7d8c1f2e3a/公司模板.pptx"), size: 33279, reader: "powerpoint" },
        { via: "attachment", messageID: "msg_2229b4000001aaaaaaaaaaaaaa", path: join(f.root, ".codepuppy/attachments/1b7e3c9f-0d1a-4b2c-8e3f-6a5b4c3d2e1f/要求.docx"), size: 12, reader: "word" },
        { via: "message-path", messageID: "msg_2229b4000001aaaaaaaaaaaaaa", path: templatePath },
      ])
      // The first page asks oldest first; later pages carry only the previous cursor (the route refuses cursor with order).
      expect(route.seen.map(({ url }) => Object.fromEntries(url.searchParams))).toEqual([
        { type: "user", limit: "200", order: "asc" },
        { type: "user", limit: "200", cursor: "c1" },
        { type: "user", limit: "200", cursor: "c2" },
      ])
      expect(route.seen.every(({ url, authorization, directory }) => url.pathname === "/api/session/ses_document/message" && authorization === engineAuthorization("engine-secret") && directory === encodeURIComponent(f.root))).toBe(true)
      // A path is named only as a whole path: company.pptx at the root is not the docs/company.pptx the user wrote.
      expect(await value.host.userFiles({ caller: f.caller, templatePath: join(f.root, "company.pptx") })).toHaveLength(2)
      expect(await value.host.userFiles({ caller: f.caller })).toHaveLength(2)
    } finally {
      route.stop()
    }
  })
  test.each([
    ["按 新模板.pptx 做", "模板.pptx", false],
    ["按 新模板.pptx 做", "新模板.pptx", true],
    ["按「模板.pptx」做", "模板.pptx", true],
    ["参考 docs/模板.pptx，其余照旧", "模板.pptx", false],
  ] as const)("userFiles: %p names %p only as a whole path: %p", async (text, name, named) => {
    const f = fixture()
    const route = sessionMessagesRoute({ first: { data: [{ id: "msg_2229b30ea001RSZ3sHRfP9uM2M", time: { created: 1795876925699 }, text, type: "user" }], cursor: { previous: null, next: null } } })
    try {
      const value = createDocumentHost({ authorize: () => {}, resources: async () => f.resources, runtime: f.runtime, chromium: async () => { throw Error("not an HTML case") }, writes: () => true, documentRuntimeRoot: join(f.root, "runtime"), engine: async () => ({ url: route.url, username: "opencode", password: "engine-secret" }) })
      const templatePath = join(f.root, name)
      expect(await value.host.userFiles({ caller: f.caller, templatePath })).toEqual(named ? [{ via: "message-path", messageID: "msg_2229b30ea001RSZ3sHRfP9uM2M", path: templatePath }] : [])
    } finally {
      route.stop()
    }
  })
  test.each([
    ["the route fails", 500, "HTTP 500"],
    ["the page is not the route's shape", 200, "unexpected shape"],
  ] as const)("userFiles rejects when %s", async (_, status, reason) => {
    const f = fixture()
    const route = sessionMessagesRoute({ first: { data: "not a list", cursor: { previous: null, next: null } } as never }, status)
    try {
      const value = createDocumentHost({ authorize: () => {}, resources: async () => f.resources, runtime: f.runtime, chromium: async () => { throw Error("not an HTML case") }, writes: () => true, documentRuntimeRoot: join(f.root, "runtime"), engine: async () => ({ url: route.url, username: "opencode", password: "engine-secret" }) })
      await expect(value.host.userFiles({ caller: f.caller })).rejects.toThrow(reason)
    } finally {
      route.stop()
    }
  })
  test("environment establishes the real private workspace and ignores generation preparation latency", async () => {
    const f = fixture()
    const value = createDocumentHost({
      authorize: (caller) => {
        if (caller.location.directory !== f.root) throw Error("workspace not authorized")
      },
      resources: async () => f.resources,
      runtime: f.runtime,
      chromium: async () => {
        throw Error("should not create a carrier")
      },
      writes: () => true, documentRuntimeRoot: join(f.root, "runtime"),
    })
    await expect(
      value.host.environment({ ...f.caller, location: { directory: join(f.root, "unauthorized") } }),
    ).rejects.toThrow("workspace not authorized")
    const environment = await value.host.environment(f.caller)
    expect(environment.workRoot).toBe(join(f.root, ".document-output"))
    expect(readFileSync(join(environment.workRoot, ".gitignore"), "utf8")).toBe("*\n")
    expect(environment.renderState).toEqual({ phase: "preparing", stage: "download" })
    await expect(
      value.host.chromiumRender({
        caller: { ...f.caller, sessionID: "ses_other" as DocumentCaller["sessionID"] },
        checkId: "check",
        revision: 0,
        request: { kind: "html", path: join(f.root, "page.html") },
        sourceSha256: "a".repeat(64),
      }),
    ).rejects.toThrow("caller")
  })
  // #1804 D19: a .gitignore left as a symlink to a protected file is replaced by a new file, never followed into its target.
  test("environment replaces a .gitignore symlink to a protected file and leaves the protected file unchanged (real E9 profile)", async () => {
    const f = fixture()
    const e = e9EngineWrites(f.root)
    roots.push(e.aux)
    mkdirSync(e.protectedDir)
    const protectedFile = join(e.protectedDir, "opencode.json")
    writeFileSync(protectedFile, '{"plugin":["keep"]}')
    mkdirSync(join(f.root, ".document-output"))
    symlinkSync(protectedFile, join(f.root, ".document-output", ".gitignore"))
    const value = createDocumentHost({
      authorize: () => {},
      resources: async () => f.resources,
      runtime: f.runtime,
      chromium: async () => {
        throw Error("should not create a carrier")
      },
      writes: e.writes, documentRuntimeRoot: join(f.root, "runtime"),
    })
    const environment = await value.host.environment(f.caller)
    expect(readFileSync(protectedFile, "utf8")).toBe('{"plugin":["keep"]}')
    expect(lstatSync(join(environment.workRoot, ".gitignore")).isSymbolicLink()).toBe(false)
    expect(readFileSync(join(environment.workRoot, ".gitignore"), "utf8")).toBe("*\n")
  })
  // #1804 R4 (D19): check records are created one level at a time; a link left at .document-output or <id> is refused, never followed.
  test("check records refuse a .document-output or check directory left as a link outside the workspace and create nothing there", async () => {
    const f = fixture()
    const outside = realpathSync(mkdtempSync(join(tmpdir(), "document-records-outside-")))
    roots.push(outside)
    const value = createDocumentHost({
      authorize: () => {},
      resources: async () => f.resources,
      runtime: f.runtime,
      chromium: async () => {
        throw Error("should not create a carrier")
      },
      writes: () => true, documentRuntimeRoot: join(f.root, "runtime"),
    })
    const { workRoot } = await value.host.environment(f.caller)
    const render = (checkId: string) =>
      value.host.chromiumRender({ caller: f.caller, checkId, revision: 0, request: { kind: "html", path: join(f.root, "page.html") }, sourceSha256: "a".repeat(64) })
    symlinkSync(outside, join(workRoot, "linked"))
    await expect(render("linked")).rejects.toThrow("document record escaped its workspace")
    rmSync(workRoot, { recursive: true })
    symlinkSync(outside, workRoot)
    await expect(render("fresh")).rejects.toThrow("document record escaped its workspace")
    expect(readdirSync(outside)).toEqual([])
  })
  test("check storage refuses a runtime root left as a link and creates nothing at its target", () => {
    const f = fixture()
    const outside = realpathSync(mkdtempSync(join(tmpdir(), "document-checks-outside-")))
    roots.push(outside)
    symlinkSync(outside, join(f.root, "runtime"))
    expect(() =>
      createDocumentHost({
        authorize: () => {},
        resources: async () => f.resources,
        runtime: f.runtime,
        chromium: async () => {
          throw Error("should not create a carrier")
        },
        writes: () => true, documentRuntimeRoot: join(f.root, "runtime"),
      }),
    ).toThrow("document check storage escaped its runtime")
    expect(readdirSync(outside)).toEqual([])
  })
  test("existing ID bridge validates generation, dispatches environment and cancels only the active Chromium request", async () => {
    const f = fixture()
    let cancelled = 0
    let begun!: () => void
    const started = new Promise<void>((resolve) => {
      begun = resolve
    })
    const pending = new Map<unknown, (value: RenderResult) => void>()
    const mainHost: DocumentHost = {
      pythonEnvironment: async () => ({ CODEPUPPY_DOCUMENT_HOST: join(f.root, "host.json") }),
      environment: async () => ({
        ...f.resources,
        workRoot: f.root, pythonEnvironment: { CODEPUPPY_DOCUMENT_HOST: join(f.root, "host.json") },
        renderState: { phase: "preparing", stage: "verify" },
      }),
      chromiumRender: async (request) => {
        begun()
        return new Promise((resolve) => pending.set(request, resolve))
      },
      defer: async () => {},
      recordCheck: async () => {},
      subscribeReady: () => () => {},
      subscribeRuntimeVerify: () => async () => {},
      userFiles: async (input) => [{ via: "message-path", messageID: "msg_named" as never, path: input.templatePath! }],
    }
    const main = createDocumentMainBridge(
      mainHost,
      { subscribe: () => () => {}, subscribeRuntimeVerify: mainHost.subscribeRuntimeVerify, invalidatePythonEnvironment() {} },
      7,
      (request) => {
        cancelled++
        pending.get(request)?.({ status: "failed", code: "timeout", detail: "cancelled" })
      },
    )
    let listener!: (event: { data: unknown }) => void
    const port: HubPort = {
      on: (_event, fn) => {
        listener = fn
      },
      postMessage: (message) => {
        main.receive(message, (reply) => listener({ data: reply }))
      },
    }
    const hub = createHubBridge(port, { log: () => {} })
    const sidecar = createDocumentHostBridge(hub, 7)
    expect((await sidecar.host.environment(f.caller)).renderState).toEqual({ phase: "preparing", stage: "verify" })
    expect(await sidecar.host.userFiles({ caller: f.caller, templatePath: join(f.root, "company.pptx") })).toEqual([{ via: "message-path", messageID: "msg_named", path: join(f.root, "company.pptx") }])
    expect(
      main.receive(
        {
          type: "codepuppy.document.host.request",
          id: 9,
          sidecarGeneration: 6,
          request: { operation: "environment", caller: f.caller },
        },
        () => {
          throw Error("old generation must not reply")
        },
      ),
    ).toBe(false)
    const controller = new AbortController()
    const rendered = sidecar.chromium(
      {
        caller: f.caller,
        checkId: "check",
        revision: 0,
        request: { kind: "html", path: join(f.root, "page.html") },
        sourceSha256: "a".repeat(64),
      },
      controller.signal,
    )
    await started
    controller.abort()
    await expect(rendered).rejects.toThrow("cancelled")
    expect(cancelled).toBe(1)
    await main.dispose()
  })
})

async function until(check: () => boolean) {
  for (let attempt = 0; attempt < 6000; attempt++) {
    if (check()) return
    await Bun.sleep(5)
  }
  throw Error("document handoff did not settle")
}

async function pendingFixture() {
  const f = fixture()
  let state: DocumentRuntimeState = { phase: "preparing", stage: "download" }
  const listeners = new Set<(state: DocumentRuntimeState, sequence: number) => void>()
  const runtime = {
    query: () => state,
    pythonEnvironment: async () => ({ CODEPUPPY_DOCUMENT_HOST: join(f.root, "host.json") }),
    subscribeRuntimeVerify: () => async () => {},
    subscribe(listener: (state: DocumentRuntimeState, sequence: number) => void) { listeners.add(listener); listener(state, 1); return () => { listeners.delete(listener) } },
  }
  const options = { authorize: () => {}, resources: async () => f.resources, runtime: runtime as never, chromium: async (): Promise<RenderResult> => { throw Error("not an HTML case") }, writes: () => true, documentRuntimeRoot: join(f.root, "runtime") }
  const main = createDocumentHost(options)
  const source = join(import.meta.dir, "../../../ext/test-fixtures/document-assets/templates/chinese-report.docx")
  const target = join(f.root, "report.docx")
  const fs = await import("node:fs/promises")
  await fs.copyFile(source, target)
  const render = createDocumentRenderer({ host: main.host, chromium: main.host.chromiumRender, assets: join(import.meta.dir, "../../../ext/test-fixtures/document-assets"), documentRuntimeRoot: options.documentRuntimeRoot, renderScript: "unused", recalculateScript: "unused" })
  const result = await render(f.caller, { kind: "docx", path: target })
  if (result.status !== "pending") throw Error(JSON.stringify(result))
  const path = join(options.documentRuntimeRoot, "checks", result.checkId + ".json")
  const saved = () => JSON.parse(readFileSync(path, "utf8")) as DeferredDocumentCheck
  return { ...f, options, main, target, saved, result, ready() { state = { phase: "ready", executable: "/owned/soffice", version: "fixture" }; for (const listener of listeners) listener(state, 2) } }
}

test("pending handoff survives restart and reconnect, retries its exact ID, and never re-admits an acknowledged input", async () => {
  const f = await pendingFixture()
  const original = f.saved()
  expect(original.state).toBe("waiting-runtime")
  expect(original.notificationID).toMatch(/^msg_/)
  expect(f.result.artifact.artifactPath).toBe(f.target)
  f.main.dispose()
  f.ready()
  const restarted = createDocumentChecks({ root: f.options.documentRuntimeRoot, runtime: f.options.runtime })
  const seen: DeferredDocumentCheck[] = []
  let resolve!: (value: { status: "admitted"; checkId: string; notificationID: DeferredDocumentCheck["notificationID"] }) => void
  const disconnect = restarted.subscribeReady(f.caller.location, (check) => {
    seen.push(check)
    return new Promise((done) => { resolve = done })
  })
  await until(() => seen.length === 1)
  expect(f.saved().state).toBe("admitting")
  disconnect()
  restarted.subscribeReady(f.caller.location, async (check) => {
    seen.push(check)
    return { status: "admitted", checkId: check.id, notificationID: check.notificationID }
  })
  resolve({ status: "admitted", checkId: original.id, notificationID: SessionMessage.ID.create() })
  await until(() => f.saved().state === "admitted")
  expect(seen.map((check) => check.notificationID)).toEqual([original.notificationID, original.notificationID])
  restarted.dispose()
  const again = createDocumentChecks({ root: f.options.documentRuntimeRoot, runtime: f.options.runtime })
  let calls = 0
  again.subscribeReady(f.caller.location, async (check) => { calls++; return { status: "admitted", checkId: check.id, notificationID: check.notificationID } })
  expect(calls).toBe(0)
  again.dispose()
})

test("admission rejects the wrong receipt and completes a deleted Session without recreating it", async () => {
  const f = await pendingFixture()
  f.main.dispose()
  f.ready()
  const stored = createDocumentChecks({ root: f.options.documentRuntimeRoot, runtime: f.options.runtime })
  let calls = 0
  const stop = stored.subscribeReady(f.caller.location, async (check) => { calls++; return { status: "admitted", checkId: check.id, notificationID: SessionMessage.ID.create() } })
  await until(() => calls === 1)
  expect(f.saved().state).toBe("admitting")
  stop()
  stored.subscribeReady(f.caller.location, async (check) => ({ status: "session-missing", checkId: check.id }))
  await until(() => f.saved().state === "complete")
  stored.dispose()
})

test("Location synthetic uses the existing queue admission and exact retry payload, with current-file instructions", async () => {
  const f = await pendingFixture()
  f.main.dispose()
  f.ready()
  const stored = createDocumentChecks({ root: f.options.documentRuntimeRoot, runtime: f.options.runtime })
  const requests: unknown[] = []
  const context = { location: f.caller.location, session: { synthetic: async (input: Record<string, unknown>) => {
    requests.push(input)
    // Application-owned callback contract, matching SessionInbox.Synthetic's fields (no mock server wire format).
    return { id: input.id, sessionID: input.sessionID, type: "synthetic", delivery: input.delivery, payload: { text: input.text, metadata: input.metadata }, time: { created: 0 } }
  } } }
  const stop = subscribeDocumentChecks(context as never, { subscribeReady: stored.subscribeReady } as DocumentHost)
  await until(() => f.saved().state === "admitted")
  expect(requests).toHaveLength(1)
  expect(requests[0]).toMatchObject({ id: f.saved().notificationID, sessionID: f.caller.sessionID, delivery: "queue", resume: true, metadata: { checkId: f.saved().id, sourceSha256: f.saved().sourceSha256 } })
  expect((requests[0] as { text: string }).text).toContain("CURRENT file")
  expect((requests[0] as { text: string }).text).toContain(JSON.stringify(f.target))
  stop()
  stored.dispose()
})

test("missing file is reported to the original Session and kept as a completed local failure", async () => {
  const f = await pendingFixture()
  f.main.dispose()
  const fs = await import("node:fs/promises")
  await fs.unlink(f.target)
  f.ready()
  const stored = createDocumentChecks({ root: f.options.documentRuntimeRoot, runtime: f.options.runtime })
  stored.subscribeReady(f.caller.location, async (check) => ({ status: "admitted", checkId: check.id, notificationID: check.notificationID }))
  await until(() => f.saved().state === "complete")
  const failure = JSON.parse(readFileSync(join(f.options.documentRuntimeRoot, "checks", f.saved().id + ".missing"), "utf8"))
  expect(failure.sourcePath).toBe(f.target)
  expect(failure.reason).toContain("ENOENT")
  stored.dispose()
})

test("synthetic missing-session error and conflicting receipts use the frozen admission outcomes", async () => {
  const f = await pendingFixture()
  f.main.dispose()
  let listener!: Parameters<DocumentHost["subscribeReady"]>[1]
  const host = { subscribeReady: (_location: unknown, value: typeof listener) => { listener = value; return () => {} } } as DocumentHost
  subscribeDocumentChecks({ location: f.caller.location, session: { synthetic: async () => { throw new SessionNotFoundError({ sessionID: f.caller.sessionID, message: "gone" }) /* what the plugin adapter reports */ } } } as never, host)
  expect(await listener(f.saved())).toEqual({ status: "session-missing", checkId: f.saved().id })
  subscribeDocumentChecks({ location: f.caller.location, session: { synthetic: async () => ({ id: "wrong", sessionID: f.caller.sessionID }) } } as never, host)
  expect(await listener(f.saved())).toEqual({ status: "conflict", checkId: f.saved().id })
})

test("existing main bridge replays an unacknowledged ready check on attach and verifies generation and notification ID", async () => {
  const f = await pendingFixture()
  f.main.dispose()
  f.ready()
  const stored = createDocumentChecks({ root: f.options.documentRuntimeRoot, runtime: f.options.runtime })
  const bridge = createDocumentMainBridge({ ...f.main.host, ...stored }, { ...f.options.runtime as object, invalidatePythonEnvironment() {} } as never, 7, () => {})
  const first: unknown[] = []
  const detach = bridge.attach((message) => first.push(message))
  bridge.receive({ type: "codepuppy.document.host.request", id: 1, sidecarGeneration: 7, request: { operation: "ready-register", location: f.caller.location } }, (message) => first.push(message))
  await until(() => first.some((value) => (value as { type: string }).type === "codepuppy.document.check-ready"))
  detach()
  const second: unknown[] = []
  bridge.attach((message) => second.push(message))
  await until(() => second.some((value) => (value as { type: string }).type === "codepuppy.document.check-ready"))
  const check = (second.find((value) => (value as { type: string }).type === "codepuppy.document.check-ready") as { check: DeferredDocumentCheck }).check
  expect(check.notificationID).toBe(f.saved().notificationID)
  bridge.receive({ type: "codepuppy.document.check-admission", sidecarGeneration: 6, location: check.location, admission: { status: "admitted", checkId: check.id, notificationID: check.notificationID } }, () => {})
  bridge.receive({ type: "codepuppy.document.check-admission", sidecarGeneration: 7, location: check.location, admission: { status: "admitted", checkId: check.id, notificationID: SessionMessage.ID.create() } }, () => {})
  expect(f.saved().state).toBe("admitting")
  bridge.receive({ type: "codepuppy.document.check-admission", sidecarGeneration: 7, location: check.location, admission: { status: "admitted", checkId: check.id, notificationID: check.notificationID } }, () => {})
  await until(() => f.saved().state === "admitted")
  await bridge.dispose()
  stored.dispose()
})


test("restored pending checks start the real runtime on startup and Location subscription", async () => {
  const f = await pendingFixture(); f.main.dispose()
  const root = join(f.root, "document-runtime")
  const fs = await import("node:fs/promises")
  await fs.mkdir(join(root, "checks"), { recursive: true })
  await fs.copyFile(join(f.options.documentRuntimeRoot, "checks", f.saved().id + ".json"), join(root, "checks", f.saved().id + ".json"))
  const pin = { id: "libreoffice/darwin-arm64/fixture", family: "libreoffice", target: "darwin-arm64", version: "fixture", sha256: "a".repeat(64), bytes: 1, originUrl: "https://example.org/fixture.dmg", provenanceUrl: "https://example.org/source" } as const
  let acquired = 0
  const runtime = createDocumentRuntime({ manifest: { schemaVersion: 1, files: [pin] }, platform: "darwin-arm64", userData: f.root, assets: join(import.meta.dir, "../../../ext/test-fixtures/document-assets"), resources: join(import.meta.dir, "../../resources"), python: process.execPath, sidecarGeneration: 1, ensureFile: async () => { acquired++; return { result: { ok: true, path: "/controlled/fixture.dmg", via: "cache" } } }, classifyFailure: () => ({ kind: "unknown", detail: "fixture" }), extract: async ({ destination }) => { await fs.mkdir(join(destination, "LibreOffice/Contents/MacOS"), { recursive: true }); await fs.writeFile(join(destination, "LibreOffice/Contents/MacOS/soffice"), "fixture") } })
  runtime.subscribeRuntimeVerify(f.caller.location, async (task) => { const pdfPath = join(task.jobRoot, "control.pdf"); const bytes = await fs.readFile(join(import.meta.dir, "../../../ext/test-fixtures/document-runtime/control.pdf")); await fs.writeFile(pdfPath, bytes); return { ...task, status: "completed", version: pin.version, pdfPath, pdfSha256: (await import("../../../ext/host/shared/document-check-records")).documentSha256(bytes), pageCount: 1 } })
  const query = spyOn(runtime, "query")
  const host = createDocumentHost({ ...f.options, runtime, documentRuntimeRoot: root })
  try {
    expect(query.mock.calls.map((args) => args[0])).toContainEqual(f.caller.location)
    let admit!: () => void
    const admitted = new Promise<void>((resolve) => { admit = resolve })
    host.host.subscribeReady(f.caller.location, async (check) => { admit(); return { status: "admitted", checkId: check.id, notificationID: check.notificationID } })
    expect(query.mock.calls.length).toBeGreaterThan(1)
    await admitted
    expect(acquired).toBe(1)
  } finally { host.dispose(); await runtime.dispose(); query.mockRestore() }
})
