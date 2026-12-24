// alpha-work#233 AC-09: the engine reads protected files through the fenced file worker's stdout pipe, which delivers a
// reply in 64 KiB chunks (measured under Node 22: 621 chunks for a 40.7 MB reply). Re-copying everything buffered on each
// chunk made one 40.7 MB keychain store cost ~1.1 s of engine event-loop time on the first tool call after a restart.
// Red on 6f7df44e8b: a 4 MiB reply in 64 KiB chunks copied ~33x its own size.
import { afterEach, expect, spyOn, test } from "bun:test"
import { fileMessageReader, frameFileMessage, type FileReply } from "../../../ext/host/main/execution-file-protocol"

const spies: { mockRestore(): void }[] = []
afterEach(() => spies.splice(0).forEach((spy) => spy.mockRestore()))

function copiedBytes() {
  const concat = Buffer.concat.bind(Buffer)
  let copied = 0
  spies.push(
    spyOn(Buffer, "concat").mockImplementation(((list: readonly Uint8Array[], length?: number) => {
      const joined = concat(list, length)
      copied += joined.length
      return joined
    }) as typeof Buffer.concat),
  )
  return () => copied
}

function chunks(bytes: Uint8Array, size: number) {
  const parts: Uint8Array[] = []
  for (let at = 0; at < bytes.length; at += size) parts.push(bytes.subarray(at, at + size))
  return parts
}

test("#233 a large reply arriving in pipe-sized chunks is reassembled with copying proportional to its size", () => {
  const bytes = new Uint8Array(4 * 1024 * 1024).map((_, index) => index % 251)
  const framed = frameFileMessage({ id: 7, ok: true, value: { bytes } })
  const received: FileReply[] = []
  const read = fileMessageReader((value) => void received.push(value as FileReply))
  const copied = copiedBytes()
  for (const part of chunks(framed, 64 * 1024)) read(part)
  expect(received).toHaveLength(1)
  expect(received[0]).toMatchObject({ id: 7, ok: true })
  expect(Buffer.from((received[0] as { value: { bytes: Uint8Array } }).value.bytes).equals(Buffer.from(bytes))).toBe(true)
  expect(copied()).toBeLessThanOrEqual(2 * framed.length)
})

test("#233 frames split anywhere, including inside the length header, and several frames per chunk all arrive in order", () => {
  const replies: FileReply[] = [
    { ready: true },
    { id: 1, ok: true, value: { bytes: new Uint8Array([1, 2, 3]) } },
    { id: 2, ok: false, error: { tag: "NotFound", path: "/missing" } },
    { id: 3, ok: true, value: "x".repeat(70_000) },
    { id: 4, ok: true, value: undefined },
  ]
  const stream = Buffer.concat(replies.map((reply) => frameFileMessage(reply)))
  for (const size of [1, 2, 3, 5, 4096, 65_536, stream.length]) {
    const received: unknown[] = []
    const read = fileMessageReader((value) => void received.push(value))
    for (const part of chunks(stream, size)) read(part)
    expect(received).toEqual(replies)
  }
})
