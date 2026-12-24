// 0.3.7 r2(frames.html#hub-skill-detail、#hub-agent-detail):包里的技能 / 助手详情由包账本条目算出 ——
// 助手的角色设定取条目自己的指令(引擎里它的 system 是空串),文件头不进正文,密钥只留占位,规则按「允许 / 每次询问 / 禁止」。
import { afterEach, expect, test } from "bun:test"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import type { EntryV2 } from "@codepuppy/kernel"
import { decodeHubEntityRef, nativeEntityDetail, packageEntityDetail } from "./hub-entity-detail"
import type { NativeSourceRowV1 } from "../../../ext/host/shared/native-source-view"

const roots: string[] = []
afterEach(() => { for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true }) })

const invocation = (extra: Record<string, unknown> = {}) => ({ fork: false, userInvocable: true, implicitInvocation: true, allowedTools: [], deniedTools: [], arguments: [], argumentSyntax: "claude", paths: [], preloadSkills: [], ...extra })

function packageRow() {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "hub-entity-")))
  roots.push(root)
  fs.mkdirSync(path.join(root, "skills/filing/scripts"), { recursive: true })
  fs.writeFileSync(path.join(root, "skills/filing/SKILL.md"), "---\nname: filing\n---\nbody\n")
  fs.writeFileSync(path.join(root, "skills/filing/scripts/parse.py"), "print(1)\n")
  const skill = {
    id: "s1", kind: "skill", sourcePath: "skills/filing/SKILL.md", sourceName: "filing", directory: "skills/filing",
    instruction: ["---\nname: filing\ndescription: 读财报\n---\n## 步骤\n运行 ", { binding: "skillDir" }, "/scripts/parse.py,令牌 ", { secret: "API_TOKEN" }, "\n"],
    invocation: invocation({ allowedTools: [{ tool: "mcp__market__get_financials" }], availableTools: [{ tool: "Bash", pattern: "python3 *" }] }),
    display: { displayName: "财报速读" }, dependencies: [], mcpDependencies: ["market"],
  }
  const agent = {
    id: "a1", kind: "agent", sourcePath: "agents/analyst.md", sourceName: "analyst",
    instruction: ["---\ndescription: 拆解研究问题\nmodel: sonnet\n---\n## 角色\n你是投研分析师。\n"],
    invocation: invocation({ model: { alias: "sonnet" }, effort: "high", memory: "project", allowedTools: [{ tool: "Read" }], deniedTools: [{ tool: "Bash" }], availableTools: [{ tool: "Read" }, { tool: "Edit" }], preloadSkills: ["filing"] }),
    display: { displayName: "投研分析师" },
  }
  const mcp = { id: "m1", kind: "mcp", sourcePath: ".mcp.json", sourceName: "market", transport: "stdio", command: ["market"], environment: {} }
  return {
    manifest: { id: "package:finance", name: "finance", presentation: { displayName: "Finance", locales: { zh: { displayName: "金融投研" } } } },
    scope: "global" as const, scopeKey: "", root, enabled: true,
    entries: [
      { entry: skill as unknown as EntryV2, hostName: "filing", enabled: true },
      { entry: agent as unknown as EntryV2, hostName: "analyst", enabled: true },
      { entry: mcp as unknown as EntryV2, hostName: "finance-market", enabled: true },
    ],
  }
}

test("package agent detail: role prompt from the entry's own instruction, metadata, rules and preloaded skills", () => {
  const result = packageEntityDetail({ source: "package", kind: "agent", packageId: "package:finance", scopeKey: "", name: "analyst" }, [packageRow()])
  expect(result.ok).toBe(true)
  if (!result.ok) return
  expect(result.detail.body).toBe("## 角色\n你是投研分析师。\n")
  expect(result.detail).toMatchObject({
    kind: "agent", displayName: "投研分析师", shortDescription: "拆解研究问题", enabled: true, model: "sonnet", effort: "high", memory: "project",
    provenance: { kind: "package", packageId: "package:finance", packageName: "金融投研", scopeKey: "" },
    preloadSkills: [{ name: "filing", displayName: "财报速读" }],
  })
  expect(result.detail.rules).toEqual([{ tool: "Read", rule: "allow" }, { tool: "Edit", rule: "ask" }, { tool: "Bash", rule: "deny" }])
})

test("package skill detail: header stripped, bindings and secrets stay placeholders, connector renamed to its host name, bundled files", () => {
  const result = packageEntityDetail({ source: "package", kind: "skill", packageId: "package:finance", scopeKey: "", name: "filing" }, [packageRow()])
  expect(result.ok).toBe(true)
  if (!result.ok) return
  expect(result.detail.body).toBe("## 步骤\n运行 ${CLAUDE_SKILL_DIR}/scripts/parse.py,令牌 {secret:API_TOKEN}\n")
  expect(result.detail).toMatchObject({ displayName: "财报速读", shortDescription: "读财报", command: "/filing", mcpDependencies: ["finance-market"] })
  expect(result.detail.rules).toEqual([{ tool: "mcp__finance-market__get_financials", rule: "allow" }, { tool: "Bash", pattern: "python3 *", rule: "ask" }])
  expect(result.detail.bundledFiles).toEqual([{ path: "scripts/parse.py", bytes: 9 }])
  // 别的包、别的作用域、助手名当技能问:都不存在
  expect(packageEntityDetail({ source: "package", kind: "skill", packageId: "package:finance", scopeKey: "other", name: "filing" }, [packageRow()])).toEqual({ ok: false, reason: "not-found" })
  expect(packageEntityDetail({ source: "package", kind: "skill", packageId: "package:finance", scopeKey: "", name: "analyst" }, [packageRow()])).toEqual({ ok: false, reason: "not-found" })
})

test("renderer refs decode strictly", () => {
  expect(decodeHubEntityRef({ source: "package", kind: "agent", packageId: "p", scopeKey: "", name: "a" })).toEqual({ source: "package", kind: "agent", packageId: "p", scopeKey: "", name: "a" })
  expect(decodeHubEntityRef({ source: "native", kind: "command", file: "/x/a.md", entry: "a" })).toEqual({ source: "native", kind: "command", file: "/x/a.md", entry: "a" })
  expect(decodeHubEntityRef({ source: "native", kind: "plugin", file: "/x/a.js", entry: "a" })).toBeUndefined()
  expect(decodeHubEntityRef({ source: "package", kind: "skill", packageId: "p", name: "a" })).toBeUndefined()
  expect(decodeHubEntityRef(null)).toBeUndefined()
})

const nativeRow = (file: string, kind: "skill" | "agent", entry: string) =>
  ({ file, kind, entry, scope: "global", directoryLabel: "~", desiredState: "enabled", removed: false, applying: false }) as unknown as NativeSourceRowV1
const tmp = () => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "hub-native-")))
  roots.push(root)
  return root
}

test("bundled files: a link out of the skill directory lists nothing outside it, a link cycle stops, nothing is silently capped", () => {
  const root = tmp()
  const outside = path.join(root, "outside")
  fs.mkdirSync(path.join(outside, "secrets"), { recursive: true })
  fs.writeFileSync(path.join(outside, "id_rsa"), "PRIVATE")
  fs.writeFileSync(path.join(outside, "secrets/token.txt"), "TOKEN")
  const skill = path.join(root, "skills/filing")
  fs.mkdirSync(path.join(skill, "deep/a/b/c/d/e/f/g"), { recursive: true })
  fs.writeFileSync(path.join(skill, "SKILL.md"), "---\nname: filing\n---\nbody\n")
  fs.writeFileSync(path.join(skill, "deep/a/b/c/d/e/f/g/leaf.txt"), "x")
  for (let i = 0; i < 205; i++) fs.writeFileSync(path.join(skill, `f${String(i).padStart(3, "0")}.txt`), "y")
  fs.symlinkSync(path.join(outside, "id_rsa"), path.join(skill, "key"))
  fs.symlinkSync(path.join(outside, "secrets"), path.join(skill, "linked"))
  fs.symlinkSync(skill, path.join(skill, "deep/loop"))
  const result = nativeEntityDetail(nativeRow(path.join(skill, "SKILL.md"), "skill", "filing"))
  expect(result.ok).toBe(true)
  if (!result.ok) return
  const listed = result.detail.bundledFiles.map((file) => file.path)
  expect(listed.some((name) => name.startsWith("key") || name.startsWith("linked") || name.includes("loop"))).toBe(false)
  expect(listed).toContain("deep/a/b/c/d/e/f/g/leaf.txt")
  expect(listed.filter((name) => /^f\d{3}\.txt$/.test(name))).toHaveLength(205)
})

test("native detail reads the whole file (no 256 KiB cut) and projects OpenCode 2 permissions and nested permission objects", () => {
  const root = tmp()
  const agent = path.join(root, "agents/reviewer.md")
  fs.mkdirSync(path.dirname(agent), { recursive: true })
  const tail = "末尾一句"
  fs.writeFileSync(agent, [
    "---",
    "description: 审代码",
    "permissions:",
    "  - action: edit",
    '    resource: "*"',
    "    effect: deny",
    "  - action: bash",
    '    resource: "git diff*"',
    "    effect: allow",
    "permission:",
    "  bash:",
    '    "*": ask',
    '    "git status*": allow',
    "  webfetch: deny",
    "---",
    "x".repeat(300 * 1024) + tail,
    "",
  ].join("\n"))
  const result = nativeEntityDetail(nativeRow(agent, "agent", "reviewer"))
  expect(result.ok).toBe(true)
  if (!result.ok) return
  expect(result.detail.body.endsWith(tail + "\n")).toBe(true)
  expect(result.detail.rules).toEqual([
    { tool: "bash", rule: "ask" },
    { tool: "bash", pattern: "git status*", rule: "allow" },
    { tool: "webfetch", rule: "deny" },
    { tool: "edit", rule: "deny" },
    { tool: "bash", pattern: "git diff*", rule: "allow" },
  ])
})
