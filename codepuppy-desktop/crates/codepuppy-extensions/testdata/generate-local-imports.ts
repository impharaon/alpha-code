// Writes local-imports.json: what the kernel's own converter makes of a single file a user names, for `conversion/local.rs` and
// `conversion/frontmatter.rs` to be held against. Run from the repository root after a deliberate converter change, never to make
// a failing Rust test pass:
//   bun codepuppy-desktop/crates/codepuppy-extensions/testdata/generate-local-imports.ts
// The recorded files are the pinned upstream ones of plugin-helper (see its provenance.json); they are base64 because foreign
// Markdown stays out of the tree in readable form. The other files are written here for the forms no recorded one has.
import { createHash } from "node:crypto"
import { join } from "node:path"
import { fixtureRoot } from "../../../../packages/ui-mac/test-fixtures/plugin-helper/fixture"
import { canonicalJson, convertPluginTree, decodePluginPackageV2, sha256Hex } from "../../../../packages/codepuppy-kernel/src/index"
import { parseMarkdown } from "../../../../packages/codepuppy-kernel/src/markdown"
import { parseJsonc } from "../../../../packages/codepuppy-kernel/src/parsers"
import type { Json, Source } from "../../../../packages/codepuppy-kernel/src/index"

const bytes = (text: string) => new TextEncoder().encode(text)
const base64 = (content: Uint8Array) => Buffer.from(content).toString("base64")
const recorded = (path: string) => Bun.file(join(fixtureRoot, path)).bytes()
// The native side keeps every object by the order of its keys.
const sorted = (value: unknown): unknown => Array.isArray(value) ? value.map(sorted)
  : value && typeof value === "object" ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => a < b ? -1 : 1).map(([key, child]) => [key, sorted(child)])) : value

type Input = { servers: unknown } | { skill: Record<string, Uint8Array> } | { agent: Uint8Array }
const samples: Record<string, unknown> = {}
async function record(name: string, path: string, entryName: string, input: Input) {
  const files: Record<string, Uint8Array> = "skill" in input ? input.skill : "agent" in input ? { ["agents/" + entryName + ".md"]: input.agent } : (() => {
    const document = input.servers as Record<string, unknown>
    const [file, field] = document.mcpServers ? ["mcp.json", "mcpServers"] : document.mcp ? ["opencode.json", "mcp"] : ["mcp.json", undefined]
    return { [file]: bytes(JSON.stringify(sorted(field ? { [field]: document[field] } : { mcpServers: document }), null, 2) + "\n") }
  })()
  const source: Source = { kind: "folder", locator: path, entryName }
  const identity = { id: "local:" + sha256Hex(bytes(canonicalJson(source as unknown as Json))).slice(0, 32), ownership: { authored: path, curated: false as const, distributed: "third-party" as const, supportTier: "community" as const } }
  const nodes = Object.entries(files).sort(([a], [b]) => a < b ? -1 : 1).map(([path, content]) => ({ kind: "file" as const, path, mode: 0o644, bytes: content.length, digest: `sha256:${createHash("sha256").update(content).digest("hex")}` as const }))
  const converted = await convertPluginTree({ source, materialization: "copy", nodes, readFile: async path => files[path]! }, identity)
  const decoded = decodePluginPackageV2(converted.package)
  if (!decoded.ok) throw Error(name + ": " + JSON.stringify(decoded.errors))
  samples[name] = {
    path,
    ...("servers" in input ? { servers: input.servers } : "agent" in input ? { agent: base64(input.agent) } : { skill: Object.fromEntries(Object.entries(input.skill).map(([path, content]) => [path, base64(content)])) }),
    definition: converted.package,
    files: Object.fromEntries(Object.entries(files).map(([path, content]) => [path, base64(converted.replacements.get(path) ?? content)])),
  }
}

await record("recorded opencode configuration", "/home/me/.config/opencode/opencode.jsonc", "opencode", { servers: parseJsonc(await Bun.file(join(fixtureRoot, "opencode/local-config.jsonc")).text()) })
await record("recorded agent", "/home/me/.claude/agents/code-reviewer.md", "code-reviewer", { agent: await recorded("plugins/pr-review-toolkit/agents/code-reviewer.md") })
await record("recorded skill", "/home/me/.claude/skills/frontend-design/SKILL.md", "frontend-design", { skill: { "SKILL.md": await recorded("plugins/frontend-design/skills/frontend-design/SKILL.md"), "scripts/check.sh": bytes("#!/bin/sh\n") } })
await record("every form of a server", "C:\\Users\\me\\.mcp.json", ".mcp", { servers: { mcpServers: {
  "notes/a~b": { command: "npx", args: ["-y", "@notes/server", "--root", "${CLAUDE_PROJECT_DIR}/x", "${HOME:-/tmp/${USER}}"], env: { NOTES_TOKEN: "ghp_literal", API_KEY: "${NOTES_KEY:-fallback}", PASSWORD: "<NOTES_PASSWORD>", MODE: "$plain", EMPTY_TOKEN: "", MIXED_SECRET: "${A:-${B:-x}y}" }, cwd: "${CLAUDE_PLUGIN_ROOT}/run", title: "Notes", description: "Keeps notes", timeout: 5000 },
  pinned: { type: "stdio", command: "uvx", args: ["--quiet", "mcp-server@1.2.3"], env_vars: ["HOME", { name: "SSH_AUTH_SOCK", source: "remote" }, { name: "X", source: "elsewhere" }, 7], note: "by its note", startup_timeout_sec: 1.5, tool_timeout_sec: 60 },
  bearer: { url: "https://a.example/mcp", http_headers: { Authorization: "Bearer abc def", "X-Plain": "${REGION}" }, bearer_token_env_var: "UNUSED" },
  variable: { type: "http", url: "https://b.example/${TENANT:-main}", bearer_token_env_var: "B_TOKEN", env_http_headers: { "X-Org": "ORG" } },
  account: { type: "sse", url: "https://c.example/sse", oauth: { clientId: "id", client_secret: "s3cret", scope: "read write", resource: "https://c.example", redirect_uri: "http://127.0.0.1/cb" }, timeout: { startup: 10, execution: 20 } },
  scoped: { type: "streamable-http", url: "https://d.example/mcp", oauth_resource: "https://d.example", scopes: ["a", "b"] },
  open: { url: "https://e.example/mcp", oauth: false, headers: { Cookie: "Basic {env:E_COOKIE}; $OTHER" } },
  "no command": { command: "" }, "bad arguments": { command: "x", args: [1] }, "bad variables": { command: "x", env: { A: 1 } }, "unknown kind": { type: "ws", url: "wss://f.example" }, "not a server": 3,
} } })
await record("servers without a name around them", "/home/me/mcp-servers.json", "mcp-servers", { servers: { local: { command: "./server", args: [] } } })
await record("two ways to nest servers", "/home/me/opencode.json", "opencode", { servers: { mcp: { timeout: 3, servers: { a: { type: "local", command: ["old"] }, b: { type: "remote", url: "https://b.example/mcp", transport: "sse" } }, a: { type: "local", command: ["new", "${user_config.key}"], environment: { TOKEN: "Bearer t" } } } } })
await record("every field of an agent", "/home/me/审查.md", "审查", { agent: bytes(`---
title: 审查
name: reviewer
description: Reviews: everything
tools: Read, Bash(git log *, "a)b"), mcp__notes__find
disallowed-tools: [Write, "Edit(src/**)"]
allowed-tools: Broken(, Grep
model: anthropic/claude-opus
effort: high
memory: project
maxTurns: 12
background: true
skills:
  - one
  - two
agent: other
argument-hint: "[file]"
arguments: a b,c
paths: src/**, docs/**
context: fork
user-invocable: false
disable-model-invocation: true
---
Look at \${CLAUDE_PROJECT_DIR} with \${user_config.key}, not \${HOME} or \${unclosed.
`) })
await record("skill that needs a connector", "/home/me/skills/notes/SKILL.md", "Notes skill", { skill: { "SKILL.md": bytes("\uFEFF---\nname: Notes skill\ndescription: >-\n  Finds\n  notes\nmodel: inherit\ndependencies:\n  mcp: [notes, notes, tasks]\n---\nRead ${CLAUDE_SKILL_DIR}/list.txt\n"), "list.txt": bytes("a\n") } })

const frontmatter = [
  "# no frontmatter",
  "---- a rule",
  "---\n---\nbody",
  "---\nname: a\ndescription: Use when: the user asks, e.g. \"x\" # y\n---\n",
  "---\r\nname: review\r\ndescription: one\r\n  two\r\n---\r\nbody",
  "---\n# comment\nname: 'it''s'\ntitle: \"a\\n\\u00e9\\\"\" # c\nempty:\nn: 12\nf: 1.5\nb: true\nz: ~\nv: 1.2.3\nd: '7'\n---\n",
  "---\ntools: Read, Grep, Bash(git *)\nallowed-tools: [Read, \"Bash(a, b)\", 'c']\npaths:\n  - a/**\n  - \"b\"\nskills:\n- x\n- y\n---\n",
  "---\ndescription: >\n  one\n  two\n\n  three\n    four\n  five\nliteral: |-\n  a\n    b\n\n  c\nkeep: |+\n  a\n\nend: x\n---\n",
  "---\nhooks:\n  PreToolUse:\n    - matcher: Bash\n      hooks:\n        - type: command\n          command: ./a.sh\nmetadata: { author: me, tags: [a, b], n: 1 }\n---\n",
  "---\ndescription:\n  on the next line\n  and the next\nurl: https://a.example/x\nlist:\n  - [a, b]\n  - key: v\n    other: [\n      c,\n      d\n    ]\n---\n",
  // Neither side reads these.
  "---\nname: x\nbody",
  "---\nname: a\nname: b\n---\n",
  "---\nname: [a, b\n---\n",
  "---\njust text\n---\n",
].map(text => [text, parseMarkdown(text)?.data ?? null])
await Bun.write(join(import.meta.dir, "local-imports.json"), JSON.stringify({ source: "packages/codepuppy-kernel/src/{plugin-conversion,markdown}.ts", samples, frontmatter }, null, 1) + "\n")
