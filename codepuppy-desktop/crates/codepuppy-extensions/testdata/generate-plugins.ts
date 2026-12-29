// Writes plugins.json: what the kernel's own converter makes of whole plugins in every form it knows, for `conversion/plugin.rs`
// to be held against. Run from the repository root after a deliberate converter change, never to make a failing Rust test pass:
//   bun codepuppy-desktop/crates/codepuppy-extensions/testdata/generate-plugins.ts
// The recorded upstream plugins are in converted-plugins.json; the ones here are written for the forms no recorded one has.
import { createHash } from "node:crypto"
import { join } from "node:path"
import { canonicalJson, convertPluginTree, decodePluginPackageV2, readMarketplace } from "../../../../packages/codepuppy-kernel/src/index"
import type { Json, MarketplaceInline, Source, TreeNode } from "../../../../packages/codepuppy-kernel/src/index"

const bytes = (text: string) => new TextEncoder().encode(text)
const base64 = (content: Uint8Array) => Buffer.from(content).toString("base64")
// The native side keeps every object by the order of its keys.
const sorted = (value: unknown): unknown => Array.isArray(value) ? value.map(sorted)
  : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => a < b ? -1 : 1).map(([key, child]) => [key, sorted(child)])) : value
const json = (value: unknown) => JSON.stringify(sorted(value), null, 2) + "\n"
const skill = (name: string, more = "") => `---\nname: ${name}\ndescription: What ${name} does\n${more}---\nRead \${CLAUDE_SKILL_DIR}/list.txt\n`

type Input = { source: Source; entry?: MarketplaceInline; files: Record<string, string>; folders?: string[]; links?: Record<string, string> }
const samples: Record<string, unknown> = {}
async function record(name: string, { source, entry, files, folders = [], links = {} }: Input) {
  const nodes: TreeNode[] = [
    ...folders.map(path => ({ kind: "directory" as const, path, mode: 0o755 })),
    ...Object.entries(links).map(([path, target]) => ({ kind: "symlink" as const, path, target })),
    ...Object.entries(files).map(([path, text]) => ({ kind: "file" as const, path, mode: path.endsWith(".sh") ? 0o755 : 0o644, bytes: bytes(text).length, digest: `sha256:${createHash("sha256").update(text).digest("hex")}` as const })),
  ].sort((a, b) => a.path < b.path ? -1 : 1)
  const inline = entry && { strict: entry.strict, fields: sorted(entry.fields) as Record<string, Json> }
  const converted = await convertPluginTree({ source, ...(inline ? { marketplaceEntry: inline } : {}), materialization: "copy", nodes, readFile: async path => bytes(files[path]!) },
    { id: "local:fixture", ownership: { authored: "sample", curated: false, distributed: "third-party", supportTier: "community" } })
  const decoded = decodePluginPackageV2(converted.package)
  if (!decoded.ok) throw Error(name + ": " + JSON.stringify(decoded.errors))
  samples[name] = {
    source, ...(inline ? { entry: inline } : {}), folders, links, files,
    definition: JSON.parse(canonicalJson(converted.package as unknown as Json)),
    changed: Object.fromEntries([...converted.replacements].map(([path, content]) => [path, base64(content)])),
    credentials: Object.fromEntries([...converted.privateCredentials].map(([id, value]) => [id, new TextDecoder().decode(value)])),
  }
}

const folder: Source = { kind: "folder", locator: "/home/me/plugins/kit" }
await record("claude with everything", {
  source: folder,
  folders: ["commands", "scripts"],
  links: { "latest": "commands" },
  files: {
    ".claude-plugin/plugin.json": json({
      name: "Kit für alle", version: "1.2.0", description: "A kit",
      userConfig: {
        region: { type: "string", title: "Region", description: "Where", default: "cn", required: true },
        token: { type: "string", sensitive: true, description: "The key" }, pin: { type: "number", sensitive: true, default: 4711 },
        quiet: { type: "boolean", default: false }, Quiet: { type: "boolean" }, broken: { type: "list" }, wrong: { type: "number", default: "x" },
      },
      commands: ["./extra/one.md", "more/"], agents: "./other-agents", skills: ["./other-skills", "../outside"],
      hooks: ["./hooks/extra.json", { PreToolUse: [{ matcher: "Bash", hooks: [{ type: "command", command: "${CLAUDE_PLUGIN_ROOT}/scripts/check.sh", args: ["--region", "${user_config.region}"], timeout: 5, onFailure: "block", if: "Bash(git *)" }] }], CwdChanged: [{ hooks: [{ type: "command", command: "x", async: true, asyncRewake: true }] }], Unknown: [], Stop: [{ hooks: [{ type: "prompt", prompt: "Is ${CLAUDE_PROJECT_DIR} done? ${HOME}", model: "haiku", continueOnBlock: true }] }, { hooks: 3 }], SessionStart: [{ hooks: [{ type: "http" }, { type: "command", command: 3 }, { type: "command", command: "x", timeout: 0 }, { type: "prompt", prompt: "no" }] }] }],
      mcpServers: {
        tracker: { command: "npx", args: ["-y", "@tracker/server"], env: { TRACKER_TOKEN: "${user_config.token}", REGION: "${user_config.region}", API_KEY: "${TRACKER_KEY}", MODE: "${MODE:-fast}" } },
        remote: { type: "http", url: "https://mcp.example.com/mcp", headers: { Authorization: "Bearer ${EXAMPLE_PAT}", "X-Team": "red", "X-Api-Key": "key-${ID}" } },
        broken: { command: "" },
      },
      lspServers: { py: { command: "pyright", args: ["--stdio"], extensionToLanguage: { ".py": "python" }, env: { P: "${CLAUDE_PLUGIN_ROOT}/x" }, settings: { python: { path: "${CLAUDE_PROJECT_DIR}/.venv", list: ["a", "${HOME}"] } }, workspaceFolder: "${CLAUDE_PROJECT_DIR}", startupTimeout: 10, maxRestarts: 0, restartOnCrash: false }, bad: { command: "x", extensionToLanguage: { py: "python" } } },
      outputStyles: "./styles", experimental: { monitors: [{ name: "watch", description: "Watches", command: "${CLAUDE_PLUGIN_ROOT}/scripts/check.sh" }, { name: "on skill", description: "d", command: "c", when: "on-skill-invoke:notes" }, { name: "no" }] },
    }),
    ".mcp.json": json({ mcpServers: { tracker: { command: "old" }, notes: { command: "notes", env: { NOTES_TOKEN: "ghp_literal", LEVEL: "2" } } } }),
    ".lsp.json": json({ py: { command: "old", extensionToLanguage: { ".py": "python" } }, go: { command: "gopls", extensionToLanguage: { ".go": "go" }, transport: "socket", diagnostics: false } }),
    "hooks/hooks.json": json({ description: "all", hooks: { PostToolUse: [{ hooks: [{ type: "command", command: "echo ${CLAUDE_PLUGIN_ROOT}" }] }] } }),
    "hooks/extra.json": json({ hooks: { SessionEnd: [{ hooks: [{ type: "command", command: "bye" }] }] } }),
    "settings.json": json({ agent: "helper", theme: "dark" }),
    "styles/short.md": "---\nname: Short\ndescription: Few words\nkeep-coding-instructions: true\n---\nBe short.\n",
    "styles/deep/not.md": "Not one.\n", "output-styles/not.md": "Not one either.\n",
    "commands/one.md": "---\ndescription: One\nargument-hint: \"[file]\"\n---\nDo $ARGUMENTS\n", "commands/git/two.md": "---\ntitle: Two\n---\nTwo\n",
    "extra/one.md": "Extra\n", "more/three.md": "Three\n", "commands/broken.md": "---\nname: x\nbody",
    "agents/helper.md": "---\nname: helper\ntools: Read, Grep\nhooks:\n  Stop:\n    - hooks:\n        - type: command\n          command: ./done.sh\n---\nHelp.\n", "other-agents/second.md": "Second\n",
    "skills/notes/SKILL.md": skill("Notes", "hooks:\n  PreToolUse:\n    - matcher: Read\n      hooks:\n        - type: command\n          command: ./a.sh\ndependencies:\n  mcp: [notes]\n"), "skills/notes/list.txt": "a\n",
    "other-skills/more/SKILL.md": "---\ndescription: No name\n---\nx\n", "skills/bad/SKILL.md": "---\nname: x\nbody",
    "scripts/check.sh": "#!/bin/sh\n", "README.md": "# Kit\n",
  },
})
await record("codex", {
  source: { kind: "marketplace", locator: "https://github.com/openai/plugins", repository: "https://github.com/openai/plugins", commit: "a".repeat(40), pluginPath: "plugins/desk", ecosystem: "codex", entryName: "desk" },
  files: {
    ".codex-plugin/plugin.json": json({ name: "desk", version: "0.1.0", description: "Desk", mcpServers: ["./servers.json", "./missing.json"], extensions: { "com.openai": { mcpServers: "./more.json" } }, skills: "./skills/" }),
    ".app.json": json({ apps: { mail: { id: "asdk_app_1" }, other: {} } }),
    "servers.json": json({ mcp_servers: 1, mcpServers: { slow: { command: "uvx", args: ["slow-server"], env_vars: ["HOME", { name: "X", source: "remote" }], startup_timeout_sec: 20, tool_timeout_sec: 60 }, signed: { url: "https://desk.example.com/mcp", bearer_token_env_var: "DESK_TOKEN" } } }),
    "more.json": json({ extra: { type: "sse", url: "https://extra.example.com/sse" } }),
    "skills/a/SKILL.md": skill("a"),
    "skills/a/agents/openai.yaml": "interface:\n  display_name: Alpha\n  short_description: In short\n  icon_small: ./small.svg\n  icon_large: ../large.svg\n  brand_color: \"#112233\"\n  default_prompt: Go\npolicy:\n  allow_implicit_invocation: false\ndependencies:\n  tools:\n    - type: mcp\n      value: docs\n      description: The docs\n      transport: streamable_http\n      url: https://docs.example.com/mcp\n    - type: env_var\n      value: X\n    - type: mcp\n      value: slow\n",
    ".agents/skills/b/SKILL.md": skill("b"), "commands/run.md": "Run $1\n",
  },
})
await record("a portable manifest beside Claude's", {
  source: folder,
  files: { "plugin.json": json({ name: "both", description: "Portable" }), ".claude-plugin/plugin.json": json({ name: "claude's", version: "3.0.0", mcpServers: { a: { type: "http", url: "https://a.example.com/mcp" } } }), "skills/a/SKILL.md": skill("a") },
})
const opencode = {
  "opencode.jsonc": json({ mcp: { timeout: 3, servers: { a: { type: "local", command: ["old"] }, b: { type: "remote", url: "https://b.example.com/mcp", transport: "sse" } }, a: { type: "local", command: ["new", "${user_config.key}"], environment: { TOKEN: "Bearer t" } } } }),
  "package.json": json({ name: "opencode-kit", version: "1.2.3", description: "For OpenCode", main: "./index.js", exports: { ".": { import: "./index.js", default: "./missing.js" } } }),
  "index.js": "export default {}\n", ".opencode/plugins/other.ts": "export default {}\n", "plugin/deep/one.mjs": "export default {}\n",
  ".opencode/agent/helper.md": "---\ndescription: d\n---\nHelp\n", "commands/git/push.md": "Push\n", "skill/a/SKILL.md": skill("a"), "agents.md": "None\n",
}
await record("opencode in a folder", { source: folder, files: opencode })
const npm = (version: string): Source => ({ kind: "npm", locator: "opencode-kit", ecosystem: "opencode", entryName: "opencode-kit", version, integrity: "sha512-" + "A".repeat(86) + "==" })
await record("opencode from npm", { source: npm("1.2.3"), files: { "package.json": opencode["package.json"], "index.js": opencode["index.js"] } })
await record("opencode from npm without an exact version", { source: npm("^1.2.3"), files: { "package.json": opencode["package.json"], "index.js": opencode["index.js"] } })
const market: Source = { kind: "marketplace", locator: "https://github.com/anthropics/skills", repository: "https://github.com/anthropics/skills", commit: "b".repeat(40), pluginPath: ".", ecosystem: "claude", entryName: "documents" }
const stop = (command: string) => ({ Stop: [{ hooks: [{ type: "command", command }] }] })
await record("a marketplace entry that is the manifest", {
  source: market, entry: { strict: false, fields: { version: "2.0.0", skills: ["./skills/a"], hooks: stop("done"), mcpServers: { files: { command: "files", env: { FILES_TOKEN: "ghp_entry" } } } } },
  files: { "skills/a/SKILL.md": skill("a"), "skills/b/SKILL.md": skill("b"), "LICENSE": "x\n", ".claude-plugin/marketplace.json": "{}\n" },
})
const manifest = json({ name: "mine", hooks: { ...stop("mine"), SessionEnd: [{ hooks: [{ type: "command", command: "end" }] }] } })
await record("a marketplace entry that adds to the manifest", {
  source: market, entry: { strict: true, fields: { commands: "./x.md", hooks: { hooks: stop("theirs") }, mcpServers: { left: { command: "out" } } } },
  files: { ".claude-plugin/plugin.json": manifest, "x.md": "X\n", ".claude-plugin/marketplace.json": "{}\n" },
})
await record("a marketplace entry that contradicts the manifest", {
  source: market, entry: { strict: false, fields: { commands: "./x.md", hooks: "./hooks.json" } }, files: { ".claude-plugin/plugin.json": manifest, "x.md": "X\n" },
})
await record("a folder with one skill in a folder", { source: folder, files: { "notes/SKILL.md": skill("notes"), "notes/list.txt": "a\n", "README.md": "x\n" } })
await record("a folder that is a skill", { source: { ...folder, entryName: "kit" }, files: { "SKILL.md": skill("Notes skill"), "list.txt": "a\n" } })
await record("what a plugin tells of its connectors", {
  source: folder,
  files: {
    ".claude-plugin/plugin.json": json({ name: "told" }),
    ".mcp.json": json({ mcpServers: {
      account: { type: "http", url: "https://account.example.com/mcp" }, open: { type: "http", url: "https://open.example.com/mcp" },
      key: { command: "key-server" }, header: { type: "http", url: "https://header.example.com/mcp", headers: { "X-Who": "me" } },
      app: { command: "app-server" }, wrong: { command: "wrong" }, unfit: { command: "unfit" },
    } }),
    ".codepuppy-plugin/connectors.json": json({ schemaVersion: 1, connectors: {
      account: { displayName: "Account", auth: { mode: "oauth", required: true } }, open: { shortDescription: "Open", auth: { mode: "none" }, defaultEnabled: false },
      key: { auth: { mode: "secret", env: "WHO_AM_I", label: "Your key", description: "From the settings", helpUrl: "https://key.example.com/help", optional: true } },
      header: { auth: { mode: "secret", header: "X-Who", label: "Who" } },
      app: { localApp: { name: "Blender", bundleId: "org.blender.app", loopbackPorts: [9876] }, declaredTools: [{ name: "render", title: "Render", readOnlyHint: false }] },
      wrong: { colour: "red" }, unfit: { localApp: { name: "" } },
    } }),
  },
})

// The kernel sorts the files by `localeCompare` before it takes the digest of the package, and these names are in no order of
// their code points.
await record("claude with names in other scripts", {
  source: folder,
  files: {
    "skills/writing/SKILL.md": skill("Writing"), "skills/writing/list.txt": "a\n", "README.md": "说明\n",
    ...Object.fromEntries(["说明", "示例", "ガイド", "がいど", "안내", "한국어", "été", "zoo", "Überblick", "Обзор", "введение", "🐶", "✅ done"].map((name) => ["skills/writing/references/" + name + ".md", name + "\n"])),
  },
})

// What the kernel reads in the two official lists (recorded in packages/ext/test-fixtures/plugin-helper), one line for each entry,
// and in the forms of a source that no entry of theirs has.
const read = (content: Uint8Array, ecosystem: "claude" | "codex") => readMarketplace(content, ecosystem).entries.map(({ name, inline, source }) =>
  JSON.stringify([name, inline ? [inline.strict, Object.keys(inline.fields).sort()] : null, source]))
const recorded = (archive: string, member: string) =>
  Bun.spawnSync(["tar", "-xzOf", join(import.meta.dir, "../../../../packages/ext/test-fixtures/plugin-helper", archive), member]).stdout
const git = (more: object) => ({ source: "url", url: "https://github.com/a/b", ...more })
const forms = [
  ".", "./", "./a/b/", "", "../x", "/x", 3, null, {}, { source: "hg", url: "https://github.com/a/b" }, { source: "local", path: "./x" },
  { source: "github", repo: "a/b" }, { source: "github", repo: "a/b.git", ref: "v1", path: "x" }, { source: "github", repo: "https://github.com/a/b" }, { source: "github" },
  git({}), git({ url: 3 }), git({ url: "git@github.com:a/b.git" }), git({ url: "ssh://git@github.com/a/b/" }), git({ url: "https://gitlab.com/a/b" }), git({ ref: "release/2", sha: "0a".repeat(20), path: "./x/" }), git({ path: "../x" }),
  { source: "git-subdir", url: "a/b", path: "x/y" }, { source: "git-subdir", url: "git@github.com:a/b.git", path: "x", ref: "main" },
  { source: "npm", package: "@s/p" }, { source: "npm", package: "@s/p@1.0.0" }, { source: "npm", package: "p", version: "^1", registry: "https://registry.npmjs.org/" },
  { source: "npm", package: "p", registry: "https://npm.example.com" }, { source: "npm", package: "../x" }, { source: "npm", package: "a..b" }, { source: "npm", package: "-x" }, { source: "npm", package: "https://x.example/p" }, { source: "npm" },
  { source: "command", command: "x" }, { source: "command", command: " " }, { source: "command", command: "x", mode: "link", timeout: 5 }, { source: "command", command: "x", mode: "else" }, { source: "command", command: "x", timeout: 0 }, { source: "command", command: "x", timeout: 1.5 },
]
const market_of = (source: unknown) => bytes(JSON.stringify({ plugins: [{ name: "one", source }] }))
const markets = {
  claude: read(recorded("claude-selection.tar.gz", "claude-plugins-official-main/.claude-plugin/marketplace.json"), "claude"),
  codex: read(recorded("codex/selection.tar.gz", "plugins-main/.agents/plugins/marketplace.json"), "codex"),
  forms: forms.flatMap(source => (["claude", "codex"] as const).map(ecosystem => ({ ecosystem, source, read: read(market_of(source), ecosystem)[0] }))),
}
await Bun.write(join(import.meta.dir, "plugins.json"), JSON.stringify({ source: "packages/codepuppy-kernel/src/plugin-conversion.ts", samples, markets }, null, 1) + "\n")
