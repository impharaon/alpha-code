import { serialize, deserialize } from "node:v8"
import { Option, PlatformError } from "effect"
import { FSUtil } from "@opencode/util/fs-util"
import { Failed, NotFound, WrongKind } from "@opencode/core/environment/files"
import type { ExecutionFileType } from "@opencode/util/codepuppy-execution"

export type FileRequest = { id: number; port: "files" | "fsUtil"; method: string; args: unknown[] }
type Errno = { message: string; code?: string; errno?: number; syscall?: string; path?: string }
export type FileError =
  | { tag: "NotFound"; path: string }
  | { tag: "WrongKind"; path: string; actual: ExecutionFileType }
  | { tag: "Failed"; path: string; cause: Errno }
  | {
      tag: "PlatformError"
      reason: {
        _tag: "BadArgument" | PlatformError.SystemErrorTag
        module: string
        method: string
        description?: string
        syscall?: string
        pathOrDescriptor?: string | number
        cause: Errno
      }
    }
  | { tag: "FileSystemError"; method: string; cause: Errno }
export type FileReply =
  | { ready: true }
  | { id: number; ok: true; value: unknown }
  | { id: number; ok: false; error: FileError }

export function frameFileMessage(value: FileRequest | FileReply) {
  const body = serialize(value)
  const header = Buffer.alloc(4)
  header.writeUInt32BE(body.length)
  return Buffer.concat([header, body])
}
/**
 * alpha-work#233: a pipe delivers a frame in 64 KiB chunks; they are kept as they arrive and joined once the frame is
 * complete, so a large reply (a protected store of tens of MB) costs copying proportional to its size, not its square.
 */
export function fileMessageReader(receive: (value: FileRequest | FileReply) => void) {
  let chunks: Buffer[] = []
  let buffered = 0
  let frame: number | undefined
  return (bytes: Uint8Array) => {
    chunks.push(Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength))
    buffered += bytes.length
    while (true) {
      if (frame === undefined) {
        if (buffered < 4) return
        if (chunks[0]!.length < 4) chunks = [Buffer.concat(chunks, buffered)]
        frame = chunks[0]!.readUInt32BE(0) + 4
      }
      if (buffered < frame) return
      const joined = chunks.length === 1 ? chunks[0]! : Buffer.concat(chunks, buffered)
      const value = deserialize(joined.subarray(4, frame)) as FileRequest | FileReply
      const rest = joined.subarray(frame)
      chunks = rest.length ? [rest] : []
      buffered = rest.length
      frame = undefined
      receive(value)
    }
  }
}
function errno(cause: unknown): Errno {
  const source = cause as NodeJS.ErrnoException | undefined
  return {
    message: source?.message ?? String(cause),
    code: source?.code,
    errno: source?.errno,
    syscall: source?.syscall,
    path: source?.path,
  }
}
export function encodeFileError(error: unknown): FileError {
  if (error instanceof NotFound) return { tag: "NotFound", path: error.path }
  if (error instanceof WrongKind) return { tag: "WrongKind", path: error.path, actual: error.actual }
  if (error instanceof PlatformError.PlatformError)
    return {
      tag: "PlatformError",
      reason: {
        _tag: error.reason._tag,
        module: error.reason.module,
        method: error.reason.method,
        description: error.reason.description,
        ...(error.reason._tag !== "BadArgument"
          ? { syscall: error.reason.syscall, pathOrDescriptor: error.reason.pathOrDescriptor }
          : {}),
        cause: errno(error.reason.cause),
      },
    }
  if (error instanceof FSUtil.FileSystemError)
    return { tag: "FileSystemError", method: error.method, cause: errno(error.cause) }
  return {
    tag: "Failed",
    path: error instanceof Failed ? error.path : "",
    cause: errno(error instanceof Failed ? error.cause : error),
  }
}
export function decodeFileError(error: FileError) {
  const cause = (value: Errno) => Object.assign(new Error(value.message), value)
  if (error.tag === "NotFound") return new NotFound({ path: error.path })
  if (error.tag === "WrongKind") return new WrongKind({ path: error.path, actual: error.actual })
  if (error.tag === "Failed") return new Failed({ path: error.path, cause: cause(error.cause) })
  if (error.tag === "FileSystemError")
    return new FSUtil.FileSystemError({ method: error.method, cause: cause(error.cause) })
  const reason = { ...error.reason, cause: cause(error.reason.cause as Errno) }
  return reason._tag === "BadArgument"
    ? PlatformError.badArgument(reason)
    : PlatformError.systemError({ ...reason, _tag: error.reason._tag as PlatformError.SystemErrorTag })
}

// FileSystem.Info contains Effect Options with prototype tags; V8 alone would drop those tags.
export function encodeFileValue(port: FileRequest["port"], method: string, value: unknown) {
  if (port !== "fsUtil" || (method !== "stat" && method !== "lstat") || !value || typeof value !== "object")
    return value
  return Object.fromEntries(
    Object.entries(value).map(([key, item]) => [
      key,
      Option.isOption(item) ? (Option.isSome(item) ? { _tag: "Some", value: item.value } : { _tag: "None" }) : item,
    ]),
  )
}
export function decodeFileValue(port: FileRequest["port"], method: string, value: unknown) {
  if (port !== "fsUtil" || (method !== "stat" && method !== "lstat") || !value || typeof value !== "object")
    return value
  return Object.fromEntries(
    Object.entries(value).map(([key, item]) => [
      key,
      item && typeof item === "object" && "_tag" in item
        ? item._tag === "Some" && "value" in item
          ? Option.some(item.value)
          : item._tag === "None"
            ? Option.none()
            : item
        : item,
    ]),
  )
}
