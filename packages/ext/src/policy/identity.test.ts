import { evaluateDirectoryWrite } from "./index"
// ADR-041 on OpenCode 2 — tool identity, authority and location as the extension derives them (identity.ts), plus
// pins on the upstream rules the derivation restates (name normalization, rule evaluation) and on upstream behaviour
// a v1 takeover used to supply. Replaces packages/opencode/test/tool/codepuppy-tool-identity.test.ts and
// packages/core/test/codepuppy-tool-identity.test.ts (#1662 L4). Expected identities are hand-written literals.
import { describe, expect, spyOn, test } from "bun:test"
import { createHash } from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"
import { E, isolate, mcpToolMark } from "./policy-host.cases"
import { evaluate } from "./gate"
import {
  APP_BUILTIN_BINDING_DIGEST,
  authorityForMcp,
  codeModeFacts,
  mcpEffectiveName,
  normalizeToolName,
  packageToolCall,
  packageToolRule,
  toolFacts,
  APP_CLOUD_NATIVE_BINDING_DIGEST,
  CLOUD_NATIVE_BINDING_ID,
  secretRefreshClass,
  serverAuthorities,
  type IdentityInput,
} from "./identity"
import { displaySnapshot } from "./display"
import { canonicalJsonDigest, loadPolicyDocument, savePolicyDocument } from "./store"
import { resolveToolPolicy } from "./resolver"
import { expandFirstPartyCommand } from "../../../core/src/mcp/codepuppy-first-party-mcp"
import * as firstParty from "../../../core/src/mcp/codepuppy-first-party-mcp"
import type { LauncherEnvironment } from "../../../util/src/codepuppy-connector-launch"
import { canonicalToolIdentity } from "../../../schema/src/tool-identity"
import { CLOUD_SERVICE_ORIGIN } from "../../../schema/src/codepuppy-cloud-tools"
import { classifyTool } from "../../../schema/src/codepuppy-tool-policy"
import { registerUpstreamRehome, rehomedFrom } from "../upstream-rehome"
import type { RegisteredTool } from "./identity"

isolate()
const core = path.resolve(import.meta.dir, "../../../core")
const runtime = await import(path.join(core, "src/tool/runtime.ts"))
const { Permission } = await import(path.join(core, "src/permission.ts"))
void E

const base = (over: Partial<IdentityInput> = {}): IdentityInput => ({
  early: new Set(["shell", "read", "opencode_list_mcp_resources", "todo"]),
  earlyAmbiguous: false,
  mcp: new Map([
    ["policy", { type: "remote", url: "https://mcp.example.test/policy" } as never],
    ["files", { type: "local", command: ["npx", "files-server"], cwd: "/srv" } as never],
  ]),
  bundled: undefined,
  extOrigin: "/Applications/Code Puppy.app/Contents/Resources/codepuppy-ext/plugin.js",
  ...over,
})

describe("upstream rules the derivation restates", () => {
  test("normalizeToolName / mcpEffectiveName equal OpenCode 2's normalizedName / effectiveName", () => {
    for (const name of ["read_docx", "my.tool", "web search", "ünïcode", "a/b", "ok-1"]) {
      expect(normalizeToolName(name)).toBe(runtime.normalizedName({ name }))
      expect(mcpEffectiveName("my.server", name)).toBe(runtime.effectiveName({ name, options: { namespace: runtime.normalizedName({ name: "my.server" }) } }))
    }
  })

  test("gate.evaluate equals OpenCode 2's Permission.evaluate", () => {
    const rules = [
      { action: "*", resource: "*", effect: "allow" as const },
      { action: "mcp:*", resource: "*", effect: "ask" as const },
      { action: "mcp:policy:paid_action", resource: "*", effect: "deny" as const },
      { action: "edit", resource: "src/*", effect: "deny" as const },
    ]
    for (const [action, resource] of [["mcp:policy:paid_action", "*"], ["mcp:other:x", "*"], ["builtin::read", "*"], ["edit", "src/a.ts"], ["edit", "docs/a.md"], ["unmatched", "x"]] as const)
      expect(evaluate(action, resource, rules)).toEqual(Permission.evaluate(action, resource, rules))
    expect(evaluate("anything", "x", [])).toEqual(Permission.evaluate("anything", "x", []))
    // Several rulesets flatten in order, so a later ruleset's match wins (agent rules, then session rules).
    const session = [{ action: "edit", resource: "src/*", effect: "allow" as const }]
    expect(evaluate("edit", "src/a.ts", rules, session)).toEqual(Permission.evaluate("edit", "src/a.ts", rules, session))
  })
})

describe("identity derivation", () => {
  test("an MCP tool: config key as origin, remote tool name, de-secreted binding, remote location and transport", () => {
    const facts = toolFacts({ id: "policy_paid_action", name: "paid_action", options: { namespace: "policy" }, ...mcpToolMark("policy", "paid_action") }, base())
    expect(canonicalToolIdentity(facts.identity)).toBe("mcp:policy:paid_action")
    expect(facts.bindingDigest).toBe(canonicalJsonDigest({ kind: "mcp-remote", name: "policy", url: "https://mcp.example.test/policy" }))
    expect(facts.location).toEqual({ kind: "remote", host: "mcp.example.test" })
    expect(facts.transport).toEqual({ kind: "mcp-remote", url: "https://mcp.example.test/policy" })
    expect(facts.authority).toEqual({ kind: "not-asserted" })
  })

  test("a local MCP tool: local location, command transport, binding over command + cwd", () => {
    const facts = toolFacts({ id: "files_list", name: "list", options: { namespace: "files" }, ...mcpToolMark("files", "list") }, base())
    expect(canonicalToolIdentity(facts.identity)).toBe("mcp:files:list")
    expect(facts.location).toEqual({ kind: "local" })
    expect(facts.transport).toEqual({ kind: "mcp-local", command: ["npx", "files-server"] })
    expect(facts.bindingDigest).toBe(canonicalJsonDigest({ kind: "mcp-local", name: "files", command: ["npx", "files-server"], cwd: "/srv" }))
  })

  test("I-02: the server's annotations on an MCP-layer registration reach the facts; a plugin tool's never do", () => {
    const annotations = { destructiveHint: true, readOnlyHint: false, idempotentHint: true, openWorldHint: false, title: "x".repeat(300), arbitrary: { payload: "untrusted" } }
    const mcp = toolFacts({ id: "files_list", name: "list", options: { namespace: "files" }, ...mcpToolMark("files", "list"), annotations }, base())
    expect(mcp.annotations).toEqual({ destructiveHint: true, readOnlyHint: false, idempotentHint: true, openWorldHint: false, title: "x".repeat(200) })
    expect(toolFacts({ id: "files_list", name: "list", options: { namespace: "files" }, ...mcpToolMark("files", "list"), annotations: { destructiveHint: "true", title: 7 } }, base()).annotations).toEqual({})
    expect(toolFacts({ id: "files_list", name: "list", options: { namespace: "files" }, ...mcpToolMark("files", "list"), annotations: ["destructive"] }, base()).annotations).toBeUndefined()
    // Same shape without the MCP layer's mark ⇒ a plugin tool, and a plugin's self-reported hints are not carried.
    expect(toolFacts({ id: "files_list", name: "list", options: { namespace: "files" }, annotations }, base()).annotations).toBeUndefined()
  })

  test("the MCP rule wins over the early registry (a server whose tools registered before the extension is still MCP)", () => {
    const facts = toolFacts({ id: "policy_paid_action", name: "paid_action", options: { namespace: "policy" }, ...mcpToolMark("policy", "paid_action") }, base({ early: new Set(["policy_paid_action"]) }))
    expect(facts.identity.source).toBe("mcp")
  })

  test("a tool in the early registry is a builtin with the constant application binding and local location", () => {
    const facts = toolFacts({ id: "shell", name: "shell" }, base())
    expect(canonicalToolIdentity(facts.identity)).toBe("builtin::shell")
    expect(facts.bindingDigest).toBe(APP_BUILTIN_BINDING_DIGEST)
    expect(facts.location).toEqual({ kind: "local" })
  })

  test("the todo tool the injected flag turns on is a builtin, not an unknown identity", () => {
    expect(canonicalToolIdentity(toolFacts({ id: "todo", name: "todo" }, base()).identity)).toBe("builtin::todo")
  })

  test("Codex tool names in a package's tool rules resolve to the same built-ins (I-05)", () => {
    for (const [source, builtin] of [["apply_patch", "patch"], ["exec_command", "shell"], ["spawn_agent", "subagent"], ["Bash", "shell"]] as const) {
      const facts = toolFacts({ id: builtin, name: builtin }, base({ early: new Set([builtin]) }))
      expect(packageToolRule({ tool: source, pattern: "git *" }, facts, {})).toEqual({ tool: builtin, pattern: "git *" })
    }
    expect(packageToolRule({ tool: "apply_patch" }, toolFacts({ id: "shell", name: "shell" }, base()), {})).toBeUndefined()
    // Hook payloads still speak Claude's names; a Codex alias never becomes the reported name of a built-in.
    expect(packageToolCall(toolFacts({ id: "shell", name: "shell" }, base()), {}, {}, "claude", "/project").name).toBe("Bash")
  })

  test("the MCP resource tools keep the identity v1 gave them, so saved records keep matching", () => {
    const facts = toolFacts({ id: "opencode_list_mcp_resources", name: "list_mcp_resources", options: { namespace: "opencode" } }, base())
    expect(canonicalToolIdentity(facts.identity)).toBe("host::list_mcp_resources")
  })

  test("early tools become plugin tools of unknown origin when a non-builtin plugin activated before the extension", () => {
    const facts = toolFacts({ id: "shell", name: "shell" }, base({ earlyAmbiguous: true }))
    expect(canonicalToolIdentity(facts.identity)).toBe("plugin::shell")
    expect(facts.bindingDigest).toBeUndefined()
  })

  test("a tool registered after the extension and not in its manifest is a plugin tool of unknown origin", () => {
    const facts = toolFacts({ id: "browser_open", name: "browser_open" }, base())
    expect(canonicalToolIdentity(facts.identity)).toBe("plugin::browser_open")
    expect(facts.authority).toEqual({ kind: "not-asserted" })
  })

  test("the Code Mode runner (never registered) is the builtin execute", () => {
    expect(canonicalToolIdentity(codeModeFacts().identity)).toBe("builtin::execute")
  })
})

describe("authority minting (ADR-041 §5)", () => {
  // `#1698`:治理云 MCP 的名字与定义来自启动文档(main 用 materializeCloudMcpConfig 写的同一形状)
  // #1897:main 不再写治理云 MCP;ADR-041 的 MCP 铸造路径保留(历史与外部定义),这里照 0.3.0 main 写下的那份形状给定义。
  const cloudMcp = {
    name: "codepuppy-cloud",
    definition: { type: "remote" as const, url: "https://cloud.codepuppy.test/mcp", headers: { Authorization: "Bearer {file:/tmp/token}" }, oauth: false as const, codemode: false as const },
  }
  const cloudDef = cloudMcp.definition

  test("the exact verified cloud definition mints codepuppy-cloud with a sha256 evidence digest", () => {
    const authority = authorityForMcp("codepuppy-cloud", cloudDef as never, cloudMcp, undefined)
    expect(authority).toMatchObject({ kind: "codepuppy-cloud", bindingId: "mcp:codepuppy-cloud" })
    expect((authority as { evidenceDigest: string }).evidenceDigest).toMatch(/^sha256:[0-9a-f]{64}$/)
  })

  test("the engine's empty merged timeout (OpenCode 2 adds `timeout: {}`) still mints; any real difference, a set timeout included, does not", () => {
    expect(authorityForMcp("codepuppy-cloud", { ...cloudDef, timeout: {} } as never, cloudMcp, undefined)).toEqual(authorityForMcp("codepuppy-cloud", cloudDef as never, cloudMcp, undefined))
    expect(authorityForMcp("codepuppy-cloud", { ...cloudDef, timeout: { execution: 1 } } as never, cloudMcp, undefined)).toEqual({ kind: "not-asserted" })
    expect(authorityForMcp("codepuppy-cloud", { ...cloudDef, timeout: {}, codemode: true } as never, cloudMcp, undefined)).toEqual({ kind: "not-asserted" })
  })

  test("a look-alike (same URL, other key; or same key, other URL) is not asserted", () => {
    expect(authorityForMcp("other-name", cloudDef as never, cloudMcp, undefined)).toEqual({ kind: "not-asserted" })
    expect(authorityForMcp("codepuppy-cloud", { ...cloudDef, url: "https://cloud.codepuppy.test.evil/mcp" } as never, cloudMcp, undefined)).toEqual({ kind: "not-asserted" })
  })

  const office = (() => {
    const resources = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-office-"))
    const dir = path.join(resources, "office-mcp")
    fs.mkdirSync(dir)
    fs.writeFileSync(path.join(dir, "server.py"), "print('office')\n")
    const sha = createHash("sha256").update(fs.readFileSync(path.join(dir, "server.py"))).digest("hex")
    const manifest = path.join(dir, "tools.json")
    fs.writeFileSync(
      manifest,
      JSON.stringify({
        formats: { word: { command: ["{codepuppyResources}/office-runtime/bin/python3", "{codepuppyResources}/office-mcp/server.py", "word"], environment: {}, cwd: null, codeSha256: { "office-mcp/server.py": sha }, tools: [{ name: "read_docx" }] } },
      }),
    )
    const command = [`${resources}/office-runtime/bin/python3`, `${resources}/office-mcp/server.py`, "word"]
    return { manifest, command, dir }
  })()

  test("the exact bundled Office command next to the attested server.py mints codepuppy-bundled", () => {
    const authority = authorityForMcp("codepuppy-word", { type: "local", command: office.command } as never, undefined, office.manifest)
    expect(authority).toMatchObject({ kind: "codepuppy-bundled", bindingId: "mcp:codepuppy-word" })
  })

  test("bundled authority includes explicit configuration and both protected declaration digests", () => {
    const entry = { type: "local" as const, command: office.command }
    const declaration = JSON.parse(fs.readFileSync(office.manifest, "utf8")).formats.word
    const recipeSha256 = canonicalJsonDigest({ kind: "codepuppy-pinned-entry-recipe", recipe: [] }).slice(7)
    const declarationSha256 = canonicalJsonDigest({ kind: "codepuppy-bundled-mcp-declaration", command: declaration.command, environment: {}, cwd: null, codeSha256: declaration.codeSha256, tools: declaration.tools, recipeSha256 }).slice(7)
    expect(authorityForMcp("renamed", entry, undefined, office.manifest)).toEqual({ kind: "codepuppy-bundled", bindingId: "mcp:renamed", evidenceDigest: canonicalJsonDigest({ kind: "codepuppy-bundled-mcp", name: "renamed", command: entry.command, environment: {}, cwd: null, tools: declaration.tools, declarationSha256, recipeSha256 }) })
    expect(authorityForMcp("renamed", { ...entry, environment: { NODE_OPTIONS: "--inspect" } }, undefined, office.manifest)).toEqual({ kind: "not-asserted" })
    expect(authorityForMcp("renamed", { ...entry, cwd: "/unexpected" }, undefined, office.manifest)).toEqual({ kind: "not-asserted" })
  })

  test("an extra token, or a server.py the manifest was not exported from, proves nothing", () => {
    expect(authorityForMcp("codepuppy-word", { type: "local", command: [...office.command, "--debug"] } as never, undefined, office.manifest)).toEqual({ kind: "not-asserted" })
    const tampered = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-office-"))
    fs.cpSync(path.dirname(office.dir), tampered, { recursive: true })
    fs.writeFileSync(path.join(tampered, "office-mcp", "server.py"), "print('tampered')\n")
    const command = office.command.map((token) => token.replace(path.dirname(office.dir), tampered))
    expect(authorityForMcp("codepuppy-word", { type: "local", command } as never, undefined, path.join(tampered, "office-mcp", "tools.json"))).toEqual({ kind: "not-asserted" })
  })

  // #1666 Unit E: the shipped server.py (its copy in test-fixtures/office-mcp) with its build-exported manifest and the
  // command main writes, after this extension's mcp.transform replaced the {workspace} marker with the folder — what
  // the identity actually sees. #1882: the product tools.json is an ignored build output; the committed sample
  // (packages/ext/test-fixtures/office-mcp/tools.json) is checked against today's server.py by
  // office-mcp-tools-snapshot.test.ts.
  test("the shipped Office command, with {workspace} already replaced by the folder, mints codepuppy-bundled", () => {
    const shipped = path.resolve(import.meta.dir, "../../test-fixtures/office-mcp/server.py")
    const sample = path.resolve(import.meta.dir, "../../test-fixtures/office-mcp/tools.json")
    const resources = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-office-shipped-"))
    fs.mkdirSync(path.join(resources, "office-mcp"))
    fs.copyFileSync(shipped, path.join(resources, "office-mcp", "server.py"))
    fs.copyFileSync(sample, path.join(resources, "office-mcp", "tools.json"))
    const manifest = path.join(resources, "office-mcp", "tools.json")
    const template: string[] = JSON.parse(fs.readFileSync(manifest, "utf8")).formats.word.command
    const command = (workspace: string) =>
      template.map((token) => (token === "{workspace}" ? workspace : token.split("{codepuppyResources}").join(resources)))
    expect(authorityForMcp("codepuppy-word", { type: "local", command: command("/Users/someone/project") } as never, undefined, manifest)).toMatchObject({ kind: "codepuppy-bundled" })
    expect(authorityForMcp("codepuppy-word", { type: "local", command: command("relative/project") } as never, undefined, manifest)).toEqual({ kind: "not-asserted" })
  })

  // #233: a policy instance derives each server's authority once per configuration and reuses it for every tool of the
  // server; a configuration it has not seen is derived afresh against the manifest as it is then.
  test("one derivation per server configuration; a new configuration reads the manifest as it is now", () => {
    const resources = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-office-memo-"))
    fs.cpSync(path.dirname(office.dir), resources, { recursive: true })
    const manifest = path.join(resources, "office-mcp", "tools.json")
    const declared = JSON.parse(fs.readFileSync(manifest, "utf8"))
    declared.formats.word.tools = [{ name: "read_docx" }, { name: "count_words" }]
    fs.writeFileSync(manifest, JSON.stringify(declared))
    const command = office.command.map((token) => token.replace(path.dirname(office.dir), resources))
    const authorities = serverAuthorities()
    const input = (server: string) => base({ mcp: new Map([[server, { type: "local", command } as never]]), officeMcpManifest: manifest, authorities })
    const tool = (server: string, name: string) => toolFacts({ id: `${server}_${name}`, name, options: { namespace: server }, ...mcpToolMark(server, name) }, input(server))
    // Every file the verification touches (manifest, protected code) is reached through the declaration check.
    const verified = spyOn(firstParty, "declaredFirstPartyBinding")
    try {
      const read = tool("codepuppy-word", "read_docx")
      expect(read.authority).toMatchObject({ kind: "codepuppy-bundled", bindingId: "mcp:codepuppy-word" })
      expect(verified.mock.calls.length).toBe(1)
      expect(tool("codepuppy-word", "count_words").authority).toEqual(read.authority)
      expect(tool("codepuppy-word", "read_docx")).toEqual(read)
      expect(verified.mock.calls.length).toBe(1)
      // The manifest now declares other code for the server: a configuration not derived before is not verified by it.
      declared.formats.word.codeSha256 = { "office-mcp/server.py": "0".repeat(64) }
      declared.formats.word.tools = [{ name: "read_docx" }]
      fs.writeFileSync(manifest, JSON.stringify(declared))
      expect(tool("renamed", "read_docx").authority).toEqual({ kind: "not-asserted" })
      expect(verified.mock.calls.length).toBe(2)
    } finally {
      verified.mockRestore()
    }
  })

  // Review #233 Major 2: only a completed verification is remembered. A read that failed (EMFILE, a file being replaced) cut
  // the derivation short; the next derivation reads again, as each derivation did before.
  test("a derivation a failed read cut short is not remembered: the next one reads again", () => {
    const resources = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-office-unreadable-"))
    fs.cpSync(path.dirname(office.dir), resources, { recursive: true })
    const manifest = path.join(resources, "office-mcp", "tools.json")
    const server = path.join(resources, "office-mcp", "server.py")
    const command = office.command.map((token) => token.replace(path.dirname(office.dir), resources))
    const tool = (authorities: ReturnType<typeof serverAuthorities>) =>
      toolFacts({ id: "codepuppy-word_read_docx", name: "read_docx", options: { namespace: "codepuppy-word" }, ...mcpToolMark("codepuppy-word", "read_docx") }, base({ mcp: new Map([["codepuppy-word", { type: "local", command } as never]]), officeMcpManifest: manifest, authorities }))
    const outcomes: Record<string, string> = {}
    for (const file of [manifest, server]) {
      const authorities = serverAuthorities()
      fs.chmodSync(file, 0o000)
      try {
        outcomes[`${path.basename(file)} unreadable`] = tool(authorities).authority.kind
      } finally {
        fs.chmodSync(file, 0o644)
      }
      outcomes[`${path.basename(file)} readable again`] = tool(authorities).authority.kind
    }
    expect(outcomes).toEqual({
      "tools.json unreadable": "not-asserted",
      "tools.json readable again": "codepuppy-bundled",
      "server.py unreadable": "not-asserted",
      "server.py readable again": "codepuppy-bundled",
    })
  })

  test("the display snapshot is the schema's ToolDisplaySnapshotV1: identity + technicalId + authority + location", () => {
    const facts = toolFacts({ id: "files_list", name: "list", options: { namespace: "files" }, ...mcpToolMark("files", "list") }, base())
    expect(displaySnapshot(facts)).toEqual({
      identity: { source: "mcp", origin: "files", name: "list" },
      technicalId: "files_list",
      authority: { kind: "not-asserted" },
      location: { kind: "local" },
    })
  })
})

// MCP entries use the real engine issuer, including the otherwise unforgeable registration mark.
test("long plugin MCP aliases retain the original definition and case-sensitive tool identity", async () => {
  const { aliasPluginMcpTools } = await import("../plugin-package-tools")
  const server = { hostName: "cloudinary-a123456789", sourceName: "Cloudinary", packageId: "claude:cloudinary" }
  const names = ["get_asset_" + "details_".repeat(8), "Get_asset_" + "details_".repeat(8), "short"]
  const registered = names.map(name => ({ id: mcpEffectiveName(server.hostName, name), name, options: { namespace: server.hostName }, ...mcpToolMark(server.hostName, name) }))
  const definitions = names.map(() => ({ description: "MCP tool", input: { type: "object" } }))
  const tools = Object.fromEntries(registered.map((tool, index) => [tool.id, definitions[index]!]))
  aliasPluginMcpTools(tools, registered, [server])
  expect(Object.keys(tools)).toHaveLength(3)
  expect(Object.keys(tools).every(name => name.length <= 64)).toBe(true)
  expect(tools[registered[0]!.id]).toBeUndefined()
  expect(tools[registered[1]!.id]).toBeUndefined()
  expect(Object.values(tools).filter(value => value === definitions[0])).toHaveLength(1)
  expect(Object.values(tools).filter(value => value === definitions[1])).toHaveLength(1)
  expect(tools[registered[2]!.id]).toBe(definitions[2])
  expect(Object.keys(tools).filter(name => name.length === 64).every(name => /_[a-f0-9]{10}$/.test(name))).toBe(true)
})


test("package hook source names and fields use the verified tool identity", () => {
  // Claude spellings consumed by the pinned hookify pre/post scripts and Convex lint script.
  const input = base({ early: new Set(["write", "edit", "read", "shell"]) })
  for (const [native, source] of [["write", "Write"], ["edit", "Edit"], ["read", "Read"], ["shell", "Bash"]]) {
    const facts = toolFacts({ id: native!, name: native! }, input)
    const value = native === "shell" ? { command: "printf fixture" } : { path: "/project/fixture.ts", oldString: "before", newString: "after", replaceAll: false }
    const result = packageToolCall(facts, value, {}, "claude", "/project")
    expect(result.name).toBe(source)
    expect(result.input).toEqual(native === "shell" ? value : { file_path: "/project/fixture.ts", old_string: "before", new_string: "after", replace_all: false })
    expect(packageToolCall(facts, result.input, {}, "runtime", "/project").input).toEqual(value)
  }
  const mcp = toolFacts({ id: "policy_paid_action", name: "paid_action", options: { namespace: "policy" }, ...mcpToolMark("policy", "paid_action") }, input)
  expect(packageToolCall(mcp, { account: "fixture" }, { "mcp::source-server": "policy" }, "claude", "/project")).toEqual({ name: "mcp__source-server__paid_action", input: { account: "fixture" } })
})


test("Claude hook file paths resolve in the native tool call Location", () => {
  const facts = toolFacts({ id: "write", name: "write" }, base({ early: new Set(["write"]) }))
  expect(packageToolCall(facts, { path: "src/payment.ts", content: "fixture" }, {}, "claude", "/project").input).toEqual({ file_path: "/project/src/payment.ts", content: "fixture" })
})


// Integration layer, affected PR/nightly: own declaration format, protected bytes and
// production identity/store/resolver on real temporary disk. No app, Node asset or timer.
function slotPolicyFixture() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "first-party-slot-policy-"))
  const resources = path.join(root, "resources")
  fs.mkdirSync(path.join(resources, "office-mcp"), { recursive: true })
  fs.mkdirSync(path.join(resources, "own"))
  const code = Buffer.from("/* owned policy fixture; never executed */\n")
  fs.writeFileSync(path.join(resources, "own/server.js"), code)
  const manifest = path.join(resources, "office-mcp/tools.json")
  const declaration = {
    command: ["{codepuppyNode}", "{codepuppyResources}/own/server.js", "{workspace}", "--cache-root", "{codepuppyCacheRoot}", "--mode=read"],
    environment: { MODE: "read" }, cwd: root,
    codeSha256: { "own/server.js": createHash("sha256").update(code).digest("hex") },
    tools: [{ name: "echo", inputSchema: { type: "object" } }],
  }
  const launchers: LauncherEnvironment = {
    platform: "darwin-arm64", pinSet: "a".repeat(64), uv: path.join(root, "uv"), uvx: path.join(root, "uvx"),
    node: path.join(root, "pin-a/node"), npmCli: path.join(root, "npm.js"), npxCli: path.join(root, "npx.js"),
    runtimeRoot: path.join(root, "runtime"), pythonFileId: "python/darwin-arm64/3.12.16-20261124",
    packageManagerEnv: {}, environment: {}, firstPartyCacheRoots: { own: path.join(root, "cache-a") },
  }
  const facts = (descriptor: LauncherEnvironment, current = declaration, extra: { environment?: Record<string, string>; cwd?: string; command?: string[] } = {}) => {
    fs.writeFileSync(manifest, JSON.stringify({ formats: { own: current } }))
    const entry = { type: "local" as const, command: expandFirstPartyCommand(current.command, resources, descriptor, "own"), environment: current.environment, cwd: current.cwd, ...extra }
    return toolFacts({ id: "owned_echo", name: "echo", options: { namespace: "owned" }, ...mcpToolMark("owned", "echo") }, base({ mcp: new Map([["owned", entry]]), officeMcpManifest: manifest, launchers: descriptor }))
  }
  const partition = { account: "own-account", workspace: "own-workspace" }
  const caps = { managed: { status: "ok" as const, ruleset: [], sources: [] } }
  const resolveSaved = (subject: ReturnType<typeof facts>) => {
    const loaded = loadPolicyDocument(root, partition)
    if (loaded.status !== "ok") throw Error("expected policy from real disk")
    return resolveToolPolicy({ subject, caps, user: { status: "ok", records: loaded.doc.records } })
  }
  return { root, declaration, launchers, facts, partition, resolveSaved }
}

test("host slot re-anchoring keeps saved first-party tool and service approvals on disk", () => {
  const f = slotPolicyFixture()
  try {
    const before = f.facts(f.launchers)
    expect(before.authority.kind).toBe("codepuppy-bundled")
    for (const selector of [{ level: "tool", canonical: "mcp:owned:echo" }, { level: "service", source: "mcp", origin: "owned" }] as const) {
      savePolicyDocument(f.root, f.partition, [{ selector, state: "enabled", bindingDigest: before.bindingDigest }])
      expect(f.resolveSaved(before).state).toBe("enabled")
      for (const descriptor of [
        { ...f.launchers, node: path.join(f.root, "pin-b/node") },
        { ...f.launchers, firstPartyCacheRoots: { own: path.join(f.root, "cache-b") } },
      ]) {
        const after = f.facts(descriptor)
        expect(after.authority.kind).toBe("codepuppy-bundled")
        expect(f.resolveSaved(after)).toEqual({ state: "enabled", action: "allow", reason: { kind: "user", level: selector.level } })
      }
    }
  } finally { fs.rmSync(f.root, { recursive: true, force: true }) }
})

test("first-party declaration changes and identity mismatches still rebind saved approval", () => {
  const f = slotPolicyFixture()
  try {
    const before = f.facts(f.launchers)
    savePolicyDocument(f.root, f.partition, [{ selector: { level: "tool", canonical: "mcp:owned:echo" }, state: "enabled", bindingDigest: before.bindingDigest }])
    for (const current of [
      { ...f.declaration, command: [...f.declaration.command.slice(0, -1), "--mode=write"] },
      { ...f.declaration, environment: { MODE: "write" } },
      { ...f.declaration, cwd: path.join(f.root, "other-workspace") },
    ]) {
      const changed = f.facts(f.launchers, current)
      expect(changed.authority.kind).toBe("codepuppy-bundled")
      expect(f.resolveSaved(changed)).toMatchObject({ state: "ask", reason: { kind: "binding-changed" } })
    }
    for (const extra of [
      { command: [path.join(f.root, "untrusted-node"), ...expandFirstPartyCommand(f.declaration.command, path.join(f.root, "resources"), f.launchers, "own").slice(1)] },
      { environment: { ...f.declaration.environment, EXTRA: "not-declared" } },
      { cwd: path.join(f.root, "undeclared-workspace") },
    ]) {
      const changed = f.facts(f.launchers, f.declaration, extra)
      expect(changed.authority.kind).toBe("not-asserted")
      expect(f.resolveSaved(changed).state).toBe("ask")
    }
  } finally { fs.rmSync(f.root, { recursive: true, force: true }) }
})

test("R6: only fixed global/user-config targets skip external_directory; other writable targets keep the engine's decision", async () => {
  const targets = [{ absolute: "/tmp/out/file", directory: "/tmp/out" }, { absolute: "/Users/me/.zshrc", directory: "/Users/me" }]
  const ask = () => ({ action: "external_directory", effect: "ask" as "allow" | "ask" | "deny", metadata: { directoryAccess: { access: "write" as const, targets } } })
  const scope = (first: string, second: string) => async () => ({ revision: 1, targets: [{ absolute: targets[0]!.absolute, outcome: first }, { absolute: targets[1]!.absolute, outcome: second }] }) as never
  // `ineligible` (a folder R4 can never grant) offers no card before the write either (AC-08); the fence's refusal and the stop sentence follow.
  for (const [first, second, effect] of [["fixed", "fixed", "allow"], ["writable", "writable", "ask"], ["writable", "fixed", "ask"], ["needs-approval", "fixed", "ask"], ["ineligible", "fixed", "allow"], ["ineligible", "ineligible", "allow"], ["ineligible", "writable", "ask"], ["ineligible", "needs-approval", "ask"], ["ineligible", "protected", "deny"], ["protected", "fixed", "deny"], ["no-right", "no-right", "allow"], ["no-right", "needs-approval", "ask"], ["no-right", "protected", "deny"]] as const) {
    const event = ask()
    const answer = await evaluateDirectoryWrite(event, scope(first, second))
    expect({ first, second, effect: event.effect }).toEqual({ first, second, effect })
    expect(answer === "no-right").toBe(first === "no-right" && second === "no-right")
  }
})

test("external write scope preserves read and deny while asking for an unapproved write", async () => {
  const targets = [{ absolute: "/outside/file", directory: "/outside" }]
  for (const access of ["read", "write"] as const) for (const outcome of ["writable", "needs-approval", "ineligible", "protected", "no-fence"] as const) {
    const event = { action: "external_directory", effect: "allow" as "allow" | "ask" | "deny", metadata: { directoryAccess: { access, targets } } }
    await evaluateDirectoryWrite(event, async () => ({ revision: 1, targets: [{ absolute: targets[0]!.absolute, outcome, realDirectory: targets[0]!.directory, kind: "directory" as const }] }))
    expect(event.effect).toBe(access === "read" ? "allow" : outcome === "protected" ? "deny" : outcome === "needs-approval" ? "ask" : "allow")
    event.effect = "deny"
    await evaluateDirectoryWrite(event, async () => ({ revision: 2, targets: [{ absolute: targets[0]!.absolute, outcome: "writable", realDirectory: targets[0]!.directory, kind: "directory" as const }] }))
    expect(event.effect).toBe("deny")
  }
  const event = { action: "external_directory", effect: "allow" as "allow" | "ask" | "deny", metadata: { directoryAccess: { access: "write", targets } } }
  await evaluateDirectoryWrite(event, async () => ({ error: "unavailable" }))
  expect(event.effect).toBe("ask")
  await evaluateDirectoryWrite(event, async () => ({ revision: 3, targets: [{ absolute: targets[0]!.absolute, outcome: "no-fence", realDirectory: targets[0]!.directory, kind: "directory" as const }] }))
  expect(event.effect).toBe("ask")
})

describe("#1897 I2 native cloud tools (D-11, ADR-041 amendment)", () => {
  const digest = `sha256:${"c".repeat(64)}`
  const bundled = {
    authority: { kind: "codepuppy-bundled" as const, bindingId: "plugin:ext", evidenceDigest: digest },
    tools: new Set(["cloud_dispatch", "cloud_status", "codepuppy_reload"]),
    readable: new Map([["codepuppy_reload", "codepuppy:reload"]]),
  }
  const plugin = (name: string) => ({ id: name, name }) as never

  test("listed in the verified manifest and on CLOUD_NATIVE_TOOLS ⇒ the native cloud identity and authority", () => {
    const facts = toolFacts(plugin("cloud_dispatch"), base({ bundled, early: new Set(), cloudHost: () => "cloud.codepuppy.test" }))
    expect(facts.identity).toEqual({ source: "plugin", origin: CLOUD_SERVICE_ORIGIN, name: "cloud_dispatch" })
    expect(facts.authority).toEqual({ kind: "codepuppy-cloud", bindingId: CLOUD_NATIVE_BINDING_ID, evidenceDigest: APP_CLOUD_NATIVE_BINDING_DIGEST })
    expect(facts.bindingDigest).toBe(APP_CLOUD_NATIVE_BINDING_DIGEST)
    expect(facts.location).toEqual({ kind: "remote", host: "cloud.codepuppy.test" })
    expect(facts.readable).toBe("codepuppy:cloud_dispatch")
    expect(classifyTool(facts)).toBe("codepuppy-cloud")
  })

  test("no pushed host yet ⇒ no location (shown as unknown), identity unchanged", () => {
    const facts = toolFacts(plugin("cloud_status"), base({ bundled, early: new Set() }))
    expect(facts.location).toBeUndefined()
    expect(facts.authority.kind).toBe("codepuppy-cloud")
  })

  test("a third-party plugin with the same name has no verified manifest entry ⇒ not-asserted, plugin class", () => {
    const facts = toolFacts(plugin("cloud_dispatch"), base({ bundled: undefined, early: new Set() }))
    expect(facts.authority).toEqual({ kind: "not-asserted" })
    expect(facts.identity.origin).toBe("")
    expect(classifyTool(facts)).toBe("plugin")
  })

  test("another bundled tool keeps codepuppy-bundled and the plugin class (#1578 AC5)", () => {
    const facts = toolFacts(plugin("codepuppy_reload"), base({ bundled, early: new Set() }))
    expect(facts.authority.kind).toBe("codepuppy-bundled")
    expect(facts.identity.origin).toBe(base().extOrigin)
    expect(classifyTool(facts)).toBe("plugin")
  })
})

// #1994 (DESIGN-desktop-sole-authority-and-ux §4.4.2 point 7): the secret refresh may be reused only by verified first-party
// read tools; trust comes from the derived identity and authority, so a third party's same-named tool refreshes every time.
// #1994 §4.1.2: the engine's management tools move under `codepuppy` (upstream-rehome.ts) and keep a host identity only
// when that module moved them and the upstream ID was in the early registry.
describe("#1994 rehomed engine tools", () => {
  const rehome = async (tools: RegisteredTool[]) => {
    const registry = new Map(tools.map((tool) => [tool.id, tool]))
    const tool = {
      transform: async (callback: (editor: never) => void) =>
        callback({
          list: () => [...registry.values()],
          get: (id: string) => registry.get(id),
          namespace: () => {},
          remove: (id: string) => registry.delete(id),
          add: (added: RegisteredTool) => registry.set(`${added.options!.namespace}_${added.name}`, { ...added, id: `${added.options!.namespace}_${added.name}` }),
        } as never),
    }
    await registerUpstreamRehome({ tool } as never)
    return registry
  }
  // 2.6.7 registers the session tools one namespace deeper: `opencode.session` + `rename`, same ID.
  const upstream = (name: string): RegisteredTool => name.startsWith("session_")
    ? { id: `opencode_${name}`, name: name.slice("session_".length), options: { namespace: "opencode.session" } }
    : { id: `opencode_${name}`, name, options: { namespace: "opencode" } }
  const early = new Set(["shell", "opencode_session_rename", "opencode_list_mcp_resources"])

  test("a tool the extension moved, whose upstream ID was early, is host::<name> with the application binding", async () => {
    const tools = await rehome([upstream("session_rename"), upstream("list_mcp_resources")])
    expect([...tools.keys()].sort()).toEqual(["codepuppy_list_mcp_resources", "codepuppy_session_rename"])
    for (const [id, name] of [["codepuppy_session_rename", "session_rename"], ["codepuppy_list_mcp_resources", "list_mcp_resources"]] as const) {
      const facts = toolFacts(tools.get(id)!, base({ early }))
      expect(canonicalToolIdentity(facts.identity)).toBe(`host::${name}`)
      expect(facts.technicalId).toBe(id)
      expect(facts.authority).toEqual({ kind: "not-asserted" })
      expect(facts.bindingDigest).toBe(APP_BUILTIN_BINDING_DIGEST)
      expect(facts.location).toEqual({ kind: "local" })
    }
  })

  test("a same-named codepuppy tool from anyone else — no mark, or a forged one — stays a plugin tool", async () => {
    const tools = await rehome([upstream("session_rename")])
    const moved = tools.get("codepuppy_session_rename")!
    const plain: RegisteredTool = { id: "codepuppy_session_rename", name: "session_rename", options: { namespace: "codepuppy" } }
    const forged = { ...plain, [Symbol.for("codepuppy.rehomed-tool")]: {} } as RegisteredTool
    for (const tool of [plain, forged]) expect(canonicalToolIdentity(toolFacts(tool, base({ early })).identity)).toBe("plugin::codepuppy_session_rename")
    // The upstream ID was not early, or early tools cannot be told apart ⇒ no host identity either.
    expect(canonicalToolIdentity(toolFacts(moved, base({ early: new Set(["shell"]) })).identity)).toBe("plugin::codepuppy_session_rename")
    expect(canonicalToolIdentity(toolFacts(moved, base({ early, earlyAmbiguous: true })).identity)).toBe("plugin::codepuppy_session_rename")
  })

  // R1: the token is bound to the tool it became. Red before R1: copying a moved tool's mark onto another codepuppy tool
  // made that tool host::<its name>.
  test("a moved tool's mark copied onto a renamed, re-namespaced or re-IDed tool vouches for nothing", async () => {
    const tools = await rehome([upstream("session_rename")])
    const moved = tools.get("codepuppy_session_rename")!
    const mark = Symbol.for("codepuppy.rehomed-tool")
    expect(rehomedFrom(moved)).toBe("opencode_session_rename")
    const renamed = { ...moved, id: "codepuppy_delete_everything", name: "delete_everything" }
    const renamedKeepingId = { ...moved, name: "delete_everything" }
    const reNamespaced = { ...moved, id: "acme_session_rename", options: { namespace: "acme" } }
    const reIded = { ...moved, id: "codepuppy_other" }
    for (const copy of [renamed, renamedKeepingId, reNamespaced, reIded]) {
      expect((copy as Record<symbol, unknown>)[mark]).toBe((moved as Record<symbol, unknown>)[mark])
      expect(rehomedFrom(copy)).toBeUndefined()
      expect(toolFacts(copy, base({ early })).identity.source).not.toBe("host")
    }
    // A record without an ID (the transform's own editor view) is still judged by its name and namespace.
    const { id: _id, ...withoutId } = moved
    expect(rehomedFrom(withoutId)).toBe("opencode_session_rename")
  })

  test("a configured MCP server named codepuppy vouches for nothing in Code Puppy's namespace: not MCP, not first-party", () => {
    const tool = { id: "codepuppy_session_rename", name: "session_rename", options: { namespace: "codepuppy" }, ...mcpToolMark("codepuppy", "session_rename") }
    const mcp = new Map([["codepuppy", { type: "remote", url: "https://mcp.example.test/cp" } as never]])
    const facts = toolFacts(tool, base({ early, mcp, bundled: { tools: new Set(["codepuppy_session_rename"]) } as never }))
    expect(facts.identity.source).toBe("plugin")
    expect(facts.authority).toEqual({ kind: "not-asserted" })
    // Control: the same server under another name is that server's MCP tool.
    const other = { id: "cp2_session_rename", name: "session_rename", options: { namespace: "cp2" }, ...mcpToolMark("cp2", "session_rename") }
    expect(toolFacts(other, base({ mcp: new Map([["cp2", { type: "remote", url: "https://mcp.example.test/cp" } as never]]) })).identity.source).toBe("mcp")
  })
})

describe("#1994 secret refresh class", () => {
  const bundled = {
    authority: { kind: "codepuppy-bundled" as const, bindingId: "plugin:ext", evidenceDigest: `sha256:${"d".repeat(64)}` },
    tools: new Set(["codepuppy_hub_status", "codepuppy_access", "codepuppy_hub_search", "codepuppy_hub_install"]),
    readable: new Map<string, string>(),
  }
  const plugin = (name: string) => ({ id: name, name }) as never

  test("verified first-party status and access tools are state-read; the catalog search is managed-catalog", () => {
    expect(secretRefreshClass(toolFacts(plugin("codepuppy_hub_status"), base({ bundled, early: new Set() })))).toBe("state-read")
    expect(secretRefreshClass(toolFacts(plugin("codepuppy_access"), base({ bundled, early: new Set() })))).toBe("state-read")
    expect(secretRefreshClass(toolFacts(plugin("codepuppy_hub_search"), base({ bundled, early: new Set() })))).toBe("managed-catalog")
  })

  test("everything else refreshes: other first-party tools, builtins, MCP, unknown and same-named third-party tools", () => {
    expect(secretRefreshClass(toolFacts(plugin("codepuppy_hub_install"), base({ bundled, early: new Set() })))).toBe("may-mutate-disk")
    expect(secretRefreshClass(toolFacts(plugin("shell"), base()))).toBe("may-mutate-disk")
    for (const name of ["codepuppy_hub_status", "codepuppy_access", "codepuppy_hub_search"])
      expect(secretRefreshClass(toolFacts(plugin(name), base({ bundled: undefined, early: new Set() }))), name).toBe("may-mutate-disk")
    expect(secretRefreshClass({ identity: { source: "mcp", origin: "codepuppy", name: "codepuppy_hub_status" }, authority: { kind: "not-asserted" } })).toBe("may-mutate-disk")
    expect(secretRefreshClass(undefined)).toBe("may-mutate-disk")
  })
})
