// What upstream's build brings along although nobody can reach it in Code Puppy, and that we may not pass on, or only with more than a notice.
// Our build leaves it out, and upstream's files stay as they are. Should a way to one of them open, this is to be read again.
//
//   · `@anthropic-ai/claude-agent-sdk`: its licence lets nobody pass it on. Only the plugin `opencode.provider.claude-agent` loads it, and our
//     configuration takes that one away after every file in which a user could ask for it (`UPSTREAM_ONLY_PLUGINS`).
//   · OpenTUI, with FFmpeg under the LGPL in its library: it draws upstream's terminal interface, which is no part of this engine, and does so
//     from Node 26.1 on. `web-tree-sitter` is there for its parsers alone.
import type { PackedPackage } from "../scripts/packed"

const LEFT_OUT = ["@anthropic-ai/claude-agent-sdk", "@opentui/core"]
/** Those of `packed` that are to be left out, with what each has for one system only. */
export const notLeftOut = (packed: readonly PackedPackage[]) => packed.map(({ name }) => name).filter((name) => LEFT_OUT.some((left) => name === left || name.startsWith(`${left}-`)))

const LOAD = `import("#claude-agent-sdk")`
/**
 * The source of core's `claude/sdk.ts` that finds no SDK, or undefined for any other file. Upstream answers that itself, with an error that says
 * the SDK is not there. A module that throws in its place would end the engine at its start: in one file every module runs then.
 */
export function withoutClaudeSdk(code: string, file: string): string | undefined {
  if (!/\/core\/src\/plugin\/provider\/claude-agent\/claude\/sdk\.ts$/.test(file)) return
  if (code.split(LOAD).length !== 2) throw new Error(`${file}: the Claude Agent SDK is loaded another way now; read it again before the engine ships`)
  return code.replace(LOAD, `Promise.reject(new Error("Code Puppy does not bring it along"))`)
}

/** The files beside the engine without those of OpenTUI. */
export const withoutTerminal = <Asset extends { readonly key: string }>(assets: readonly Asset[]) => assets.filter(({ key }) => !/^(@opentui|web-tree-sitter)\//.test(key))

const TERMINAL_FILES = "process.env.OTUI_ASSET_ROOT = __ocAssetRoot"
/**
 * Upstream's `banner` without the line that sends OpenTUI to those files. Every program the engine starts inherits what is set there, a terminal
 * and all that is typed in it included: one that brings its own OpenTUI along would look for it beside the engine, and end there.
 */
export function withoutTerminalFiles(banner: string) {
  const lines = banner.split("\n")
  const kept = lines.filter((line) => line !== TERMINAL_FILES)
  if (kept.length !== lines.length - 1 || kept.some((line) => line.includes("OTUI_"))) throw new Error("upstream's node banner sends OpenTUI to its files another way now; read it again before the engine ships")
  return kept.join("\n")
}
