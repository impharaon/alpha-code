import { afterAll, expect, test } from "bun:test"
import { mkdtemp, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import path from "node:path"
import { nodeTarget } from "../../cli/src/node/target"
import { mainConfig } from "../../cli/vite.node.config"
import { notLeftOut, withoutClaudeSdk, withoutTerminal, withoutTerminalFiles } from "./left-out"

// Integration: every input is upstream's own, as the engine is built from it, never a stand-in for its form.
const folder = await mkdtemp(path.join(tmpdir(), "left-out-"))
afterAll(() => rm(folder, { recursive: true, force: true }))

test("the engine loads no Claude Agent SDK, and whoever asks for it reads that it is not there", async () => {
  const file = new URL("../../core/src/plugin/provider/claude-agent/claude/sdk.ts", import.meta.url).pathname
  const source = await Bun.file(file).text()
  expect(source).toContain(`import("#claude-agent-sdk")`)
  const alone = withoutClaudeSdk(source, file)!
  expect(alone).not.toContain("import(")
  await Bun.write(path.join(folder, "sdk.ts"), alone)
  const { ClaudeSDK } = await import(path.join(folder, "sdk.ts"))
  await expect(ClaudeSDK.load()).rejects.toThrow("Claude Agent SDK isn't installed")
  expect(() => withoutClaudeSdk(source.replace("#claude-agent-sdk", "@anthropic-ai/claude-agent-sdk"), file)).toThrow("loaded another way now")
  expect(withoutClaudeSdk(source, file.replace("sdk.ts", "io.ts"))).toBeUndefined()
})

test("no file of OpenTUI lies beside the engine, and every other one does", async () => {
  const { getNodeAssets } = await import(Bun.resolveSync("@opentui/core/node-assets", path.join(import.meta.dir, "../../cli")))
  const terminal: { key: string }[] = getNodeAssets({ platform: "darwin", arch: "arm64" })
  expect(terminal.map(({ key }) => key)).toContain("@opentui/core-darwin-arm64/libopentui.dylib")
  const others = [{ key: "ripgrep/rg" }, { key: "opencode-pty/opencode-pty" }, { key: "@silvia-odwyer/photon-node/photon_rs_bg.wasm" }]
  expect(withoutTerminal([...terminal, ...others])).toEqual(others)
})

test("a program that the engine starts is not sent to files of OpenTUI that are not there", () => {
  const { banner } = mainConfig({ version: "0", channel: "latest", assetHash: "", target: nodeTarget("darwin", "arm64") }).build!.rollupOptions!.output as { banner: string }
  expect(banner).toContain("OTUI_ASSET_ROOT")
  const without = withoutTerminalFiles(banner)
  expect(without).not.toContain("OTUI_")
  expect(without.split("\n")).toHaveLength(banner.split("\n").length - 1)
  expect(() => withoutTerminalFiles(without)).toThrow("another way now")
})

test("what was packed is refused when one of them is in it, by its name", () => {
  const packed = ["@anthropic-ai/claude-agent-sdk", "@anthropic-ai/claude-agent-sdk-darwin-arm64", "@anthropic-ai/sdk", "@opentui/core", "@opentui/core-darwin-arm64", "undici"]
  expect(notLeftOut(packed.map((name) => ({ name, version: "1.0.0" })))).toEqual(["@anthropic-ai/claude-agent-sdk", "@anthropic-ai/claude-agent-sdk-darwin-arm64", "@opentui/core", "@opentui/core-darwin-arm64"])
})
