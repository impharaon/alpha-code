import { initializePackagesStore, closePackagesStore, packagesStore } from "./packages-store/service"
import { normalizeEngineConfigDocument } from "@opencode/core/config/codepuppy-document-check"
import { writeUserEngineConfig } from "./engine-explicit-config"
import { configureUserDataPath } from "../../../ext/host/main/user-data-path"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"
// REQ-037 — 治理层单测:保护名单硬校验、物化叶子计算(denylist/allowlist)、apply/reset 端到端
// (真临时目录:CODEPUPPY_GLOBAL_DIR + 受控 home jsonc;验收③⑥⑦ 的机制面)。
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { ConfigNormalize } from "@opencode/core/config/normalize"
import { Permission } from "@opencode/core/permission"
import { applyFactoryDeny, factoryDeniedSkills } from "../../../ext/src/factory-deny"
import {
  DEFAULT_BUILTIN_POLICY,
  applyBuiltinPolicy,
  materializeEdits,
  normalizeBuiltinPolicy,
  resetBuiltinPolicy,
  readBuiltinPolicy,
  validateBuiltinPolicy,
  type BuiltinPolicy,
} from "./codepuppy-builtin-policy"

let tmp: string
const gov = (over: Partial<BuiltinPolicy> = {}): BuiltinPolicy => ({
  ...structuredClone(DEFAULT_BUILTIN_POLICY),
  ...over,
})

test("the first policy write creates a private state directory", async () => {
  process.env.CODEPUPPY_GLOBAL_DIR = layoutPaths(tmp).engine
  expect((await applyBuiltinPolicy(gov(), [])).ok).toBe(true)
  expect(require("node:fs").statSync(layoutPaths(tmp).state).mode & 0o777).toBe(0o700)
})

beforeEach(() => {
  tmp = mkdtempSync(join(tmpdir(), "codepuppy-gov-"))
  configureUserDataPath(tmp)
  initializePackagesStore(tmp, join(tmp, "engine-data"), () => {})
  process.env.CODEPUPPY_GLOBAL_DIR = join(tmp, "codepuppy-global")
  // ext-config 的 home jsonc 目标经 opencodeHomeDir() —— 测试用 CODEPUPPY_OPENCODE_HOME 隔离(现成覆盖点)
  process.env.CODEPUPPY_OPENCODE_HOME = join(tmp, "home", ".opencode")
  mkdirSync(join(tmp, "home"), { recursive: true })
})
afterEach(async () => {
  await closePackagesStore()
  delete process.env.CODEPUPPY_GLOBAL_DIR
  delete process.env.CODEPUPPY_OPENCODE_HOME
  rmSync(tmp, { recursive: true, force: true })
})

// `#1662`:治理写进用户 `codepuppy.jsonc` 的 v1 `permission` 叶子原样进显式文件(engine-explicit-config.ts),
// 2.x 引擎读配置时经上游 normalize 翻成 `permissions` 规则,再由 `Permission.evaluate` 取最后一条命中 —— 这里走同一条。
function skillEffect(permission: unknown, skill: string) {
  const normalized = ConfigNormalize.normalize({ permission })
  if (normalized.type !== "normalized") throw new Error(`permission rejected: ${JSON.stringify(normalized.diagnostics)}`)
  expect(normalized.diagnostics).toEqual([])
  return Permission.evaluate("skill", skill, normalized.encoded.permissions as Permission.Ruleset).effect
}

const jsoncPath = () => layoutPaths(tmp).config
const projection = () => JSON.parse(readFileSync(layoutPaths(tmp).governanceMaterialized, "utf8")) as { keys: string[][]; document: Record<string, unknown> }

describe("validateBuiltinPolicy — 保护名单硬校验(验收③)", () => {
  test("disable compaction/title/summary → loud 拒绝", () => {
    const v = validateBuiltinPolicy(gov({ agents: { hide: [], disable: ["compaction"], allow: [], override: {} } }), false)
    expect(v.length).toBe(1)
    expect(v[0].reason).toContain("compaction")
  })
  test("#1507 AC1:保护治理拒绝使用 Code Puppy,codepuppy-readonly 技术名不变", () => {
    expect(validateBuiltinPolicy(gov({ agents: { hide: ["codepuppy-readonly"], disable: [], allow: [], override: {} } }), false).length).toBe(1)
    expect(validateBuiltinPolicy(gov({ agents: { hide: [], disable: ["codepuppy-readonly"], allow: [], override: {} } }), false).length).toBe(1)
    expect(validateBuiltinPolicy(gov({ agents: { hide: [], disable: ["codepuppy-readonly"], allow: [], override: {} } }), false)[0]?.reason).toBe("受保护:codepuppy-readonly 是 Code Puppy 注入的功能载体(自动化等),禁用会使其静默失效,已拒绝")
    expect(validateBuiltinPolicy(gov({ agents: { hide: ["codepuppy-readonly"], disable: [], allow: [], override: {} } }), false)[0]?.reason).toBe("受保护:codepuppy-readonly 是 Code Puppy 注入的功能载体,隐藏会使其入口消失,已拒绝")
  })
  test("disable build:未确认拒绝,确认后放行", () => {
    const g = gov({ agents: { hide: [], disable: ["build"], allow: [], override: {} } })
    expect(validateBuiltinPolicy(g, false).length).toBe(1)
    expect(validateBuiltinPolicy(g, true).length).toBe(0)
  })
})

describe("materializeEdits — 物化叶子计算", () => {
  test("#1513: customization deny matches the new skill and command name", () => {
    const edits = materializeEdits(gov({ skills: { deny: ["customize-codepuppy"] } }), [])
    const m = new Map(edits.map((e) => [e.path.join("."), e.value]))
    expect(m.get("permission.skill.customize-codepuppy")).toBe("deny")
    expect(m.get("command.customize-codepuppy.template")).toContain("该技能(customize-codepuppy)")
    expect(m.has("permission.skill.customize-alpha")).toBe(false)
    expect(skillEffect({ skill: { "*": "allow", "customize-codepuppy": m.get("permission.skill.customize-codepuppy") } }, "customize-codepuppy")).toBe("deny")
  })
  test("denylist:hide/disable/override → agent.<n>.<字段> 叶子", () => {
    const g = gov({
      agents: { hide: ["build"], disable: ["explore"], allow: [], override: { plan: { prompt: "自定义" } } },
    })
    const paths = materializeEdits(g, ["build", "plan", "general", "explore"]).map((e) => e.path.join("."))
    expect(paths).toContain("agent.build.hidden")
    expect(paths).toContain("agent.explore.disable")
    expect(paths).toContain("agent.plan.prompt")
    expect(paths).not.toContain("agent.general.hidden") // denylist:未列名不动
  })
  test("allowlist:可见未列名一律 hidden,保护/alpha 注入豁免(验收⑦)", () => {
    const g = gov({ mode: "allowlist", agents: { hide: [], disable: [], allow: ["build"], override: {} } })
    const paths = materializeEdits(g, ["build", "plan", "general", "codepuppy-readonly", "compaction"]).map((e) => e.path.join("."))
    expect(paths).not.toContain("agent.build.hidden") // 在 allow
    expect(paths).toContain("agent.plan.hidden")
    expect(paths).toContain("agent.general.hidden")
    expect(paths).not.toContain("agent.codepuppy-readonly.hidden") // 豁免
    expect(paths).not.toContain("agent.compaction.hidden") // 豁免
  })
  test("skill deny → permission.skill.<n>=deny + 同名 command 占位模板(泄漏缓解,验收④)", () => {
    const g = gov({ skills: { deny: ["customize-opencode"] } })
    const edits = materializeEdits(g, [])
    const m = new Map(edits.map((e) => [e.path.join("."), e.value]))
    expect(m.get("permission.skill.customize-opencode")).toBe("deny")
    expect(m.get("command.customize-opencode.description")).toBe("(已禁用)该技能已在 Code Puppy 治理中禁用")
    expect(String(m.get("command.customize-opencode.template"))).toContain("已在 Code Puppy 的治理设置中被禁用")
    expect(String(m.get("command.customize-opencode.template"))).toContain("/customize-codepuppy(Code Puppy 自带的定制指南技能)")
    expect(edits.find((e) => e.path.join(".") === "permission.skill.*")?.onlyIfAbsent).toBe(true)
  })
  test("command override → command.<n>.template(重写 /init,验收⑤)", () => {
    const g = gov({ commands: { override: { init: { template: "alpha 版 init 模板" } } } })
    const m = new Map(materializeEdits(g, []).map((e) => [e.path.join("."), e.value]))
    expect(m.get("command.init.template")).toBe("alpha 版 init 模板")
  })
})

// Integration: actual SQLite writer, recoverable projection and engine normalizer.
describe("builtin governance commits and projects without editing user configuration", () => {
  test("apply, replay and reset preserve user bytes and sibling fields in the engine projection", async () => {
    const original = '{"agents":{"explore":{"temperature":0.5}},"permissions":[{"action":"skill","resource":"*","effect":"deny"}]}\n'
    writeFileSync(jsoncPath(), original)
    const policy = gov({ agents: { hide: ["explore"], disable: [], allow: [], override: {} }, skills: { deny: ["review"] } })
    expect((await applyBuiltinPolicy(policy, ["build", "explore"])).ok).toBe(true)
    const file = layoutPaths(tmp).engineConfig
    expect(writeUserEngineConfig(file, jsoncPath(), normalizeEngineConfigDocument, layoutPaths(tmp).engine).userError).toBeUndefined()
    const image = JSON.parse(readFileSync(file, "utf8"))
    expect(image.agents.explore).toMatchObject({ hidden: true, temperature: 0.5 })
    expect(Permission.evaluate("skill", "review", image.permissions).effect).toBe("deny")
    expect((await applyBuiltinPolicy(gov(), [])).removedStale).toBeGreaterThan(0)
    expect((await resetBuiltinPolicy()).ok).toBe(true)
    writeUserEngineConfig(file, jsoncPath(), normalizeEngineConfigDocument, layoutPaths(tmp).engine)
    expect(JSON.parse(readFileSync(file, "utf8")).agents.explore).toEqual({ temperature: 0.5 })
    expect(readFileSync(jsoncPath(), "utf8")).toBe(original)
    expect(readBuiltinPolicy()).toEqual(DEFAULT_BUILTIN_POLICY)
  })
  test("allowlist names survive restart and deletion of the materialized image without oscillation", async () => {
    const policy = gov({ mode: "allowlist", agents: { hide: [], disable: [], allow: ["build"], override: {} } })
    expect((await applyBuiltinPolicy(policy, ["build", "plan"])).ok).toBe(true)
    expect(projection().keys).toContainEqual(["agent", "plan", "hidden"])
    const raw = packagesStore().read(db => JSON.parse(String(db.prepare("SELECT policy_json FROM builtin_governance").get()!.policy_json)))
    expect(raw.knownAgents).toEqual(["build", "plan"])
    expect(readBuiltinPolicy()).not.toHaveProperty("knownAgents")
    await closePackagesStore()
    rmSync(layoutPaths(tmp).governanceMaterialized)
    initializePackagesStore(tmp, join(tmp, "engine-data"), () => {})
    expect(projection().keys).toContainEqual(["agent", "plan", "hidden"])
    expect((await applyBuiltinPolicy(policy, ["build"])).ok).toBe(true)
    expect(projection().keys).toContainEqual(["agent", "plan", "hidden"])
  })
  test("protected policy rejection leaves committed truth untouched", async () => {
    const before = readBuiltinPolicy()
    expect((await applyBuiltinPolicy(gov({ agents: { hide: [], disable: ["compaction"], allow: [], override: {} } }), [])).ok).toBe(false)
    expect(readBuiltinPolicy()).toEqual(before)
  })
})

describe("normalizeBuiltinPolicy — renderer 原始输入清洗", () => {
  test("非法字段/名字被剔除;坏形状回默认", () => {
    const g = normalizeBuiltinPolicy({
      version: 1,
      mode: "denylist",
      agents: { hide: ["ok-name", "bad/../name"], disable: [], allow: [], override: { x: { prompt: "p", evil: "e" } } },
      skills: { deny: [123, "fine"] },
      commands: { override: { init: { template: "t" }, bad: { notemplate: 1 } } },
    })
    expect(g.agents.hide).toEqual(["ok-name"])
    expect(g.agents.override.x).toEqual({ prompt: "p" })
    expect(g.skills.deny).toEqual(["fine"])
    expect(Object.keys(g.commands.override)).toEqual(["init"])
    expect(normalizeBuiltinPolicy({ mode: "nope" }).mode).toBe("denylist")
  })
})

describe("REQ-067 — 出厂默认禁内置化(deny 零明文)", () => {
  test("#1522 AC2:normalize 清洗旧 allowFactory 解禁项,保留其它用户 deny", () => {
    const g = normalizeBuiltinPolicy({
      version: 1,
      mode: "denylist",
      agents: { hide: [], disable: [], allow: [], override: {} },
      skills: { deny: ["customize-opencode", "my-own"], allowFactory: ["customize-opencode", "not-factory"] },
      commands: { override: {} },
    })
    expect(g.skills.deny).toEqual(["my-own"]) // 出厂项不入用户 deny
    expect(g.skills.allowFactory).toEqual([])
  })
  test("#1522 AC2:旧 allowFactory 不能恢复技能或同名斜杠命令,保存后清洗", async () => {
    // 旧治理形状来自本文件 REQ-067 解禁用例;权限/command 是现有出厂禁注入的同名键。
    const legacy = gov({ skills: { deny: [], allowFactory: ["customize-opencode"] } })
    // `#1698` R7:菜单过滤与 ext 的钩子读同一个常量(factoryDeniedSkills),治理记录(含旧的解禁)不进来
    expect(factoryDeniedSkills()).toEqual(["customize-opencode"])
    const cleaned = normalizeBuiltinPolicy(legacy)
    expect((await applyBuiltinPolicy(cleaned, [])).ok).toBe(true)
    expect(readBuiltinPolicy().skills.allowFactory).toEqual([])
    const cfg = {
      permission: { skill: { "customize-opencode": "allow", "*": "allow" } },
      command: { "customize-opencode": { template: "user's own" } },
    }
    // 2.x 没有整份配置的钩子:用户写的 allow 留在规则里,禁用由 ext 的 permission evaluate 钩子按这份名单一律改判 deny
    // (`packages/ext/src/plugin.ts`,判据 ext/src/plugin-host.test.ts「权威 · 出厂禁用技能」)。这里钉住钩子吃到的名单:
    // customize-opencode 在、customize-codepuppy 不在;`#1698` R7:钩子的名单与 main 的菜单过滤是同一个常量,不经环境。
    expect(factoryDeniedSkills()).toEqual(["customize-opencode"])
    applyFactoryDeny(cfg)
    // #1994 退役了键入兜底占位 command:用户自己的同名 command 原样不动(与 ext/src/factory-deny.test.ts 同口径)。
    expect(cfg.command["customize-opencode"].template).toBe("user's own")
  })
  test("materializeEdits:出厂项零物化 —— 空治理不产生任何 permission/command 叶子", () => {
    const edits = materializeEdits(structuredClone(DEFAULT_BUILTIN_POLICY), [])
    expect(edits).toEqual([])
  })
})
