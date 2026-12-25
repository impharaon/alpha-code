/**
 * Code Puppy's first-use start for local connectors (#2000 F9; owner 2026-12-08: 「这个使用到才启动。大部分的使用时不会
 * 使用 office 浏览器等工具吧。」). Used only by the re-taken `index.ts`, at its `codepuppy(#2000 F9)` marks.
 *
 *   · A local connector (a process on this machine) whose tools are known without running it does not start when its
 *     folder opens. Its tools are offered from what is known; the first use — a tool call, a resource or prompt read,
 *     an explicit connect — starts it, and that call waits for the start.
 *   · Known = the bundled declaration (first-party Office / video servers, #1565) or the complete listing the server
 *     itself gave the last time it ran here with the same command, folder and environment (remembered below). A
 *     connector never seen running that way starts as before, once, so its listing becomes known; once that listing is
 *     saved whole it stops again unless something used it meanwhile (#2000 item 21, `retireLearned`). The remembered
 *     listing carries everything it serves — tools (possibly none), instructions, prompts, resources and resource
 *     templates, Skills over MCP — and all of it is offered before the first start; reading any of them (a prompt, a
 *     resource, a skill) is a use that starts it. A listing missing any of those parts is not known yet.
 *   · A remembered listing that cannot be read or has the wrong shape counts as never seen: that connector starts once
 *     and its listing is written again. Other connectors are not affected.
 *   · Every engine on this machine (the interactive one, automation) shares the file; each write merges onto what is on
 *     disk under the cross-process lock, so no engine drops what another remembered.
 *   · Until a start fails, such a connector reads as ready: there is no "not started" state for the user to read.
 *   · Remote connectors are unchanged: they have no local process and their sign-in state must stay truthful.
 */
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { canonicalJsonDigest } from "@opencode/util/codepuppy-hash"
import type { McpSkill } from "@opencode/util/codepuppy-skill-consent"
import { Flock } from "@opencode/util/flock"
import { Context, Effect } from "effect"
import { mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs"
import path from "node:path"
import type * as McpClient from "./client.js"
import { ListSkillsResultSchema } from "./skills.js"

/**
 * Whether somebody waits for the start at hand: a use in a chat, or the user's own connect. Those the engine makes by
 * itself (to learn a listing, to bring back one that ended) are not asked for. What a start may open on this computer
 * depends on it: Docker that the user closed stays closed until a start is asked for.
 */
export const StartAsked = Context.Reference<boolean>("codepuppy/mcp/StartAsked", { defaultValue: () => false })

export type RememberedTool = { readonly name: string; readonly inputSchema: { readonly type: "object"; readonly [key: string]: unknown } } & Record<string, unknown>
type Named = { readonly name: string } & Record<string, unknown>
export type RememberedListing = {
  readonly tools: ReadonlyArray<RememberedTool>
  readonly instructions?: string
  readonly prompts?: ReadonlyArray<Named>
  readonly resources?: ReadonlyArray<Named & { readonly uri: string }>
  readonly templates?: ReadonlyArray<Named & { readonly uriTemplate: string }>
  readonly skills?: ReadonlyArray<McpSkill>
}

/** Whether this server's process waits for its first use: its tools are known (an empty list is known too). */
export function startsOnFirstUse(config: { readonly type: string; readonly disabled?: boolean }, known: ReadonlyArray<unknown> | undefined) {
  return config.type === "local" && config.disabled !== true && known !== undefined && tryCodePuppyBootstrap() !== undefined
}

/**
 * One remembered listing per server name and launch shape — command with its arguments, folder, environment (any of them
 * can change what the server lists, e.g. a toolset switch); the folder reads the same in every folder.
 */
export function listingKey(
  name: string,
  config: { readonly type: string; readonly command?: ReadonlyArray<string>; readonly cwd?: string; readonly environment?: Readonly<Record<string, string>> },
  directory: string,
) {
  if (config.type !== "local" || !config.command) return undefined
  const portable = (token: string | undefined) => (token === directory ? "{workspace}" : token ?? null)
  const environment = Object.fromEntries(Object.entries(config.environment ?? {}).map(([key, value]) => [key, portable(value)]))
  return canonicalJsonDigest({ kind: "codepuppy-mcp-listing", name, command: config.command.map(portable), cwd: portable(config.cwd), environment }).slice("sha256:".length)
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
  let entries = new Map<string, RememberedListing>(Object.entries(read(file)))
  // Writes commit one after another in the order they were asked for: the lock's polling is not first-come first-served,
  // and an earlier listing must never land after a later one.
  let commits = Promise.resolve()
  return {
    /** The remembered listing, once every part of it is known. */
    get(key: string | undefined) {
      const listing = key ? entries.get(key) : undefined
      return listing && complete(listing) ? listing : undefined
    },
    /**
     * Adds what the server lists now to what is remembered of it; written only when that changes. Writes from this engine
     * commit in call order; each merges onto what is on disk now, under the cross-process lock: another engine may have
     * remembered other servers since.
     */
    merge(key: string | undefined, listed: Partial<RememberedListing>) {
      if (!key) return Promise.resolve()
      const next = rememberedListing({ ...entries.get(key), ...listed })
      if (!next || JSON.stringify(entries.get(key)) === JSON.stringify(next)) return Promise.resolve()
      entries.set(key, next)
      commits = commits
        .then(() =>
          Flock.withLock(
            file,
            async () => {
              const onDisk = read(file)
              const merged = { ...Object.fromEntries(entries), ...onDisk, [key]: rememberedListing({ ...entries.get(key), ...onDisk[key], ...listed }) ?? next }
              mkdirSync(path.dirname(file), { recursive: true })
              const temporary = `${file}.${process.pid}.tmp`
              writeFileSync(temporary, JSON.stringify(merged), { mode: 0o600 })
              renameSync(temporary, file)
              entries = new Map(Object.entries(merged))
            },
            { dir: path.join(path.dirname(file), "locks") },
          ),
        )
        .catch(() => {
          // Not remembered: this server starts once more next time, which is the behaviour without the file.
        })
      return commits
    },
  }
}

const complete = (listing: RememberedListing) =>
  listing.prompts !== undefined && listing.resources !== undefined && listing.templates !== undefined && listing.skills !== undefined

/** Every skill a server's directory lists (all pages). */
export const listedSkills = Effect.fnUntraced(function* (client: Pick<McpClient.Connection, "listSkills">) {
  const skills: McpSkill[] = []
  let cursor: string | undefined
  do {
    const page = yield* client.listSkills({ cursor })
    skills.push(...page.skills)
    cursor = page.nextCursor
  } while (cursor !== undefined)
  return skills
})

function read(file: string): Record<string, RememberedListing> {
  try {
    const value: unknown = JSON.parse(readFileSync(file, "utf8"))
    if (!record(value)) return {}
    return Object.fromEntries(
      Object.entries(value).flatMap(([key, listing]) => {
        const valid = rememberedListing(listing)
        return valid ? [[key, valid]] : []
      }),
    )
  } catch {
    return {}
  }
}

/** The listing in the remembered shape, or undefined when any part of it has another shape (then it counts as never seen). */
function rememberedListing(value: unknown): RememberedListing | undefined {
  if (!record(value) || !Array.isArray(value.tools) || !value.tools.every(isTool)) return undefined
  const { tools, instructions, prompts, resources, templates, skills } = value
  if (instructions !== undefined && typeof instructions !== "string") return undefined
  if (!optionalList(prompts, (item) => named(item)) || !optionalList(resources, (item) => named(item) && typeof item.uri === "string") || !optionalList(templates, (item) => named(item) && typeof item.uriTemplate === "string")) return undefined
  if (skills !== undefined && !ListSkillsResultSchema.shape.skills.safeParse(skills).success) return undefined
  return {
    tools: tools as RememberedTool[],
    ...(instructions ? { instructions } : {}),
    ...(prompts === undefined ? {} : { prompts: prompts as Named[] }),
    ...(resources === undefined ? {} : { resources: resources as RememberedListing["resources"] }),
    ...(templates === undefined ? {} : { templates: templates as RememberedListing["templates"] }),
    ...(skills === undefined ? {} : { skills: skills as McpSkill[] }),
  }
}

const optionalList = (value: unknown, valid: (item: Record<string, unknown>) => boolean) =>
  value === undefined || (Array.isArray(value) && value.every((item) => record(item) && valid(item)))
const named = (item: Record<string, unknown>) => typeof item.name === "string" && item.name !== ""

const record = (value: unknown): value is Record<string, unknown> => typeof value === "object" && value !== null && !Array.isArray(value)
const isTool = (value: unknown): value is RememberedTool => record(value) && typeof value.name === "string" && value.name !== "" && record(value.inputSchema) && value.inputSchema.type === "object"
