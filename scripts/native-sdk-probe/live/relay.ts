// The only way from the engine to a real provider. The engine is given this address and a placeholder for the key; the relay counts a
// request, puts the key in and sends it once. It keeps of an exchange what the report says and nothing of its content.
import { once } from "node:events"
import http from "node:http"
import type { AddressInfo } from "node:net"
import { homedir, userInfo } from "node:os"
import type { Entry, Ledger } from "./ledger"

export interface Round {
  /** Its number in the ledger, or why it was not sent. */
  round?: number
  refused?: string
  request: string
  /** What the plugin of this run wrote on the request, so that its hooks can be told from those of another one. */
  hook?: string
  /** Whether the request gives the model the result of a tool. */
  toolContinuation: boolean
  outputLimit: number | null
  status?: number
  /** The connection to the provider broke, or the engine hung up before the answer was over. */
  failed?: string
  hungUp: boolean
  /** The numbers of the provider's own bill, and none of its words. */
  usage?: Record<string, unknown>
  firstByteMs?: number
  totalMs?: number
}

export interface Relay { origin: string; rounds: Round[]; close(): void }

/** The header the plugin of a run marks a request with. It ends here. */
export const MARK = "x-live-round"
const DROPPED = new Set([MARK, "host", "connection", "keep-alive", "transfer-encoding", "content-length", "accept-encoding", "expect"])
/** What `fetch` has already undone in the answer. */
const UNDONE = new Set(["content-encoding", "content-length", "transfer-encoding", "connection", "keep-alive"])

const lastIsToolResult = (body: any) => {
  const last = body?.messages?.at(-1)
  return last?.role === "tool" || (Array.isArray(last?.content) && last.content.some((part: any) => part?.type === "tool_result"))
}

/** The numbers in an object, at any depth. */
const numbers = (value: unknown): unknown =>
  typeof value === "number" ? value : value && typeof value === "object" && !Array.isArray(value) ? Object.fromEntries(Object.entries(value).map(([key, item]) => [key, numbers(item)]).filter(([, item]) => item !== undefined)) : undefined

/** Reads the usage of a streamed answer as it goes by. A provider says it at the end of a chat, and at both ends of a message. */
function usageOf() {
  const decoder = new TextDecoder()
  let unread = ""
  let usage: Record<string, unknown> | undefined
  return {
    read(chunk: Uint8Array) {
      unread += decoder.decode(chunk, { stream: true })
      const lines = unread.split("\n")
      unread = lines.pop()!
      for (const line of lines) {
        if (!line.startsWith("data:") || !line.includes('"usage"')) continue
        try {
          const said = JSON.parse(line.slice(5))
          const found = numbers(said.usage ?? said.message?.usage)
          if (found) usage = { ...usage, ...(found as Record<string, unknown>) }
        } catch {}
      }
    },
    said: () => usage,
  }
}

export async function startRelay({ target, credential, placeholder, limit, maxOutput, ledger, entry }: {
  target: URL
  /** Read when it is needed, and never written anywhere. */
  credential: () => string
  placeholder: string
  /** How many rounds this run may use. */
  limit: number
  /** A request that lets the model write more than this is not sent. */
  maxOutput: number
  ledger: Ledger
  entry: Entry
}): Promise<Relay> {
  const local = ["127.0.0.1", "localhost", "[::1]"].includes(target.hostname)
  if (target.protocol !== "https:" && !local) throw new Error("a key goes over https only")
  if (target.username || target.password) throw new Error("the address of a provider holds no key")
  const rounds: Round[] = []
  let sent = 0
  const server = http.createServer(async (request, response) => {
    const chunks: Buffer[] = []
    for await (const chunk of request) chunks.push(chunk as Buffer)
    const body = Buffer.concat(chunks)
    const text = body.toString("utf8")
    const json = (() => { try { return JSON.parse(text) } catch { return undefined } })()
    const round: Round = {
      request: `${request.method} ${new URL(request.url!, "http://relay").pathname}`, toolContinuation: lastIsToolResult(json),
      outputLimit: json?.max_tokens ?? json?.max_completion_tokens ?? null, hungUp: false,
      ...(request.headers[MARK] ? { hook: String(request.headers[MARK]) } : {}),
    }
    rounds.push(round)
    // The engine does not send a 400 again, so a refusal ends the turn.
    const refuse = (why: string) => {
      round.refused = why
      round.status = 400
      response.writeHead(400, { "content-type": "application/json" }).end(JSON.stringify({ error: { type: "invalid_request_error", message: `Not sent: ${why}` } }))
    }
    const headers: Record<string, string> = {}
    let keyed = false
    for (const [name, value] of Object.entries(request.headers)) {
      if (value === undefined || DROPPED.has(name)) continue
      const said = String(value)
      headers[name] = said.replaceAll(placeholder, credential)
      keyed ||= said.includes(placeholder)
    }
    if (!keyed) return refuse("the engine gave no key for it")
    if ([homedir(), `/Users/${userInfo().username}`].some((own) => text.includes(own) || JSON.stringify(headers).includes(own))) return refuse("it names a folder of the user of this machine")
    if (round.outputLimit === null || round.outputLimit > maxOutput) return refuse(`it lets the model write ${round.outputLimit ?? "without a limit"} and not up to ${maxOutput} tokens`)
    if (sent >= limit) return refuse(`this run may use ${limit} rounds`)
    try {
      round.round = ledger.take(entry)
    } catch (error) {
      return refuse((error as Error).message)
    }
    if (round.round === undefined) return refuse(`all ${ledger.total} rounds are used`)
    sent++

    const began = performance.now()
    const usage = usageOf()
    const since = () => Math.round(performance.now() - began)
    const hangUp = new AbortController()
    response.once("close", () => {
      if (response.writableFinished) return
      round.hungUp = round.failed === undefined
      hangUp.abort()
    })
    try {
      const url = target.origin + request.url!
      const answer = await fetch(url, { method: request.method, headers, body, redirect: "manual", signal: hangUp.signal })
      round.status = answer.status
      response.writeHead(answer.status, Object.fromEntries([...answer.headers].filter(([name]) => !UNDONE.has(name))))
      response.flushHeaders()
      for await (const chunk of answer.body ?? []) {
        round.firstByteMs ??= since()
        usage.read(chunk)
        // Reads on when the engine has read. A hang-up ends the wait.
        if (!response.write(chunk)) await once(response, "drain", { signal: hangUp.signal })
      }
      response.end()
    } catch (error) {
      if (!hangUp.signal.aborted) {
        round.failed = (error as Error).name
        // The engine sees what happened: a connection that broke.
        response.destroy()
      }
    } finally {
      round.totalMs = since()
      round.usage = usage.said()
    }
  })
  await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready))
  return { origin: `http://127.0.0.1:${(server.address() as AddressInfo).port}`, rounds, close: () => { server.closeAllConnections(); server.close() } }
}
