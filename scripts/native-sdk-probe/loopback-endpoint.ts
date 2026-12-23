// The model or gateway of one T12 scenario: a raw TCP server on 127.0.0.1 that speaks HTTP/1.1 and SSE. It is the
// witness of the verification. It runs in another process than the SDK, counts every request that reaches the socket,
// and sees for itself when the other side hangs up. It serves one route, method, path and query; anything else is a 404.
// Given a list of answers it gives one to each request, in order, and a 404 to a request nobody expected.
import { createServer, type AddressInfo, type Server, type Socket } from "node:net"

export type ReceivedRequest = {
  method: string
  path: string
  headers: Record<string, string>
  body: string
  /** The request as it came over the wire, for searches that must not miss a place. */
  raw: string
}
export type Answer = {
  status: number
  headers?: Record<string, string>
  /** Sent at once. */
  first: string
  /** Sent when `release` is called, not before. Without it the answer ends after `first`. */
  held?: string
  /** Keep the request without answering anything, not even the status line. */
  silent?: boolean
}

const NOT_FOUND: Answer = { status: 404, headers: { "content-type": "application/json" }, first: '{"error":{"message":"no such route"}}' }

/** Not a divisor of any event, so that events, lines and JSON tokens are cut in the middle. */
const CHUNK_BYTES = 97

export class LoopbackEndpoint {
  readonly requests: ReceivedRequest[] = []
  /** The status of each answer that was begun. */
  readonly answeredWith: number[] = []
  connections = 0
  open = 0
  /** The other side hung up while a part of the answer was still held back. */
  disconnectedWhileHeld = false
  heldPartSent = false
  #server: Server
  #sockets = new Set<Socket>()
  #release = Promise.withResolvers<void>()
  #disconnected = Promise.withResolvers<void>()
  #received = Promise.withResolvers<void>()

  private constructor(private readonly route: string, private readonly answers: Answer | readonly Answer[]) {
    this.#server = createServer(socket => this.#serve(socket))
  }

  /** `route` is the one request line it answers, such as `POST /v1/messages?beta=true`. */
  static async start(route: string, answer: Answer | readonly Answer[]) {
    const endpoint = new LoopbackEndpoint(route, answer)
    await new Promise<void>((resolve, reject) => {
      endpoint.#server.once("error", reject)
      endpoint.#server.listen(0, "127.0.0.1", resolve)
    })
    return endpoint
  }

  get origin() {
    return "http://127.0.0.1:" + (this.#server.address() as AddressInfo).port
  }

  get received() {
    return this.#received.promise
  }

  get disconnected() {
    return this.#disconnected.promise
  }

  release() {
    this.#release.resolve()
  }

  /** Waits until every connection is gone. `fetch` keeps its own open for a next request, so `hangUp` ends those. */
  close(hangUp = false) {
    this.release()
    if (hangUp) for (const socket of this.#sockets) socket.destroy()
    return new Promise<void>(resolve => this.#server.close(() => resolve()))
  }

  #serve(socket: Socket) {
    this.connections += 1
    this.open += 1
    this.#sockets.add(socket)
    let answering: Answer | undefined
    let bytes = Buffer.alloc(0)
    const waiting = () => answering && (answering.held !== undefined || answering.silent) && !this.heldPartSent
    // A reset is a hang-up too; `close` follows it.
    socket.on("error", () => undefined)
    socket.on("close", () => {
      this.open -= 1
      this.#sockets.delete(socket)
      if (waiting()) this.disconnectedWhileHeld = true
      this.#disconnected.resolve()
    })
    socket.on("data", data => {
      bytes = Buffer.concat([bytes, data])
      for (let request = takeRequest(bytes); request; request = takeRequest(bytes)) {
        bytes = bytes.subarray(request.length)
        const known = request.received.method + " " + request.received.path === this.route
        answering = (known ? this.#answerTo(this.requests.length) : undefined) ?? NOT_FOUND
        this.requests.push(request.received)
        void this.#reply(socket, answering)
      }
    })
  }

  #answerTo(request: number): Answer | undefined {
    return "status" in this.answers ? this.answers : this.answers[request]
  }

  async #reply(socket: Socket, answer: Answer) {
    this.#received.resolve()
    if (answer.silent) return
    this.answeredWith.push(answer.status)
    const headers = { "transfer-encoding": "chunked", ...answer.headers }
    socket.write(`HTTP/1.1 ${answer.status} Scripted\r\n` +
      Object.entries(headers).map(([name, value]) => `${name}: ${value}\r\n`).join("") + "\r\n")
    writeChunks(socket, answer.first)
    if (answer.held !== undefined) {
      await this.#release.promise
      if (socket.destroyed) return
      this.heldPartSent = true
      writeChunks(socket, answer.held)
    }
    socket.write("0\r\n\r\n")
  }
}

function writeChunks(socket: Socket, text: string) {
  const bytes = Buffer.from(text)
  for (let at = 0; at < bytes.length; at += CHUNK_BYTES) {
    const part = bytes.subarray(at, at + CHUNK_BYTES)
    socket.write(Buffer.concat([Buffer.from(part.length.toString(16) + "\r\n"), part, Buffer.from("\r\n")]))
  }
}

/** The first complete request in `bytes`, or nothing until the rest of it arrives. */
function takeRequest(bytes: Buffer) {
  const end = bytes.indexOf("\r\n\r\n")
  if (end < 0) return undefined
  const [line = "", ...rest] = bytes.subarray(0, end).toString("utf8").split("\r\n")
  const headers = Object.fromEntries(rest.map(header => {
    const colon = header.indexOf(":")
    return [header.slice(0, colon).toLowerCase(), header.slice(colon + 1).trim()]
  }))
  const length = end + 4 + Number(headers["content-length"] ?? 0)
  if (bytes.length < length) return undefined
  const [method = "", path = ""] = line.split(" ")
  const received: ReceivedRequest = {
    method, path, headers,
    body: bytes.subarray(end + 4, length).toString("utf8"),
    raw: bytes.subarray(0, length).toString("utf8"),
  }
  return { received, length }
}
