// DESIGN-computer-use §4.2 / §5:CuaDaemonHost。驱动换成 fixtures/cua-mcp/fake-cua-driver.ts(只管进程生命周期;工具结果来自
// wire-samples.json 记下的上游线上形状,见 PROVENANCE.txt)—— PR 测试不跑真驱动,真驱动可能弹 macOS 隐私框。
import { afterEach, describe, expect, test } from "bun:test"
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import path from "node:path"

import { createCuaDaemonHost, type CuaDaemonHost } from "./cua-daemon-host"
import { COMPUTER_USE_DISABLED_NOTE, COMPUTER_USE_INTERRUPTED_NOTE, COMPUTER_USE_PERMISSION_NOTES, CUA_HOST_SCHEMA, type CuaPermissionItem } from "../../../ext/host/shared/computer-use-service"

const FAKE = path.join(import.meta.dir, "fixtures", "cua-mcp", "fake-cua-driver.ts")
const cleanup: Array<() => Promise<void> | void> = []
afterEach(async () => { for (const step of cleanup.splice(0).reverse()) await step() })

type Record_ = { pid: number; kind: string; argv?: string[]; env?: Record<string, string>; name?: string; arguments?: Record<string, unknown> }

function setup(options: { enabled?: () => boolean; script?: Record<string, unknown> } = {}) {
  const root = mkdtempSync(path.join(tmpdir(), "cua-host-"))
  const runtimeDir = path.join(root, "runtime")
  const executable = path.join(root, "cua-driver")
  mkdirSync(runtimeDir)
  writeFileSync(executable, `#!/bin/sh\nexec "${process.execPath}" "${FAKE}" "$@"\n`)
  chmodSync(executable, 0o755)
  if (options.script) writeFileSync(path.join(runtimeDir, "script.json"), JSON.stringify(options.script))
  let clock = 1_000_000
  const guide: Array<["register"] | ["open", CuaPermissionItem]> = []
  const host = createCuaDaemonHost({
    platform: "darwin",
    executable,
    runtimeDir,
    bundleId: "com.tide.codepuppy.dev",
    enabled: options.enabled ?? (() => true),
    permissions: { registerAccessibility: () => void guide.push(["register"]), openSettings: (item) => void guide.push(["open", item]) },
    log: () => {},
    now: () => clock,
  })
  cleanup.push(async () => { await host.stop(); rmSync(root, { recursive: true, force: true }) })
  const records = (): Record_[] => {
    const file = path.join(runtimeDir, "log.jsonl")
    return existsSync(file) ? readFileSync(file, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line)) : []
  }
  const script = (value: Record<string, unknown>) => writeFileSync(path.join(runtimeDir, "script.json"), JSON.stringify(value))
  return { host, runtimeDir, records, script, guide, advance: (ms: number) => void (clock += ms) }
}

async function call(host: CuaDaemonHost, token: string, name: string, args: Record<string, unknown> = {}, sessionID?: string) {
  return host.call({ schema: CUA_HOST_SCHEMA, token, op: "call_tool", name, arguments: args, ...(sessionID ? { sessionID } : {}) })
}

const alive = (pid: number | undefined) => {
  if (!pid) return false
  try { process.kill(pid, 0); return true } catch { return false }
}
const until = async (check: () => boolean, ms = 30_000) => {
  const end = Date.now() + ms
  while (!check()) {
    if (Date.now() > end) throw new Error("timed out")
    await Bun.sleep(25)
  }
}

describe("cold start and the host channel", () => {
  test("no spawn: listening and issuing a grant start no driver process; the socket is short and private", async () => {
    const { host, records } = setup()
    const endpoint = await host.start()
    const grant = host.grant()
    expect(records()).toEqual([])
    expect(endpoint.startsWith("unix:///")).toBe(true)
    const socket = endpoint.slice("unix://".length)
    expect(Buffer.byteLength(socket)).toBeLessThanOrEqual(103)
    expect(grant.unixSockets).toEqual([socket])
    expect(grant.token).toMatch(/^[0-9a-f]{64}$/)
    expect(statSync(path.dirname(socket)).mode & 0o777).toBe(0o700)
    expect(statSync(socket).mode & 0o777).toBe(0o600)
  })

  test("token: a wrong or revoked token is refused before anything starts", async () => {
    const { host, records } = setup()
    await host.start()
    const grant = host.grant()
    expect((await call(host, "0".repeat(64), "list_apps")).ok).toBe(false)
    grant.revoke()
    expect(await call(host, grant.token, "list_apps")).toMatchObject({ ok: false, code: "unauthorized" })
    expect(records()).toEqual([])
  })
})

describe("driver processes", () => {
  test("environment: serve and mcp get the managed variables, the documented arguments and none of the host's driver overrides", async () => {
    process.env.CUA_DRIVER_PERMISSION_MODE = "unrestricted"
    process.env.CUA_DRIVER_DANGEROUSLY_BYPASS_APPROVALS = "1"
    cleanup.push(() => { delete process.env.CUA_DRIVER_PERMISSION_MODE; delete process.env.CUA_DRIVER_DANGEROUSLY_BYPASS_APPROVALS })
    const { host, records, runtimeDir } = setup()
    await host.start()
    const { token } = host.grant()
    expect(await call(host, token, "list_apps")).toMatchObject({ ok: true })
    const [serve, mcp] = [records().find((r) => r.kind === "serve")!, records().find((r) => r.kind === "mcp")!]
    const daemonSocket = serve.argv![2]!
    expect(serve.argv).toEqual(["serve", "--socket", daemonSocket, "--permission-mode", "standard", "--no-permissions-gate", "--grant", "existing-profile"])
    expect(serve.argv).not.toContain("--no-automation-prompts")
    expect(path.basename(daemonSocket)).toBe("d-0.sock")
    expect(mcp.argv).toEqual(["mcp", "--embedded", "--socket", daemonSocket])
    for (const record of [serve, mcp]) {
      expect(record.env).toMatchObject({
        CUA_DRIVER_EMBEDDED: "1", CUA_DRIVER_PARENT_LIVENESS_STDIN: "1", CUA_DRIVER_HOST_BUNDLE_ID: "com.tide.codepuppy.dev",
        DO_NOT_TRACK: "1", CUA_TELEMETRY: "0", CUA_DRIVER_RS_UPDATE_CHECK: "0",
        CUA_DRIVER_RS_HOME: runtimeDir, XDG_STATE_HOME: runtimeDir, XDG_CACHE_HOME: runtimeDir, XDG_CONFIG_HOME: runtimeDir,
      })
      expect(record.env!.CUA_DRIVER_PERMISSION_MODE).toBeUndefined()
      expect(record.env!.CUA_DRIVER_DANGEROUSLY_BYPASS_APPROVALS).toBeUndefined()
    }
  })

  test("out_file: a file-output argument never reaches the driver; a blocked or unknown tool never starts it", async () => {
    const { host, records } = setup()
    await host.start()
    const { token } = host.grant()
    expect(await call(host, token, "history_query")).toMatchObject({ ok: false, code: "tool_not_allowed" })
    expect(await call(host, token, "perception_parse")).toMatchObject({ ok: false, code: "tool_not_allowed" })
    expect(records()).toEqual([])
    await call(host, token, "zoom", { window_id: 1, screenshot_out_file: "/tmp/leak.png", other_out_file: "/tmp/x" })
    expect(records().find((r) => r.kind === "call")!.arguments).toEqual({ window_id: 1 })
  })

  test("out_file: nested file-output arguments (run_steps observe and step args) never reach the driver", async () => {
    const { host, records } = setup()
    await host.start()
    const { token } = host.grant()
    await call(host, token, "run_steps", {
      pid: 7,
      observe: { query: "Save", screenshot_out_file: "/tmp/pwn.png" },
      steps: [{ tool: "click", args: { element_token: "s1:2", screenshot_out_file: "/tmp/pwn2.png" } }],
    })
    const sent = records().find((r) => r.kind === "call" && r.name === "run_steps")!.arguments
    expect(sent).toEqual({ pid: 7, observe: { query: "Save" }, steps: [{ tool: "click", args: { element_token: "s1:2" } }] })
    expect(JSON.stringify(sent)).not.toContain("_out_file")
  })

  test("sessions: two sessions get two proxies on one daemon; the same session reuses its proxy", async () => {
    const { host, records } = setup()
    await host.start()
    const { token } = host.grant()
    await call(host, token, "list_apps", {}, "ses_a")
    await call(host, token, "list_apps", {}, "ses_b")
    await call(host, token, "list_windows", {}, "ses_a")
    expect(records().filter((r) => r.kind === "serve")).toHaveLength(1)
    const proxies = records().filter((r) => r.kind === "mcp")
    expect(proxies).toHaveLength(2)
    const calls = records().filter((r) => r.kind === "call")
    expect(calls.map((r) => r.pid)).toEqual([proxies[0]!.pid, proxies[1]!.pid, proxies[0]!.pid])
  })

  test("interrupted: a proxy that dies mid-call is not replayed; the next call starts a fresh proxy", async () => {
    const { host, records, script } = setup({ script: { calls: { click: "exit" } } })
    await host.start()
    const { token } = host.grant()
    expect(await call(host, token, "click", { element_token: "e1" })).toEqual({ ok: false, code: "daemon_error", message: COMPUTER_USE_INTERRUPTED_NOTE })
    expect(records().filter((r) => r.kind === "call" && r.name === "click")).toHaveLength(1)
    script({})
    expect(await call(host, token, "get_window_state")).toMatchObject({ ok: true })
    expect(records().filter((r) => r.kind === "mcp")).toHaveLength(2)
  })

  test("background_unavailable and other refusals come back as the driver's structured result", async () => {
    const { host, script } = setup({ script: { calls: { press_key: "background_unavailable" } } })
    await host.start()
    const { token } = host.grant()
    const result = await call(host, token, "press_key", { key: "a" })
    expect(result).toMatchObject({ ok: true, result: { isError: true, structuredContent: { code: "background_unavailable" } } })
    // An authorization refusal with every system permission granted is the driver's own answer, not a privacy problem.
    script({ calls: { click: "authorization_refusal", check_permissions: "check_permissions_all_granted" } })
    expect(await call(host, token, "click")).toMatchObject({ ok: true, result: { structuredContent: { refusal: { code: "permission_denied" } } } })
  })
})

describe("macOS privacy permissions", () => {
  test("permission: the missing grant is probed in the child, guided once, and the next call after 1500 ms runs on a new generation", async () => {
    const { host, records, guide, advance, script } = setup({ script: { calls: { get_window_state: "permission_required", check_permissions: "check_permissions_missing_accessibility" } } })
    await host.start()
    const { token } = host.grant()
    expect(await call(host, token, "get_window_state")).toEqual({ ok: false, code: "permission_required", message: COMPUTER_USE_PERMISSION_NOTES.accessibility })
    expect(records().find((r) => r.name === "check_permissions")!.arguments).toEqual({ prompt: false })
    expect(guide).toEqual([["register"], ["open", "accessibility"]])
    // Retried at once: same generation, no second dialog.
    expect(await call(host, token, "get_window_state")).toMatchObject({ code: "permission_required" })
    expect(guide).toHaveLength(2)
    expect(records().filter((r) => r.kind === "serve")).toHaveLength(1)
    // The user turned the switch on: after 1500 ms the next call starts generation 1, which reads the new grant.
    script({})
    advance(1500)
    expect(await call(host, token, "get_window_state")).toMatchObject({ ok: true })
    const serves = records().filter((r) => r.kind === "serve")
    expect(serves.map((r) => path.basename(r.argv![2]!))).toEqual(["d-0.sock", "d-1.sock"])
    await until(() => !alive(serves[0]!.pid))
    expect(guide).toHaveLength(2)
  })

  test("a direct check_permissions that reports a missing grant guides once and the next call after 1500 ms runs on a new generation", async () => {
    const { host, records, guide, advance, script } = setup({ script: { calls: { check_permissions: "check_permissions_missing_accessibility" } } })
    await host.start()
    const { token } = host.grant()
    // The snapshot itself is the answer (not an error, no wire code): the model gets it unchanged.
    expect(await call(host, token, "check_permissions", { prompt: false })).toMatchObject({ ok: true, result: { structuredContent: { accessibility: false, screen_recording: true } } })
    expect(guide).toEqual([["register"], ["open", "accessibility"]])
    expect(await call(host, token, "check_permissions", { prompt: false })).toMatchObject({ ok: true })
    expect(guide).toHaveLength(2)
    script({ calls: { check_permissions: "check_permissions_all_granted" } })
    advance(1500)
    expect(await call(host, token, "check_permissions", { prompt: false })).toMatchObject({ ok: true, result: { structuredContent: { accessibility: true } } })
    expect(records().filter((r) => r.kind === "serve").map((r) => path.basename(r.argv![2]!))).toEqual(["d-0.sock", "d-1.sock"])
    expect(guide).toHaveLength(2)
  })

  test("a direct accessibility code guides without probing", async () => {
    const { host, records, guide } = setup({ script: { calls: { list_windows: "accessibility_permission_denied" } } })
    await host.start()
    const { token } = host.grant()
    expect(await call(host, token, "list_windows")).toMatchObject({ code: "permission_required", message: COMPUTER_USE_PERMISSION_NOTES.accessibility })
    expect(records().some((r) => r.name === "check_permissions")).toBe(false)
    expect(guide).toEqual([["register"], ["open", "accessibility"]])
  })
})

describe("lifecycle", () => {
  test("disabling the package ends every driver process and refuses later calls", async () => {
    let enabled = true
    const { host, records } = setup({ enabled: () => enabled })
    await host.start()
    const { token } = host.grant()
    await call(host, token, "list_apps", {}, "ses_a")
    const pids = records().filter((r) => r.kind === "serve" || r.kind === "mcp").map((r) => r.pid)
    expect(pids.every(alive)).toBe(true)
    enabled = false
    await host.packagesChanged()
    await until(() => !pids.some(alive))
    expect(await call(host, token, "list_apps")).toEqual({ ok: false, code: "package_disabled", message: COMPUTER_USE_DISABLED_NOTE })
    expect(records().filter((r) => r.kind === "serve")).toHaveLength(1)
  })

  test("turned off while a call waits for the permission refresh to retire the old generation: nothing new starts", async () => {
    let enabled = true
    const { host, records, script, advance } = setup({ enabled: () => enabled, script: { calls: { list_windows: "accessibility_permission_denied" } } })
    await host.start()
    const { token } = host.grant()
    expect(await call(host, token, "list_windows")).toMatchObject({ code: "permission_required" })
    script({})
    advance(1500)
    // This call retires generation 0 first; the package is turned off while that retirement is still running.
    const pending = call(host, token, "list_apps")
    enabled = false
    await host.packagesChanged()
    expect(await pending).toEqual({ ok: false, code: "package_disabled", message: COMPUTER_USE_DISABLED_NOTE })
    expect(records().filter((r) => r.kind === "serve")).toHaveLength(1)
    expect(records().filter((r) => r.kind === "call" && r.name === "list_apps")).toEqual([])
    const pids = records().filter((r) => r.kind === "serve" || r.kind === "mcp").map((r) => r.pid)
    await until(() => !pids.some(alive))
    expect(host.children()).toMatchObject({ daemon: undefined, sessions: [] })
  })

  test("releaseSession: a deleted or archived session's proxy ends at once; other sessions and the daemon keep running", async () => {
    const { host, records } = setup()
    await host.start()
    const { token } = host.grant()
    await call(host, token, "list_apps", {}, "ses_a")
    await call(host, token, "list_apps", {}, "ses_b")
    const [proxyA, proxyB] = records().filter((r) => r.kind === "mcp").map((r) => r.pid)
    const daemonPid = records().find((r) => r.kind === "serve")!.pid
    await host.releaseSession("ses_a")
    await until(() => !alive(proxyA))
    expect([alive(proxyB), alive(daemonPid)]).toEqual([true, true])
    expect(host.children().sessions).toEqual(["0:ses_b"])
    await call(host, token, "list_apps", {}, "ses_a")
    expect(records().filter((r) => r.kind === "mcp")).toHaveLength(3)
  })

  test("a start still in flight when the package is turned off destroys itself", async () => {
    let enabled = true
    const { host, records } = setup({ enabled: () => enabled, script: { serveDelayMs: 400 } })
    await host.start()
    const { token } = host.grant()
    const pending = call(host, token, "list_apps")
    await until(() => records().some((r) => r.kind === "serve"))
    enabled = false
    await host.packagesChanged()
    expect(await pending).toMatchObject({ ok: false, code: "package_disabled" })
    const serve = records().find((r) => r.kind === "serve")!
    await until(() => !alive(serve.pid))
    expect(records().some((r) => r.kind === "mcp")).toBe(false)
  })

  test("stop ends the daemon (its stdin closes) and every proxy, and removes the private directory", async () => {
    const { host, records } = setup()
    const endpoint = await host.start()
    const { token } = host.grant()
    await call(host, token, "list_apps", {}, "ses_a")
    await call(host, token, "list_apps", {}, "ses_b")
    const pids = records().filter((r) => r.kind === "serve" || r.kind === "mcp").map((r) => r.pid)
    expect(pids).toHaveLength(3)
    await host.stop()
    await until(() => !pids.some(alive))
    expect(existsSync(path.dirname(endpoint.slice("unix://".length)))).toBe(false)
  })
})
