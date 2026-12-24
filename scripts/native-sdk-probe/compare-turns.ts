// One turn of the engine that asks its models through TypeScript beside the same turn of the one with the Rust AI SDK.
import { isDeepStrictEqual } from "node:util"
import type { Turn } from "./turns"

type Json = Record<string, any>

/** Published beside the answer: a tool runs while it still comes. These events keep their order and not their place among the others. */
const BESIDE = /^(session\.tool\.(progress|success|failed)|session\.metadata\.updated|session\.renamed|session\.usage\.updated|permission\.|shell\.|experimental\.job\.)/
/** What is new in each run although no id says so: the name of a folder, the hash of one, and how long a part took. */
const NEW = new Set(["slug", "projectID", "project_id", "core/instructions", "core/environment", "firstToken", "streamed", "ran", "snapshot"])

function comparable({ trace: _, ...turn }: Turn, atOnce: boolean): Json {
  const events: Json[] = []
  for (const event of turn.events.filter(({ type }) => !BESIDE.test(type))) {
    const last = events.at(-1)
    // How a text is cut into events is no part of it. Whose piece it is, is.
    const rest = (piece: Json | undefined) => ({ ...piece?.data, type: piece?.type, delta: "" })
    if (/\.delta$/.test(event.type) && isDeepStrictEqual(rest(last), rest(event))) events[events.length - 1] = { ...event, data: { ...event.data, delta: last!.data.delta + event.data.delta } }
    else events.push(event)
  }
  // Two requests at once have their hooks in either order, and what each used is added in either order.
  const hooks = atOnce ? turn.hooks.toSorted((a, b) => (a.kind < b.kind ? -1 : a.kind > b.kind ? 1 : 0)) : turn.hooks
  const beside = turn.events.filter(({ type }) => BESIDE.test(type) && !(atOnce && type === "session.usage.updated"))
  return JSON.parse(JSON.stringify({ ...turn, hooks, events, beside, used: atOnce ? eachUsed(turn.events) : undefined }), (key, value) => {
    if (NEW.has(key)) return undefined
    return typeof value === "string" ? value.replace(/\/shell\/[0-9a-f]{40}\//g, "/shell/<folder>/") : value
  })
}
/** The notices add up. This is what each of them added. */
const eachUsed = (events: Json[]) => {
  const sums = events.filter(({ type }) => type === "session.usage.updated").map(({ data }) => [data.cost, data.tokens.input, data.tokens.output, data.tokens.reasoning, data.tokens.cache.read, data.tokens.cache.write] as number[])
  return sums.map((sum, at) => sum.map((count, kind) => count - (sums[at - 1]?.[kind] ?? 0)).join()).sort()
}

export function compared(name: string, ts: Turn, rust: Turn) {
  const [a, b] = [ts, rust].map((turn) => comparable(turn, name.endsWith("a session without a name")))
  return { same: isDeepStrictEqual(a, b), difference: isDeepStrictEqual(a, b) ? "" : firstDifference(a, b) }
}
/** The first line in which two things differ, for whoever has to find out why. */
export const firstDifference = (a: unknown, b: unknown) => {
  const sorted = (_: string, value: unknown) => (value && typeof value === "object" && !Array.isArray(value) ? Object.fromEntries(Object.entries(value).sort(([x], [y]) => (x < y ? -1 : 1))) : value)
  const [x, y] = [a, b].map((value) => JSON.stringify(value, sorted, 1).split("\n"))
  const at = x!.findIndex((line, index) => line !== y![index])
  return `${x!.slice(Math.max(0, at - 2), at + 2).join(" ")} <> ${y!.slice(Math.max(0, at - 2), at + 2).join(" ")}`
}
