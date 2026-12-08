/**
 * Code Puppy's first-use start for local connectors (#2000 F9; owner 2026-12-08: 「这个使用到才启动。大部分的使用时不会
 * 使用 office 浏览器等工具吧。」). Used only by the re-taken `index.ts`, at its `codepuppy(#2000 F9)` marks.
 *
 *   · A local connector (a process on this machine) whose tools are known without running it does not start when its
 *     folder opens. Its tools are offered from what is known; the first use — a tool call, a resource or prompt read,
 *     an explicit connect — starts it, and that call waits for the start.
 *   · Known = the bundled declaration (first-party Office / video servers, #1565) or the listing the server itself gave
 *     the last time it ran here (remembered below). A connector never seen running starts as before, once, so its
 *     listing becomes known.
 *   · Until a start fails, such a connector reads as ready: there is no "not started" state for the user to read.
 *   · Remote connectors are unchanged: they have no local process and their sign-in state must stay truthful.
 */
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { canonicalJsonDigest } from "@opencode/util/codepuppy-hash"
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs"
import path from "node:path"

export type RememberedTool = { readonly name: string; readonly inputSchema: { readonly type: "object"; readonly [key: string]: unknown } } & Record<string, unknown>
export type RememberedListing = { readonly tools: ReadonlyArray<RememberedTool>; readonly instructions?: string }

/** Whether this server's process waits for its first use. */
export function startsOnFirstUse(config: { readonly type: string; readonly disabled?: boolean }, known: ReadonlyArray<unknown> | undefined) {
  return config.type === "local" && config.disabled !== true && (known?.length ?? 0) > 0 && tryCodePuppyBootstrap() !== undefined
}

/** One remembered listing per server name and launch shape; the folder in the command reads the same in every folder. */
export function listingKey(name: string, config: { readonly type: string; readonly command?: ReadonlyArray<string>; readonly cwd?: string }, directory: string) {
  if (config.type !== "local" || !config.command) return undefined
  const portable = (token: string | undefined) => (token === directory ? "{workspace}" : token ?? null)
  return canonicalJsonDigest({ kind: "codepuppy-mcp-listing", name, command: config.command.map(portable), cwd: portable(config.cwd) }).slice("sha256:".length)
}

const stores = new Map<string, ReturnType<typeof open>>()

/** The process-wide remembered listings in the engine state directory; without one nothing is remembered. */
export function rememberedListings(file: string | undefined) {
  if (!file || tryCodePuppyBootstrap() === undefined) return undefined
  const existing = stores.get(file)
  if (existing) return existing
  const store = open(file)
  stores.set(file, store)
  return store
}

function open(file: string) {
  const entries = new Map<string, RememberedListing>(Object.entries(read(file)))
  return {
    get: (key: string | undefined) => (key ? entries.get(key) : undefined),
    /** Records what the server listed; written only when it differs from what is remembered. */
    set(key: string | undefined, listing: RememberedListing) {
      if (!key || !listing.tools.every(isTool)) return
      const next: RememberedListing = { tools: listing.tools, ...(listing.instructions ? { instructions: listing.instructions } : {}) }
      if (JSON.stringify(entries.get(key)) === JSON.stringify(next)) return
      entries.set(key, next)
      try {
        mkdirSync(path.dirname(file), { recursive: true })
        const temporary = `${file}.${process.pid}.tmp`
        writeFileSync(temporary, JSON.stringify(Object.fromEntries(entries)), { mode: 0o600 })
        renameSync(temporary, file)
      } catch {
        // Not remembered: this server starts once more next time, which is the behaviour without the file.
      }
    },
  }
}

function read(file: string): Record<string, RememberedListing> {
  try {
    const value: unknown = JSON.parse(readFileSync(file, "utf8"))
    if (!record(value)) return {}
    return Object.fromEntries(
      Object.entries(value).flatMap(([key, listing]) =>
        record(listing) && Array.isArray(listing.tools) && listing.tools.length > 0 && listing.tools.every(isTool) && (listing.instructions === undefined || typeof listing.instructions === "string")
          ? [[key, listing as RememberedListing]]
          : [],
      ),
    )
  } catch {
    return {}
  }
}

const record = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value)
const isTool = (value: unknown): value is RememberedTool => record(value) && typeof value.name === "string" && value.name !== "" && record(value.inputSchema) && value.inputSchema.type === "object"
