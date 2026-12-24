import { packageScope } from "./packages-store/packages"
import { packageStoreFixture } from "../../test-component/package-store-fixture"
import { readRuntimeSnapshot } from "../../../ext/host/shared/extension-runtime-snapshot-read"
import { configureUserDataPath } from "../../../ext/host/main/user-data-path"
// REQ-063 — 外部生态继承 default-deny + consent 导入(检测/转换/记账纯逻辑,temp 目录)。
import { codepuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { afterEach, beforeEach, describe, expect, test } from "bun:test"
import * as fs from "node:fs"
import * as os from "node:os"
import * as path from "node:path"
import {
  detectClaudePlugins,
  detectExternal,
  detectExternalMcp,
  externalMcpCapture,
  importGlobalClaudeMd,
  listCodePuppyInstructionFiles,
  detectExternalSources,
  discoverExternalCandidates,
  importSelectedCandidates,
  type ImportSelectedDeps,
} from "./ecosystem-import"
import { importSkillFolder } from "./ext-fs-installer"
import { PROJECT_HIDDEN_DIR } from "../../../ext/host/shared/project-hidden-dir"
import { ECOSYSTEM_COMPATIBILITY_PLUGIN, injectCodePuppyConfig } from "../../../ext/host/main/codepuppy-config-injection"
import { publishMainBootstrap, unpublishTestBootstrap } from "../../test-component/codepuppy-bootstrap-fixture"
import { handOverCredentials } from "../../test-component/credential-table"

let tmp: string
let ledger: ReturnType<typeof packageStoreFixture>
const savedEnv: Record<string, string | undefined> = {}
const ENV_KEYS = ["CODEPUPPY_ECOSYSTEM_INHERIT", "OPENCODE_DISABLE_EXTERNAL_SKILLS", "OPENCODE_DISABLE_CLAUDE_CODE_PROMPT", "CODEPUPPY_GLOBAL_DIR"]

beforeEach(() => {
  tmp = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-eco-"))
  configureUserDataPath(tmp)
  for (const k of ENV_KEYS) {
    savedEnv[k] = process.env[k]
    delete process.env[k]
  }
  ledger = packageStoreFixture(tmp)
})
afterEach(async () => {
  await ledger.close()
  unpublishTestBootstrap()
  for (const k of ENV_KEYS) {
    if (savedEnv[k] === undefined) delete process.env[k]
    else process.env[k] = savedEnv[k]
  }
  fs.rmSync(tmp, { recursive: true, force: true })
})

const mkSkill = (root: string, family: ".claude" | ".agents", name: string) => {
  const dir = path.join(root, family, "skills", name)
  fs.mkdirSync(dir, { recursive: true })
  fs.writeFileSync(path.join(dir, "SKILL.md"), `---\nname: ${name}\ndescription: x\n---\nbody\n`)
  return dir
}

// `#1667`(裁决书 N3):default-deny 的唯一机制换成注入配置里的移除指令(v1 的两个进程级 flag 在 2.x 无读者,已删除);
// 逃生开关 CODEPUPPY_ECOSYSTEM_INHERIT=1 仍是「整机恢复上游继承」(`#1698`:main 读它写进启动文档的 switches.ecosystemInherit,sidecar 在注入前
// 发布;这里的 main 环境就是 process.env)。真引擎上的判据(三类技能根进不进 /api/skill)在 codepuppy-config-injection-engine.cases.ts。
describe("外部生态 default-deny —— T1(注入的移除指令 + 逃生)", () => {
  const plugins = () => {
    const userData = path.join(tmp, "userdata")
    publishMainBootstrap({ userData, engineConfigDirectory: path.join(tmp, "engine-config") })
    handOverCredentials(userData) // SPEC-stored-credentials-fence:sidecar 在注入之前发布主进程交来的整表(T1)
    return (JSON.parse(injectCodePuppyConfig(userData, undefined, "stable", codepuppyBootstrap().paths.userConfig ?? null).config.content) as { plugins: string[] }).plugins
  }
  test("默认:注入配置的 plugins 里有 -opencode.config.compatibility(.claude / .agents 两类技能根的唯一装载者被移除)", () => {
    expect(plugins()).toContain(`-${ECOSYSTEM_COMPATIBILITY_PLUGIN}`)
  })
  test("v1 的进程级 flag 不再是机制:用户 shell 里导出 OPENCODE_DISABLE_EXTERNAL_SKILLS=0 不改变注入的移除指令", () => {
    process.env.OPENCODE_DISABLE_EXTERNAL_SKILLS = "0"
    expect(plugins()).toContain(`-${ECOSYSTEM_COMPATIBILITY_PLUGIN}`)
  })
  test("CODEPUPPY_ECOSYSTEM_INHERIT=1 → 不写移除指令(整机恢复上游行为)", () => {
    process.env.CODEPUPPY_ECOSYSTEM_INHERIT = "1"
    expect(plugins()).not.toContain(`-${ECOSYSTEM_COMPATIBILITY_PLUGIN}`)
  })
})

describe("detectExternal — 只报上游真会继承的范围", () => {
  test("project:.claude/.agents skills + 根 CLAUDE.md;.claude/CLAUDE.md 不算项目级", () => {
    const proj = path.join(tmp, "proj")
    mkSkill(proj, ".claude", "graphify")
    mkSkill(proj, ".agents", "helper")
    fs.mkdirSync(proj, { recursive: true })
    fs.writeFileSync(path.join(proj, "CLAUDE.md"), "# rules\n")
    fs.writeFileSync(path.join(proj, ".claude", "CLAUDE.md"), "# not project-level\n")
    const r = detectExternal(proj, "project")
    expect(r.skills.map((s) => `${s.source}:${s.name}`).sort()).toEqual(["agents:helper", "claude:graphify"])
    expect(r.claudeMd).toBe(path.join(proj, "CLAUDE.md"))
  })
  test("global:CLAUDE.md 只认 ~/.claude/CLAUDE.md;家目录根 CLAUDE.md 不算", () => {
    const home = path.join(tmp, "home")
    mkSkill(home, ".claude", "graphify")
    fs.writeFileSync(path.join(home, "CLAUDE.md"), "# stray\n")
    expect(detectExternal(home, "global").claudeMd).toBeNull()
    fs.mkdirSync(path.join(home, ".claude"), { recursive: true })
    fs.writeFileSync(path.join(home, ".claude", "CLAUDE.md"), "# global rules\n")
    expect(detectExternal(home, "global").claudeMd).toBe(path.join(home, ".claude", "CLAUDE.md"))
  })
  test("无 SKILL.md 的目录 / 隐藏目录不算技能;空根 = 零检出", () => {
    const proj = path.join(tmp, "p2")
    fs.mkdirSync(path.join(proj, ".claude", "skills", "not-a-skill"), { recursive: true })
    fs.mkdirSync(path.join(proj, ".claude", "skills", ".hidden"), { recursive: true })
    const r = detectExternal(proj, "project")
    expect(r.skills).toEqual([])
    expect(detectExternal(path.join(tmp, "nope"), "project")).toEqual({ skills: [], claudeMd: null })
  })
})

describe("转换导入 — 快照 + 溯源 + 不碰源", () => {
  test("project package re-import is idempotent and preserves same-name user files", async () => {
    const proj = path.join(tmp, "proj-dup")
    mkSkill(proj, ".claude", "graphify")
    fs.mkdirSync(path.join(proj, PROJECT_HIDDEN_DIR, "skills", "graphify"), { recursive: true })
    fs.writeFileSync(path.join(proj, PROJECT_HIDDEN_DIR, "skills", "graphify", "SKILL.md"), "user's own\n")
    for (let attempt = 0; attempt < 2; attempt++) {
      const [skill] = detectExternal(proj, "project").skills
      expect(await importSkillFolder(skill!.dir, { scope: "project", projectDir: proj })).toMatchObject({ ok: true })
    }
    expect(fs.readFileSync(path.join(proj, PROJECT_HIDDEN_DIR, "skills", "graphify", "SKILL.md"), "utf8")).toBe("user's own\n")
    expect(readRuntimeSnapshot(ledger.paths.engine)?.packages).toHaveLength(1)

  })
  test("全局 CLAUDE.md → ~/.alpha/instructions/(sidecar 注入清单可见)", () => {
    const home = path.join(tmp, "home")
    fs.mkdirSync(path.join(home, ".claude"), { recursive: true })
    fs.writeFileSync(path.join(home, ".claude", "CLAUDE.md"), "# global\n")
    const dest = importGlobalClaudeMd(path.join(home, ".claude", "CLAUDE.md"))
    expect(fs.readFileSync(dest, "utf8")).toBe("# global\n")
    expect(listCodePuppyInstructionFiles()).toEqual([dest])
  })
})

describe("project skill discovery uses the runtime snapshot", () => {
  test("imported project skills enter the scoped image without writing a skills config", async () => {
    const proj = path.join(tmp, "proj-reg")
    mkSkill(proj, ".claude", "demo")
    const [skill] = detectExternal(proj, "project").skills
    expect(await importSkillFolder(skill!.dir, { scope: "project", projectDir: proj })).toMatchObject({ ok: true })
    const snapshot = readRuntimeSnapshot(ledger.paths.engine)!
    expect(snapshot.enabledSkillDirs).toHaveLength(1)
    expect(snapshot.enabledSkillDirs[0]!.scope).toEqual({ scopeKey: packageScope({ project: proj }).scopeKey })
    expect(fs.existsSync(path.join(snapshot.enabledSkillDirs[0]!.dir, "SKILL.md"))).toBe(true)
    expect(fs.existsSync(path.join(proj, PROJECT_HIDDEN_DIR, "codepuppy.jsonc"))).toBe(false)
  })
  test("re-import preserves user config and keeps projection ownership metadata stable", async () => {
    const proj = path.join(tmp, "proj-reg2")
    mkSkill(proj, ".claude", "demo")
    const file = path.join(proj, PROJECT_HIDDEN_DIR, "codepuppy.jsonc")
    fs.mkdirSync(path.dirname(file), { recursive: true })
    const original = '{\n  // user comment\n  "mcp": { "servers": { "x": { "transport": "http", "url": "https://e" } } }\n}\n'
    fs.writeFileSync(file, original)
    for (let attempt = 0; attempt < 2; attempt++) {
      expect(await importSkillFolder(detectExternal(proj, "project").skills[0]!.dir, { scope: "project", projectDir: proj })).toMatchObject({ ok: true })
      expect(fs.readFileSync(file, "utf8")).toBe("// codepuppy-packages:[]\n" + original)
    }
    expect(readRuntimeSnapshot(ledger.paths.engine)?.enabledSkillDirs).toHaveLength(1)
  })
})

describe("I-05/I-06 —— 已装 Claude 插件与 MCP 配置的全局迁移导入", () => {
  const home = () => path.join(tmp, "home")
  const write = (file: string, value: unknown) => {
    fs.mkdirSync(path.dirname(file), { recursive: true })
    fs.writeFileSync(file, typeof value === "string" ? value : JSON.stringify(value))
  }
  test("installed_plugins.json:只取用户级、目录真实存在的安装", () => {
    const user = path.join(home(), ".claude", "plugins", "cache", "official", "feature-dev", "1.0.0")
    const project = path.join(home(), ".claude", "plugins", "cache", "official", "proj", "1.0.0")
    fs.mkdirSync(user, { recursive: true })
    fs.mkdirSync(project, { recursive: true })
    write(path.join(home(), ".claude", "plugins", "installed_plugins.json"), { version: 2, plugins: {
      "feature-dev@claude-plugins-official": [{ scope: "user", installPath: user, version: "1.0.0" }],
      "proj@claude-plugins-official": [{ scope: "project", projectPath: "/work", installPath: project }],
      "gone@claude-plugins-official": [{ scope: "user", installPath: path.join(home(), "missing") }],
    } })
    expect(detectClaudePlugins(home())).toEqual([{ name: "feature-dev", dir: user }])
    expect(detectClaudePlugins(path.join(tmp, "nobody"))).toEqual([])
  })
  test("installed plugin detection skips relative, missing and file installs before finding a valid directory", () => {
    const dir = path.join(home(), "valid")
    fs.mkdirSync(dir, { recursive: true })
    write(path.join(home(), "file"), {})
    // Controlled installed_plugins.json variants of the user-level sample above.
    write(path.join(home(), ".claude/plugins/installed_plugins.json"), { version: 2, plugins: {
      "feature-dev@official": [
        { scope: "user", installPath: "packages" },
        { scope: "user", installPath: path.join(home(), "missing") },
        { scope: "user", installPath: path.join(home(), "file") },
        { scope: "user", installPath: dir },
      ],
      "relative@official": [{ scope: "user", installPath: "." }],
    } })
    expect(detectClaudePlugins(home())).toEqual([{ name: "feature-dev", dir }])
  })
  test("dual OpenCode config captures keep distinct package identities", async () => {
    // Two variants of the actual OpenCode local server shape; separate file captures must not overwrite each other.
    for (const extension of ["json", "jsonc"]) write(path.join(home(), ".config/opencode/opencode." + extension), { mcp: { [extension]: { type: "local", command: ["bun", extension] } } })
    const found = detectExternalMcp(home())
    const { convertPluginTree } = await import("@codepuppy/kernel")
    const converted = await Promise.all(found.map(config => convertPluginTree(externalMcpCapture(config))))
    expect(found).toHaveLength(2)
    expect(new Set(converted.map(result => result.package.name)).size).toBe(2)
    expect(converted.flatMap(result => result.package.entries.map(entry => entry.sourceName))).toEqual(["json", "jsonc"])
  })
  test("OpenCode detection distinguishes reserved server names, ignores overrides and rejects parse errors", () => {
    const file = path.join(home(), ".config/opencode/opencode.jsonc")
    write(file, '{ "mcp": { "servers": { "type": "local", "command": ["bun"] }, "timeout": { "type": "remote", "url": "https://docs.example.com/mcp" }, "disabled": { "enabled": false }, }, }')
    expect(detectExternalMcp(home()).map(config => config.servers)).toEqual([["servers", "timeout"]])
    write(file, { mcp: { servers: { disabled: { enabled: false } }, disabled: { enabled: false } } })
    expect(detectExternalMcp(home())).toEqual([])
    write(file, '{ "mcp": { "docs": { "type": "local", "command": ["bun"] } }')
    expect(detectExternalMcp(home())).toEqual([])
  })
  test("~/.claude.json 的用户级 MCP 与 OpenCode 两种写法都被发现;捕获树只含 MCP 那一段,凭据转成密钥需求", async () => {
    // ~/.claude.json 实测形状:mcpServers.<name> = { type, command, args, env };同文件里还有与 MCP 无关的大量记录。
    write(path.join(home(), ".claude.json"), { numStartups: 3, projects: { "/work": { history: ["private prompt"] } }, mcpServers: {
      playwright: { type: "stdio", command: "npx", args: ["@playwright/mcp@0.0.40"], env: {} },
      search: { type: "stdio", command: "npx", args: ["-y", "search-mcp@1.0.0"], env: { SEARCH_API_KEY: "sk-live-123" } },
    } })
    write(path.join(home(), ".config", "opencode", "opencode.jsonc"), '{ // OpenCode 2\n "mcp": { "timeout": { "startup": 30000 }, "servers": { "docs": { "type": "remote", "url": "https://docs.example.com/mcp" } } } }')
    const found = detectExternalMcp(home())
    expect(found.map((config) => [config.ecosystem, config.servers])).toEqual([["claude", ["playwright", "search"]], ["opencode", ["docs"]]])
    const { convertPluginTree } = await import("@codepuppy/kernel")
    const claude = externalMcpCapture(found[0]!)
    const bytes = new TextDecoder().decode(await claude.readFile(".mcp.json"))
    expect(bytes).not.toContain("private prompt")
    const converted = await convertPluginTree(claude)
    expect(converted.package.entries.map((entry) => entry.kind + ":" + entry.sourceName)).toEqual(["mcp:playwright", "mcp:search"])
    expect(converted.package.secrets.map((need) => need.label)).toEqual(["SEARCH_API_KEY"])
    expect(new TextDecoder().decode(converted.replacements.get(".mcp.json"))).not.toContain("sk-live-123")
    expect(new TextDecoder().decode(converted.privateCredentials.values().next().value)).toBe("sk-live-123")
    const opencode = await convertPluginTree(externalMcpCapture(found[1]!))
    expect(opencode.package.provider).toBe("opencode")
    expect(opencode.package.entries).toMatchObject([{ kind: "mcp", sourceName: "docs", transport: "http" }])
  })
})

// #1994 §4.2.1:显式导入抽屉 —— 来源只有 Claude Code / Codex;准备失败整批零提交;整批至多一次收敛。
describe("#1994 external import drawer", () => {
  const home = () => path.join(tmp, "home")
  const write = (file: string, value: unknown) => {
    fs.mkdirSync(path.dirname(file), { recursive: true })
    fs.writeFileSync(file, typeof value === "string" ? value : JSON.stringify(value))
  }
  test("Claude Code offers plugins, ~/.claude.json MCP and ~/.claude skills; OpenCode's own config is not an import source; Codex offers ~/.agents skills", async () => {
    write(path.join(home(), ".claude.json"), { mcpServers: { playwright: { type: "stdio", command: "npx", args: ["@playwright/mcp@0.0.40"] } } })
    write(path.join(home(), ".config", "opencode", "opencode.json"), { mcp: { docs: { type: "remote", url: "https://docs.example.com/mcp" } } })
    write(path.join(home(), ".claude", "skills", "graphify", "SKILL.md"), "---\nname: graphify\ndescription: g\n---\n")
    write(path.join(home(), ".agents", "skills", "lint", "SKILL.md"), "---\nname: lint\ndescription: l\n---\n")
    const claude = detectExternalSources(home(), "claude")
    expect(claude.map((draft) => draft.name).sort()).toEqual(["graphify", "playwright"])
    expect(detectExternalSources(home(), "codex").map((draft) => draft.name)).toEqual(["lint"])
    let issued = 0
    const candidates = await discoverExternalCandidates(claude, {
      prepare: async (origin) => ("dir" in origin && origin.dir.includes("graphify") ? undefined : { candidateId: "cand_" + ++issued, name: "playwright", componentCount: 1 }),
      installedNames: () => new Set(["playwright"]),
    })
    expect(candidates).toEqual([{ candidateId: "cand_1", source: "claude", name: "playwright", componentCount: 1, alreadyInstalled: true }])
  })

  const deps = (overrides: Partial<ImportSelectedDeps> = {}) => {
    const calls = { installs: [] as string[], converges: [] as string[][] }
    const base: ImportSelectedDeps = {
      known: (id) => id.startsWith("cand_"),
      validate: async () => "ok",
      install: async (id) => { calls.installs.push(id); return { ok: true, packageId: "pkg_" + id } },
      converge: async (ids) => void calls.converges.push([...ids]),
      revision: () => calls.installs.length,
      ...overrides,
    }
    return { base, calls }
  }
  test("an empty selection succeeds without installing or reloading", async () => {
    const { base, calls } = deps()
    expect(await importSelectedCandidates({ candidateIds: [], scope: { kind: "global" } }, base)).toEqual({ ok: true, packageIds: [], revision: 0 })
    expect(calls).toEqual({ installs: [], converges: [] })
  })
  test("an unknown or unpreparable candidate commits nothing", async () => {
    const unknown = deps()
    expect(await importSelectedCandidates({ candidateIds: ["cand_a", "forged"], scope: { kind: "global" } }, unknown.base)).toEqual({ ok: false, code: "invalid_candidate" })
    expect(unknown.calls.installs).toEqual([])
    const changed = deps({ validate: async (id) => (id === "cand_b" ? "source_changed" : "ok") })
    expect(await importSelectedCandidates({ candidateIds: ["cand_a", "cand_b"], scope: { kind: "global" } }, changed.base)).toEqual({ ok: false, code: "source_changed" })
    expect(changed.calls.installs).toEqual([])
    // R1 #7:任何一个要运行代码授权 ⇒ 整批在提交前拒掉,不先装前几个再报 io。
    const consent = deps({ validate: async (id) => (id === "cand_c" ? "consent_required" : "ok") })
    expect(await importSelectedCandidates({ candidateIds: ["cand_a", "cand_b", "cand_c"], scope: { kind: "global" } }, consent.base)).toEqual({ ok: false, code: "consent_required" })
    expect(consent.calls).toEqual({ installs: [], converges: [] })
  })
  test("selected candidates commit once each and converge once for the whole batch; duplicates are dropped", async () => {
    const { base, calls } = deps()
    expect(await importSelectedCandidates({ candidateIds: ["cand_a", "cand_b", "cand_a"], scope: { kind: "global" } }, base)).toEqual({ ok: true, packageIds: ["pkg_cand_a", "pkg_cand_b"], revision: 2 })
    expect(calls.installs).toEqual(["cand_a", "cand_b"])
    expect(calls.converges).toEqual([["pkg_cand_a", "pkg_cand_b"]])
  })
})

// I-05:Codex 的 config.toml MCP、~/.codex/skills 与已装插件;Claude 独立的命令与助手;项目作用域同时列出项目里的同类来源。
describe("I-05 more import sources", () => {
  const home = () => path.join(tmp, "home")
  const project = () => path.join(tmp, "work")
  const write = (file: string, value: unknown) => {
    fs.mkdirSync(path.dirname(file), { recursive: true })
    fs.writeFileSync(file, typeof value === "string" ? value : JSON.stringify(value))
  }
  const md = (frontmatter: string, body: string) => `---\n${frontmatter}\n---\n${body}\n`
  const captureOf = (draft: ReturnType<typeof detectExternalSources>[number] | undefined) => {
    if (!draft || !("capture" in draft.origin)) throw new Error("expected a captured source")
    return draft.origin.capture
  }
  const text = (bytes: Uint8Array | undefined) => new TextDecoder().decode(bytes)

  test("Codex config.toml: enabled MCP servers become one source; only that table is copied and literal credentials become secret needs", async () => {
    // Table and key names from a real ~/.codex/config.toml; values are test values.
    write(path.join(home(), ".codex", "config.toml"), [
      'model = "gpt-5"', "", '[projects."/work"]', 'trust_level = "trusted"', "",
      '[plugins."github@openai-curated"]', "enabled = false", "",
      "[mcp_servers.playwright]", 'command = "npx"', 'args = ["@playwright/mcp@0.0.40"]', "",
      "[mcp_servers.tide]", 'url = "https://mcp.example.com/mcp"', "", "[mcp_servers.tide.http_headers]", 'Authorization = "Bearer sk-live-456"', "",
      "[mcp_servers.node_repl]", 'command = "node"', 'args = ["repl.js"]', 'env_vars = ["NODE_PATH"]', "startup_timeout_sec = 20", "",
      "[mcp_servers.node_repl.env]", 'SEARCH_API_KEY = "sk-env-789"', "",
      "[mcp_servers.computer-use]", 'command = "computer-use"', "enabled = false", "",
    ].join("\n"))
    const drafts = detectExternalSources(home(), "codex")
    expect(drafts.map((draft) => draft.name)).toEqual(["playwright、tide、node_repl"])
    const capture = captureOf(drafts[0])
    const bytes = text(await capture.readFile(".mcp.json"))
    for (const absent of ["gpt-5", "trusted", "github", "computer-use"]) expect(bytes).not.toContain(absent)
    const { convertPluginTree } = await import("@codepuppy/kernel")
    const converted = await convertPluginTree(capture)
    expect(converted.package.provider).toBe("codex")
    expect(converted.package.entries.map((entry) => entry.kind + ":" + entry.sourceName)).toEqual(["mcp:playwright", "mcp:tide", "mcp:node_repl"])
    expect(converted.package.entries[2]).toMatchObject({ forwardEnvironment: [{ name: "NODE_PATH", source: "local" }], timeouts: { startupMs: 20_000 } })
    expect(converted.package.secrets.map((need) => need.label).sort()).toEqual(["Authorization", "SEARCH_API_KEY"])
    const published = text(converted.replacements.get(".mcp.json"))
    expect(published).not.toContain("sk-live-456")
    expect(published).not.toContain("sk-env-789")
    expect([...converted.privateCredentials.values()].map(text).sort()).toEqual(["sk-env-789", "sk-live-456"])
    write(path.join(home(), ".codex", "config.toml"), "[mcp_servers.broken\ncommand = 1\n")
    expect(detectExternalSources(home(), "codex")).toEqual([])
  })

  test("Codex: ~/.codex/skills beside ~/.agents/skills (same name listed once, system skills skipped) and enabled plugins from the plugin cache", () => {
    write(path.join(home(), ".agents", "skills", "lint", "SKILL.md"), md("name: lint\ndescription: l", "Lint."))
    write(path.join(home(), ".codex", "skills", "lint", "SKILL.md"), md("name: lint\ndescription: l", "Lint."))
    write(path.join(home(), ".codex", "skills", "review", "SKILL.md"), md("name: review\ndescription: r", "Review."))
    write(path.join(home(), ".codex", "skills", ".system", "imagegen", "SKILL.md"), md("name: imagegen\ndescription: i", "Image."))
    write(path.join(home(), ".codex", "config.toml"), '[plugins."github@openai-curated"]\nenabled = true\n\n[plugins."sentry@openai-curated"]\nenabled = false\n\n[plugins."gone@openai-curated"]\nenabled = true\n\n[plugins."../escape@openai-curated"]\nenabled = true\n')
    // Real cache layout: ~/.codex/plugins/cache/<marketplace>/<plugin>/<version>/, sometimes beside a symlink to that version.
    const github = path.join(home(), ".codex", "plugins", "cache", "openai-curated", "github", "0722921d")
    write(path.join(github, ".codex-plugin", "plugin.json"), { name: "github" })
    fs.symlinkSync(github, path.join(path.dirname(github), "latest"))
    write(path.join(home(), ".codex", "plugins", "cache", "openai-curated", "sentry", "1.0.0", ".codex-plugin", "plugin.json"), { name: "sentry" })
    expect(detectExternalSources(home(), "codex").map((draft) => [draft.name, "dir" in draft.origin ? draft.origin.dir : "captured"])).toEqual([
      ["github", github],
      ["lint", path.join(home(), ".agents", "skills", "lint")],
      ["review", path.join(home(), ".codex", "skills", "review")],
    ])
  })

  test("Claude: standalone ~/.claude/commands and ~/.claude/agents are one source each; a file that is an installed plugin's own is not listed again", async () => {
    const plugin = path.join(home(), ".claude", "plugins", "cache", "official", "feature-dev", "1.0.0")
    write(path.join(plugin, "commands", "feature-dev.md"), md("description: Feature", "Build it."))
    write(path.join(home(), ".claude", "plugins", "installed_plugins.json"), { version: 2, plugins: { "feature-dev@claude-plugins-official": [{ scope: "user", installPath: plugin }] } })
    write(path.join(home(), ".claude", "commands", "review.md"), md("description: Review", "Review the diff."))
    write(path.join(home(), ".claude", "commands", "frontend", "component.md"), md("description: Component", "Make a component."))
    fs.symlinkSync(path.join(plugin, "commands", "feature-dev.md"), path.join(home(), ".claude", "commands", "feature-dev.md"))
    write(path.join(home(), ".claude", "agents", "writer.md"), md("name: writer\ndescription: Writes docs", "Write."))
    const drafts = detectExternalSources(home(), "claude")
    expect(drafts.map((draft) => draft.name)).toEqual(["feature-dev", "frontend/component、review", "writer"])
    const { convertPluginTree } = await import("@codepuppy/kernel")
    const commands = await convertPluginTree(captureOf(drafts[1]))
    expect(commands.package.entries.map((entry) => entry.kind + ":" + entry.sourceName)).toEqual(["command:frontend/component", "command:review"])
    const agents = await convertPluginTree(captureOf(drafts[2]))
    expect(agents.package.entries.map((entry) => entry.kind + ":" + entry.sourceName)).toEqual(["agent:writer"])
    expect(new Set([commands.package.name, agents.package.name]).size).toBe(2)
  })

  test("command and agent symlinks are followed only inside their own folder; one pointing outside is never read", async () => {
    const outside = path.join(tmp, "outside")
    write(path.join(outside, "credentials"), "aws_secret_access_key = sk-outside-123\n")
    write(path.join(outside, "nested.md"), md("description: Outside", "sk-outside-123"))
    const commands = path.join(project(), ".claude", "commands")
    const agents = path.join(project(), ".claude", "agents")
    write(path.join(commands, "real.md"), md("description: Real", "Real body."))
    fs.symlinkSync(path.join(commands, "real.md"), path.join(commands, "alias.md"))
    fs.symlinkSync(path.join(outside, "credentials"), path.join(commands, "helper.md"))
    fs.symlinkSync(outside, path.join(commands, "linked"))
    write(path.join(agents, "writer.md"), md("name: writer\ndescription: Writes", "Write."))
    fs.symlinkSync(path.join(outside, "credentials"), path.join(agents, "leak.md"))
    const drafts = detectExternalSources(home(), "claude", project())
    expect(drafts.map((draft) => draft.name)).toEqual(["alias、real", "writer"])
    for (const draft of drafts) {
      const capture = captureOf(draft)
      for (const node of capture.nodes) expect(text(await capture.readFile(node.path))).not.toContain("sk-outside-123")
    }
  })

  test("project scope also lists the project's own sources; a project skill wins over a same-named one in the home folder", () => {
    write(path.join(home(), ".claude", "skills", "graphify", "SKILL.md"), md("name: graphify\ndescription: g", "Home."))
    write(path.join(project(), ".claude", "skills", "graphify", "SKILL.md"), md("name: graphify\ndescription: g", "Project."))
    write(path.join(project(), ".claude", "skills", "notes", "SKILL.md"), md("name: notes\ndescription: n", "Notes."))
    write(path.join(project(), ".claude", "commands", "ship.md"), md("description: Ship", "Ship it."))
    write(path.join(project(), ".claude", "agents", "editor.md"), md("name: editor\ndescription: Edits", "Edit."))
    write(path.join(project(), ".mcp.json"), { mcpServers: { docs: { type: "http", url: "https://docs.example.com/mcp" } } })
    write(path.join(project(), ".codex", "config.toml"), '[mcp_servers.local]\ncommand = "node"\nargs = ["x.js"]\n')
    write(path.join(project(), ".agents", "skills", "proj-lint", "SKILL.md"), md("name: proj-lint\ndescription: p", "Lint."))
    expect(detectExternalSources(home(), "claude").map((draft) => draft.name)).toEqual(["graphify"])
    expect(detectExternalSources(home(), "codex")).toEqual([])
    const claude = detectExternalSources(home(), "claude", project())
    expect(claude.map((draft) => draft.name).sort()).toEqual(["docs", "editor", "graphify", "notes", "ship"])
    expect(claude.find((draft) => draft.name === "graphify")?.origin).toEqual({ dir: path.join(project(), ".claude", "skills", "graphify") })
    expect(detectExternalSources(home(), "codex", project()).map((draft) => draft.name).sort()).toEqual(["local", "proj-lint"])
  })
})
