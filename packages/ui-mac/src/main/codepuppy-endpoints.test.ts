import { layoutPaths } from "../../../ext/host/main/user-data-layout"
// Unit tests for the endpoint resolver's strip() guard (C26): a pinned/discovered/env endpoint
// resolves into CODEPUPPY_BASE_URL — the bearer-carrying proxy target — so a tampered plain-http or
// attacker host must be REJECTED (fall through to the hardcoded default), never exfil the JWT.

import { afterAll, afterEach, beforeEach, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import { ContractIncompatibleError, ENVIRONMENTS } from "@codepuppy/contracts-consumer"
import { CODEPUPPY_ENDPOINTS } from "../../../ext/host/shared/codepuppy-config"
import { initEndpoints, resolveEndpoints, setDiscoveredEndpoints } from "./codepuppy-endpoints"

const ENV_KEYS = ["CODEPUPPY_WEB_URL", "CODEPUPPY_PLATFORM_URL", "CODEPUPPY_ACCOUNT_URL", "CODEPUPPY_CLOUD_URL", "CODEPUPPY_MCP_URL"]
const saved: Record<string, string | undefined> = {}
const contractFailures: unknown[] = []
// These existing parser fixtures deliberately use nonlocal addresses. The new health IO must
// never resolve those names or the unchanged compiled cloud host during this unit suite.
const originalFetch = globalThis.fetch
globalThis.fetch = (async () => { throw new Error("endpoint parser fixture: no network") }) as typeof fetch
afterAll(() => {
  initEndpoints(tmp, reportContractFailure)
  globalThis.fetch = originalFetch
})
let tmp = ""

const reportContractFailure = (error: unknown) => {
  contractFailures.push(error)
}

beforeEach(() => {
  contractFailures.length = 0
  for (const k of ENV_KEYS) {
    saved[k] = process.env[k]
    delete process.env[k]
  }
  tmp = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-endpoints-"))
  // Reset module state to an empty userData dir (no pin, no discovery).
  initEndpoints(tmp, reportContractFailure)
})
afterEach(() => {
  for (const k of ENV_KEYS) {
    if (saved[k] === undefined) delete process.env[k]
    else process.env[k] = saved[k]
  }
  try {
    fs.rmSync(tmp, { recursive: true, force: true })
  } catch {
    /* best effort */
  }
})

describe("env override precedence + guards", () => {
  test("accepts https override", () => {
    process.env.CODEPUPPY_PLATFORM_URL = "https://good.example"
    expect(resolveEndpoints().platform).toBe("https://good.example")
  })

  test("strips trailing slashes", () => {
    process.env.CODEPUPPY_WEB_URL = "https://x.example/"
    expect(resolveEndpoints().web).toBe("https://x.example")
  })

  test("accepts loopback http (dev)", () => {
    process.env.CODEPUPPY_ACCOUNT_URL = "http://localhost:8787"
    expect(resolveEndpoints().account).toBe("http://localhost:8787")
  })

  test.each([["http://evil.example/v1"], ["ftp://evil.example"], ["not-a-url"], ["javascript:alert(1)"]])(
    "rejects tampered override %p → falls through to hardcoded default",
    (bad) => {
      process.env.CODEPUPPY_PLATFORM_URL = bad
      expect(resolveEndpoints().platform).toBe(CODEPUPPY_ENDPOINTS.platform)
    },
  )
})

describe("userData pin file", () => {
  test("honors an https pin", () => {
    fs.writeFileSync(layoutPaths(tmp).settings, JSON.stringify({ v: 1, endpoints: { platform: "https://pinned.example" } }))
    initEndpoints(tmp, reportContractFailure)
    expect(resolveEndpoints().platform).toBe("https://pinned.example")
  })

  test("rejects a plain-http pin → default", () => {
    fs.writeFileSync(layoutPaths(tmp).settings, JSON.stringify({ v: 1, endpoints: { platform: "http://evil.example" } }))
    initEndpoints(tmp, reportContractFailure)
    expect(resolveEndpoints().platform).toBe(CODEPUPPY_ENDPOINTS.platform)
  })
})

describe("login discovery persistence", () => {
  test("persists https discovery and resolves it", () => {
    setDiscoveredEndpoints({
      schema_version: 1,
      web: "https://web.example",
      platform: "https://platform.example",
      account: "https://acct.example",
      cloud: "https://cloud.example",
    })
    expect(resolveEndpoints().account).toBe("https://acct.example")
    // was written to disk (survives a re-init)
    initEndpoints(tmp, reportContractFailure)
    expect(resolveEndpoints().account).toBe("https://acct.example")
  })

  test("app start with an unversioned or corrupt persisted discovery file resolves default endpoints and surfaces a contract failure instead of crashing", () => {
    const file = layoutPaths(tmp).discoveredEndpoints
    const persisted = [
      JSON.stringify({
        web: "https://web.example",
        platform: "https://platform.example",
        account: "https://acct.example",
        cloud: "https://cloud.example",
      }),
      '{"schema_version":1,"web":',
    ]

    persisted.forEach((contents) => {
      fs.mkdirSync(path.dirname(file), { recursive: true })
      fs.writeFileSync(file, contents)
      expect(() => initEndpoints(tmp, reportContractFailure)).not.toThrow()
      expect(resolveEndpoints()).toEqual(CODEPUPPY_ENDPOINTS)
      expect(fs.existsSync(file)).toBe(false)
    })

    expect(
      contractFailures.map((error) =>
        error instanceof ContractIncompatibleError ? error.failure.received_version : null,
      ),
    ).toEqual(["missing", "unknown"])
  })

  test("rejects an unversioned or invalid endpoint discovery payload without silent fallback", () => {
    expect(() =>
      setDiscoveredEndpoints({
        web: "https://web.example",
        platform: "https://platform.example",
        account: "https://acct.example",
        cloud: "https://cloud.example",
      }),
    ).toThrow("Code Puppy contract incompatible")
    expect(() =>
      setDiscoveredEndpoints({
        schema_version: 1,
        web: "https://web.example",
        platform: "https://platform.example",
        account: "http://evil.example",
        cloud: "https://cloud.example",
      }),
    ).toThrow("Code Puppy contract incompatible")
    expect(resolveEndpoints().account).toBe(CODEPUPPY_ENDPOINTS.account)
  })

  test("env override beats discovery", () => {
    setDiscoveredEndpoints({
      schema_version: 1,
      web: "https://web.example",
      platform: "https://platform.example",
      account: "https://disco.example",
      cloud: "https://cloud.example",
    })
    process.env.CODEPUPPY_ACCOUNT_URL = "https://env.example"
    expect(resolveEndpoints().account).toBe("https://env.example")
  })
})

// #1895 E1:main 进程发往云端各域的地址只从 EndpointRouter(resolveEndpoints)来,生产源码里不写云主机。
// 两条互相独立的检索轴:① 环境注册表里登记过的每一个主机名;② 任何主机 + 云端 API 路径的 URL 字面量
// (抓注册表之外的新主机)。只看代码行,注释里的实拍记录不算。
describe("#1895 E1: no cloud host literal in main-process production source", () => {
  const MAIN_DIR = import.meta.dir
  // main 与引擎宿主共用、住在 ext 的那一半,路径按 MAIN_DIR 写。
  const HOST = path.relative(MAIN_DIR, path.join(MAIN_DIR, "../../../ext/host/main"))
  const productionSources = (dir: string, prefix = ""): string[] =>
    fs.readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
      const rel = prefix ? `${prefix}/${entry.name}` : entry.name
      if (entry.isDirectory()) return productionSources(path.join(dir, entry.name), rel)
      return entry.name.endsWith(".ts") && !/\.(test|cases|spec|live-cases)\.ts$/.test(entry.name) ? [rel] : []
    })
  const codeLines = (text: string) =>
    text.split("\n").filter((line) => !/^\s*(\/\/|\/\*|\*)/.test(line))

  const hostsOf = (value: unknown): string[] => {
    if (typeof value === "string") {
      if (/^https?:\/\//.test(value)) return [new URL(value).hostname]
      return /^[a-z0-9-]+(\.[a-z0-9-]+)+$/.test(value) ? [value] : []
    }
    if (value && typeof value === "object") return Object.values(value).flatMap(hostsOf)
    return []
  }
  const REGISTERED_HOSTS = [...new Set(hostsOf(ENVIRONMENTS))]
  const CLOUD_API_URL = /https?:\/\/[^"'`\s/]+\/(catalog\/v2|v1\/(cloud|tools|account|billing|models|byok-catalog)|api\/(chat-archive|upload-consent|moderation))/

  const axisOne = (lines: string[]) => lines.filter((line) => REGISTERED_HOSTS.some((host) => line.includes(host)))
  const axisTwo = (lines: string[]) => lines.filter((line) => CLOUD_API_URL.test(line))

  test("both axes catch the literal this ticket removed", () => {
    expect(REGISTERED_HOSTS).toContain("codepuppy.cn")
    expect(REGISTERED_HOSTS.length).toBeGreaterThan(5)
    const removed = 'export const CHANNEL_BASE_URL = "https://codepuppy.cn/catalog/v2"'
    expect(axisOne([removed])).toHaveLength(1)
    expect(axisTwo([removed])).toHaveLength(1)
    // axis ② also catches a host the registry has never seen
    expect(axisTwo(['const base = "https://new-cloud.example/v1/cloud/jobs"'])).toHaveLength(1)
    // a comment line is not code
    expect(codeLines("// 实拍:codepuppy.cn:443 allow\n  * https://codepuppy.cn/catalog/v2")).toEqual([])
  })

  test("main-process production code names no registered cloud host and no cloud API URL", () => {
    const files = [...productionSources(MAIN_DIR), ...productionSources(path.join(MAIN_DIR, HOST), HOST)]
    expect(files.length).toBeGreaterThan(100)
    const hits = files.flatMap((file) => {
      const lines = codeLines(fs.readFileSync(path.join(MAIN_DIR, file), "utf8"))
      return [...axisOne(lines), ...axisTwo(lines)].map((line) => `${file}: ${line.trim()}`)
    })
    expect(hits).toEqual([])
  })
})
