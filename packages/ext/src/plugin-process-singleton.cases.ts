// `#1665` I2 的用例本体 —— 由 plugin-process-singleton.test.ts 在**子进程**里跑:parentPort 必须在 ext 模块求值**之前**就在
// (与 sidecar 预载一样),而同进程的别的测试早已把进程级对象建成「没有 port」的那一份(它挂在 globalThis 上,本来就该跨求值复用)。
//
// OpenCode 2 给每个 Location 各求值一次 ext(开工实测;Node 下 URL 带递增的 `?__opencode_reload=`)。这里用两个不同的 URL
// 求值同一个模块两次,模拟两个 Location。
import { expect, test } from "bun:test"
import { buildReloadRequest, parseCodePuppySidecarInbound } from "../../ui-mac/src/main/codepuppy-sidecar-messages"

const sent: unknown[] = []
const listeners: Array<(event: { data: unknown }) => void> = []
;(process as unknown as { parentPort: unknown }).parentPort = {
  postMessage: (message: unknown) => void sent.push(message),
  on: (_event: string, listener: (event: { data: unknown }) => void) => void listeners.push(listener),
}

const first = await import("./plugin.ts?location=a")
const second = await import("./plugin.ts?location=b")

const reports = () => sent.map((message) => parseCodePuppySidecarInbound(message)).filter((m) => m?.type === "codepuppy.reload.report")

test("同一个 bundle 以两个不同的 URL 求值两次 ⇒ 两个模块记录、一个进程级对象:parentPort 上只挂了一个 message 监听,一条重载请求只入队一次", async () => {
  expect(first).not.toBe(second)
  expect(first.processState()).toBe(second.processState())
  expect(listeners).toHaveLength(1)
  for (const listener of listeners)
    listener({ data: buildReloadRequest({ origin: "ledger-commit", generation: 7, scope: "global", items: [{ id: "skill:writer", scope: "global" }], reason: "installed skill writer" }) })
  await first.processState().reloads.settled()
  // 没有登记任何 Location ⇒ 直接 reloaded(下一次加载读新状态);关键是**只报一次**。
  expect(reports()).toEqual([{ type: "codepuppy.reload.report", generation: 7, scope: "global", outcome: "reloaded", directories: [] }])
})

// #2000 item 21, Codex review of 86e9357844 (Minor): the shipped ext bundle inlines core's first-party module
// (ext/scripts/build.ts: no `external`), and the plugin loader gives every Location evaluation a fresh module address
// (plugin/src/source.node.ts `__opencode_reload`), so each evaluation has its own copy of that module's top level. Two addresses
// of the module here stand for two such copies: the declaration one decoded is reused by the other.
test("#2000 item 21: a bundled declaration decoded by one evaluation is reused by another (one process-level cache)", async () => {
  const { mkdtempSync, writeFileSync } = await import("node:fs")
  const { tmpdir } = await import("node:os")
  const { join } = await import("node:path")
  const a = await import("../../core/src/mcp/codepuppy-first-party-mcp.ts?location=a")
  const b = await import("../../core/src/mcp/codepuppy-first-party-mcp.ts?location=b")
  expect(a).not.toBe(b)
  const file = join(mkdtempSync(join(tmpdir(), "codepuppy-declaration-")), "tools.json")
  const text = JSON.stringify({ formats: {}, written: crypto.randomUUID() })
  writeFileSync(file, text)
  const parse = JSON.parse
  let parses = 0
  JSON.parse = ((value: string, reviver?: (this: any, key: string, value: any) => any) => {
    if (value === text) parses += 1
    return parse(value, reviver)
  }) as typeof JSON.parse
  try {
    expect(b.bundledFirstPartyManifest(file)).toEqual(a.bundledFirstPartyManifest(file))
  } finally {
    JSON.parse = parse
  }
  expect(parses).toBe(1)
})
