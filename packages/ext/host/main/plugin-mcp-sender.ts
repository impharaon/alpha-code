import type { PluginMcpSender } from "@opencode/util/codepuppy-plugin-mcp"
import * as http from "node:http"
import { Readable } from "node:stream"

/** The answers that never have a body, for which `Response` takes none. */
const WITHOUT_BODY = [204, 205, 304]

/**
 * Sends a request to a connector on this computer through the policy proxy, as `fetch` would: the fence keeps the engine
 * from every other port, and Node's `fetch` takes no proxy for one request.
 */
export const sendThroughProxy: PluginMcpSender = async (request, proxy) => {
  const target = new URL(request.url)
  target.hash = ""
  const by = new URL(proxy.url)
  const body = Buffer.from(await request.arrayBuffer())
  return new Promise<Response>((resolve, reject) => {
    const sent = http.request(
      {
        host: by.hostname,
        port: by.port,
        method: request.method,
        path: target.href,
        headers: { ...Object.fromEntries(request.headers), host: target.host, ...proxy.headers },
        signal: request.signal,
        // One of its own: the shared one keeps connections, and goes by the proxy of the environment.
        agent: false,
      },
      (answer) => {
        const headers = new Headers()
        for (let at = 0; at < answer.rawHeaders.length; at += 2)
          headers.append(answer.rawHeaders[at]!, answer.rawHeaders[at + 1]!)
        const status = answer.statusCode!
        const isEmpty = request.method === "HEAD" || WITHOUT_BODY.includes(status)
        if (isEmpty) answer.resume()
        const content = isEmpty ? null : (Readable.toWeb(answer) as unknown as ReadableStream<Uint8Array>)
        resolve(new Response(content, { status, statusText: answer.statusMessage, headers }))
      },
    )
    sent.on("error", (error) => reject(request.signal.aborted ? request.signal.reason : error))
    sent.end(body.length > 0 ? body : undefined)
  })
}
