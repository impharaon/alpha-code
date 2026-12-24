import { layoutPaths } from "../../../ext/host/main/user-data-layout"
import { configFenceLocations, processFenceWriteRules } from "../../../ext/host/main/process-fence-profile"
import { writeLayerFile } from "../../../ext/host/main/layer-file"
// `#1412` —— 用户批准的出网目的地真源(读端 + 写端 + 闭包)的判据,与 mcp-server-truth.test.ts 同形:
//   ① I3:真源路径 `<casBaseRoot>/egress-grants/<env>.json` 不在可写集任何**固定行**之下 —— 对着生产渲染器渲染的(受保护集 CF 按空渲染:本文件只判别的行)
//      profile 枚举 `(allow file-write*` 块里每条规则的 W-id,默认 base / 覆盖 base / 两种 XDG_STATE_HOME 都过。
//      这一条是整个方案的地基:放在可写根之下 = 围栏内的代码可以给自己批准出网(confused deputy)。
//      对照臂:同一批规则里 W3 确实罩着 userData 里的文件 —— 证明这个手段判得出「覆盖」(W2 已删,SPEC-engine-config-fence D2)。
//   ② I8 严格读:缺失 = 没批准过(ok、absent、空清单、零日志);坏 JSON / 版本不对 / grants 不是数组 /
//      字段不合法 / 同一 host:port 重复 / 多余的键 ⇒ ok:false(**不是空数组**)且日志恰一行说得出原因。
//   ③ 写:落盘字节固定字面量、无临时文件残留、原子(rename 中途抛 ⇒ 盘上仍是旧内容)、坏记录不落盘(连目录都不建)。
//   ④ 写模块与生产读写绑定**不进 sidecar 的 import 闭包**;读端零 fs(连 import 都没有)。
// 全平台、electron-free、真文件系统(临时目录)。期望值手写字面量。

import { describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import { mkdirSync, renameSync, existsSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { isAbsolute, join, relative, resolve } from "node:path"
import { environmentMutableRoot } from "../../../ext/host/main/codepuppy-environment"
import { egressGrantTruthPath, readEgressGrantTruth, type EgressGrantRecord } from "./egress-grant-truth"
import { writeEgressGrantTruth } from "./egress-grant-truth-write"

import { relativeImportClosure, sidecarSourceFiles } from "./process-fence-write-sites"
import { renderProcessFenceProfile, type ProcessFenceProfileInput } from "../../../ext/host/main/process-fence-profile"

const repoRoot = resolve(import.meta.dir, "../../../..")
const HOME = "/Users/alpha"
const DEFAULT_STATE_ROOT = `${HOME}/Library/Application Support/codepuppy-state`
const OVERRIDE_STATE_ROOT = `${HOME}/dev/codepuppy-base`
const USER_DATA = `${HOME}/Library/Application Support/ai.opencode.desktop`

function withTemp<T>(run: (dir: string) => T): T {
  const dir = realpathSync(mkdtempSync(join(tmpdir(), "egress-grants-")))
  try {
    return run(dir)
  } finally {
    rmSync(dir, { recursive: true, force: true })
  }
}

// ── I3:位置 ────────────────────────────────────────────────────────────────────

type Rule = { id: string; kind: "subpath" | "literal" | "regex"; value: string }

/** 取 `(allow file-write*` 块里每条规则与它的 `; Wn` 注释。解析不出来当场抛 —— 手段瞎了不算「没覆盖」。 */
function fileWriteRules(profile: string): Rule[] {
  const lines = profile.split("\n")
  const start = lines.indexOf("(allow file-write*")
  const end = lines.indexOf(")", start)
  if (start < 0 || end < 0) throw new Error("profile has no (allow file-write* … ) block")
  const rules: Rule[] = []
  for (const line of lines.slice(start + 1, end)) {
    const id = /;\s*(W\d+)\b/.exec(line)?.[1]
    if (!id) throw new Error(`file-write line without a W-id comment: ${line}`)
    const found = [...line.matchAll(/\((subpath|literal) "([^"]*)"\)|\(regex #"([^"]*)"\)/g)]
    if (!found.length) throw new Error(`file-write line with no parsable rule: ${line}`)
    for (const m of found) rules.push(m[3] !== undefined ? { id, kind: "regex", value: m[3] } : { id, kind: m[1] as "subpath" | "literal", value: m[2]! })
  }
  return rules
}

/** 词法覆盖判据,**偏向判「覆盖」**(fail-closed):大小写不敏感(APFS)、按路径段比。 */
function covers(rule: Rule, target: string): boolean {
  if (rule.kind === "regex") return new RegExp(rule.value, "i").test(target)
  const v = rule.value.toLowerCase()
  const t = target.toLowerCase()
  if (rule.kind === "literal") return v === t
  const rel = relative(v, t)
  return rel === "" || (!rel.startsWith("..") && !isAbsolute(rel))
}

const describeRule = (r: Rule) => `${r.id} ${r.kind} ${r.value}`

const profileFor = (stateRoot: string, env: "prod" | "dev", over: Partial<ProcessFenceProfileInput> = {}) =>
  renderProcessFenceProfile({
    workspaces: [`${HOME}/code-puppy`, `${HOME}/app/alpha-code`],
    codepuppyGlobalRoot: environmentMutableRoot(env, stateRoot),
    userDataPath: USER_DATA,
    stateHome: USER_DATA,
    roots: { home: HOME, dataHome: `${HOME}/.local/share`, cacheHome: `${HOME}/.cache`, configHome: `${HOME}/.config` },
    egressProxyPort: 4443,
    configFence: configFenceLocations({ userDataPath: USER_DATA, appStateRoot: stateRoot, codepuppyGlobalRoot: environmentMutableRoot(env, stateRoot), engineConfigDirectory: `${USER_DATA}/state/engine/engine-global`, standaloneConfigDirectory: `${HOME}/.config/opencode`, configHome: `${HOME}/.config`, dataHome: `${HOME}/.local/share`, home: HOME }),
    homebrewFence: [], credentialStores: [],
    ...over,
  })

describe("真源位置:四层 state 的 CF 行在 W3 放行之后拒写", () => {
  test("真源来自当前 userData 的布局;渠道各自拥有独立 userData", () => {
    expect(egressGrantTruthPath(USER_DATA)).toBe(`${USER_DATA}/state/egress/sites.json`)
    expect(egressGrantTruthPath("/channels/dev")).not.toBe(egressGrantTruthPath("/channels/prod"))
  })
  test("生产 CF state 行覆盖真源，即使 W3 覆盖其父目录", () => {
    for (const stateRoot of [DEFAULT_STATE_ROOT, OVERRIDE_STATE_ROOT]) {
      const profile = profileFor(stateRoot, "dev")
      const truth = egressGrantTruthPath(USER_DATA)
      const rules = processFenceWriteRules(profile)
      expect(fileWriteRules(profile).filter(rule => covers(rule, truth)).map(describeRule)).toContain(`W3 subpath ${USER_DATA}`)
      expect(rules.deny.some(rule => rule.kind === "subpath" && rule.value === layoutPaths(USER_DATA).state)).toBe(true)
      expect(profile.lastIndexOf('(subpath "' + layoutPaths(USER_DATA).state + '")')).toBeGreaterThan(profile.indexOf('(allow file-write*'))
    }
  })
  test("控制臂:撤掉 CF state 行后同一保护判据失败", () => {
    const rules = processFenceWriteRules(profileFor(DEFAULT_STATE_ROOT, "prod", { configFence: [] }))
    expect(rules.deny.some(rule => rule.kind === "subpath" && rule.value === layoutPaths(USER_DATA).state)).toBe(false)
  })
})

// ── I8:严格读 ─────────────────────────────────────────────────────────────────

function readWithLog(path: string) {
  const lines: string[] = []
  const read = readEgressGrantTruth(path, { readFileSync, log: (line) => { lines.push(line) } })
  return { read, lines }
}

// Records are produced from the frozen N4 shape, with production serialization for persisted fixtures.
const A: EgressGrantRecord = { site: { kind: "domain", value: "example.com" }, at: "2026-11-26T00:00:00.000Z" }
const B: EgressGrantRecord = { site: { kind: "domain", value: "alice.github.io" }, at: "2026-11-26T00:01:00.000Z" }

describe("严格站点文档与原子替换", () => {
  test("缺失与 unreadable 分开；重启重读站点，只有用户级环境文件改变", () => {
    withTemp((dir) => {
      const path = egressGrantTruthPath(dir)
      expect(readWithLog(path).read).toEqual({ ok: true, absent: true, sites: [] })
      writeEgressGrantTruth(path, [A, B], writeLayerFile)
      expect(readWithLog(path).read).toEqual({ ok: true, absent: false, sites: [A, B] })
      expect(readFileSync(path, "utf8")).toBe(JSON.stringify({ v: 1, sites: [A, B] }) + "\n")
      expect(readdirSync(join(dir, "state", "egress"))).toEqual(["sites.json"])
      expect(egressGrantTruthPath(dir)).not.toBe(egressGrantTruthPath(join(dir, "other-channel")))
    })
  })
  test("多余字段、旧精确记录、坏站点、坏 UTC 和重复站点拒绝，不冒充空清单", () => {
    const invalid: unknown[] = [
      null, { v: 2, sites: [] }, { v: 1, grants: [] }, { v: 1, sites: [], project: "x" }, { v: 1, sites: {} },
      { v: 1, sites: [null] }, { v: 1, sites: [{ ...A, port: 443 }] },
      { v: 1, sites: [{ ...A, site: { kind: "domain", value: "*.com" } }] },
      { v: 1, sites: [{ ...A, at: "2026-02-31T00:00:00.000Z" }] },
      { v: 1, sites: [{ ...A, at: "2026-11-26T00:00:00+08:00" }] }, { v: 1, sites: [A, A] },
    ]
    withTemp((dir) => {
      const path = join(dir, "sites.prod.json")
      for (const value of invalid) {
        writeFileSync(path, JSON.stringify(value))
        const result = readWithLog(path)
        expect(result.read.ok).toBe(false)
        expect(result.lines).toHaveLength(1)
      }
      writeFileSync(path, "bad json")
      expect(readWithLog(path).read.ok).toBe(false)
    })
  })
  test("坏记录不写，rename 失败保留原字节并清理临时文件", () => {
    withTemp((dir) => {
      const path = egressGrantTruthPath(dir)
      const fs = { mkdirSync, writeFileSync, renameSync, rmSync }
      expect(() => writeEgressGrantTruth(path, [{ ...A, at: "bad" }], writeLayerFile)).toThrow()
      expect(existsSync(join(dir, "state", "egress"))).toBe(false)
      writeEgressGrantTruth(path, [A], writeLayerFile)
      const before = readFileSync(path, "utf8")
      expect(() => writeEgressGrantTruth(path, [B], () => { throw new Error("rename exploded") })).toThrow("rename exploded")
      expect(readFileSync(path, "utf8")).toBe(before)
      expect(readdirSync(join(dir, "state", "egress"))).toEqual(["sites.json"])
    })
  })
})

test("main 站点写端不进入 sidecar 闭包，读端消费共享校验但没有写盘权", () => {
  const files = sidecarSourceFiles(repoRoot)
  expect(files).toContain("packages/ext/host/main/codepuppy-config-injection.ts")
  for (const name of ["egress-grant-truth-write", "egress-grant-records", "network-egress-approval"]) expect(files).not.toContain(`packages/ui-mac/src/main/${name}.ts`)
  const closure = relativeImportClosure(join(repoRoot, "packages/ui-mac/src/main/egress-grant-truth.ts"))
  expect(closure.some((path) => path.endsWith("egress-grant-truth-write.ts"))).toBe(false)
})
