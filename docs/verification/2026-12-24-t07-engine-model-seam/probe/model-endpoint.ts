// A model on 127.0.0.1 that this process owns. It keeps every request as it came over the wire and sees who hangs up.
import http from "node:http"
import type { AddressInfo } from "node:net"

export type Answer = {
  status?: number
  headers?: Record<string, string>
  /** Written one after the other, each in a turn of its own, so that a reader gets them as separate chunks. */
  parts?: readonly string[]
  /** After the parts, wait for the client to hang up instead of ending the answer. */
  hold?: boolean
  /** Send no headers at all until the client hangs up. */
  silent?: boolean
  /** Break the connection after the parts, in the middle of the answer. */
  cut?: boolean
}
export type Seen = {
  method: string
  path: string
  headers: Record<string, string>
  text: string
  body: any
  answeredWith: number | null
  /** The client closed the connection before the answer was over. */
  hungUp: boolean
}

export async function modelEndpoint(answer: (request: Seen) => Answer) {
  const requests: Seen[] = []
  const server = http.createServer((request, response) => {
    let text = ""
    request.setEncoding("utf8")
    request.on("data", (part) => (text += part))
    request.on("end", async () => {
      const seen: Seen = {
        method: request.method!, path: request.url!, text, answeredWith: null, hungUp: false,
        headers: Object.fromEntries(Object.entries(request.headers).map(([name, value]) => [name, String(value)])),
        body: (() => { try { return JSON.parse(text) } catch { return undefined } })(),
      }
      requests.push(seen)
      const gone = new Promise<void>((done) => response.once("close", () => { seen.hungUp = !response.writableFinished; done() }))
      const { status = 200, headers = { "content-type": "text/event-stream" }, parts = [], hold, silent, cut } = answer(seen)
      if (silent) return void (await gone)
      seen.answeredWith = status
      response.writeHead(status, headers)
      response.flushHeaders()
      for (const part of parts) {
        if (response.destroyed) return
        response.write(part)
        await new Promise((next) => setTimeout(next, 2))
      }
      if (hold) return void (await gone)
      if (cut) return void response.destroy()
      response.end()
    })
  })
  await new Promise<void>((ready) => server.listen(0, "127.0.0.1", ready))
  return {
    origin: `http://127.0.0.1:${(server.address() as AddressInfo).port}`,
    requests,
    close: () => { server.closeAllConnections(); server.close() },
  }
}
export type ModelEndpoint = Awaited<ReturnType<typeof modelEndpoint>>
