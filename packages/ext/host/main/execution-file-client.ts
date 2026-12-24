import { spawn } from "node:child_process"
import { ByteSize, Effect, PlatformError, Stream, Sink } from "effect"
import { FSUtil } from "@opencode/util/fs-util"
import { Failed } from "@opencode/core/environment/files"
import type { ExecutionFiles } from "@opencode/util/codepuppy-execution"
import type { FenceRevisionCommand } from "../shared/execution-wire"
import {
  decodeFileError,
  decodeFileValue,
  fileMessageReader,
  frameFileMessage,
  type FileRequest,
  type FileReply,
} from "./execution-file-protocol"

/** One ready worker per revision; retiring one never cancels an admitted operation. */
export async function createExecutionFileClient(
  initialProfile: string,
  start: (file: string, profile: string) => ReturnType<typeof spawn>,
  workerFile: string,
) {
  const workers = new Set<Awaited<ReturnType<typeof launch>>>()
  let sequence = 0
  let closed = false
  let profile = initialProfile
  let appliedRevision = 0
  async function launch(nextProfile = profile) {
    const child = start(workerFile, nextProfile)
    const pending = new Map<
      number,
      { resolve: (reply: Extract<FileReply, { id: number }>) => void; reject: (cause: Error) => void }
    >()
    let retired = false
    let dead = false
    let readyResolve: () => void
    let readyReject: (cause: Error) => void
    const ready = new Promise<void>((resolve, reject) => {
      readyResolve = resolve
      readyReject = reject
    })
    const drain = () => {
      if (retired && pending.size === 0) child.stdin?.end()
    }
    const failed = (cause: Error) => {
      dead = true
      readyReject(cause)
      for (const call of pending.values()) call.reject(cause)
      pending.clear()
    }
    child.on("error", failed)
    child.on("exit", () => {
      failed(new Error("file worker unavailable"))
      workers.delete(worker)
    })
    child.stderr?.on("data", () => {
      /* Protocol errors return through framed stdout; never forward file contents to logs. */
    })
    child.stdout?.on(
      "data",
      fileMessageReader((value) => {
        if ("ready" in value) {
          readyResolve()
          return
        }
        if (!("ok" in value)) return
        pending.get(value.id)?.resolve(value)
        pending.delete(value.id)
        drain()
      }),
    )
    const worker = {
      profile: nextProfile,
      retire() {
        retired = true
        drain()
      },
      request(port: FileRequest["port"], method: string, args: unknown[]) {
        if (dead) return Promise.reject(new Error("file worker unavailable"))
        const id = ++sequence
        return new Promise<Extract<FileReply, { id: number }>>((resolve, reject) => {
          pending.set(id, { resolve, reject })
          child.stdin!.write(frameFileMessage({ id, port, method, args }), (error) => {
            if (error) failed(error)
          })
        })
      },
    }
    workers.add(worker)
    await ready
    return worker
  }
  let current = await launch()
  const recoveries = new WeakMap<typeof current, Promise<typeof current>>()
  const request = (port: FileRequest["port"], method: string, args: unknown[]) =>
    Effect.tryPromise({
      try: async () => {
        const worker = current
        if (closed) throw new Error("file worker unavailable")
        const reply = await worker.request(port, method, args).catch(async () => {
          if (closed) throw new Error("file worker unavailable")
          const recovery =
            recoveries.get(worker) ??
            launch(worker.profile)
              .then((next) => {
                if (current === worker) current = next
                return next
              })
              .catch((cause: unknown) => {
                recoveries.delete(worker)
                throw cause
              })
          recoveries.set(worker, recovery)
          const replacement = await recovery
          try {
            return await replacement.request(port, method, args)
          } finally {
            if (current !== replacement) replacement.retire()
          }
        })
        return reply
      },
      catch: () =>
        new Failed({ path: typeof args[0] === "string" ? args[0] : "", cause: new Error("file worker unavailable") }),
    }).pipe(
      Effect.flatMap((reply) =>
        reply.ok
          ? Effect.succeed(decodeFileValue(port, method, reply.value))
          : Effect.fail(decodeFileError(reply.error)),
      ),
    )
  const byteCount = (value: unknown) =>
    typeof value === "string" ? ByteSize.toNumberUnsafe(ByteSize.fromStringUnsafe(value)) : Number(value ?? 0)
  const fileMethods = ["read", "write", "stat", "list", "remove", "move", "mkdir"] as const
  const files = Object.fromEntries(
    fileMethods.map((method) => [method, (...args: unknown[]) => request("files", method, args)]),
  ) as unknown as ExecutionFiles
  const fsError = (method: string, args: unknown[]) =>
    request("fsUtil", method, args).pipe(
      Effect.mapError((error) =>
        error instanceof Failed || (error instanceof Error && "path" in error)
          ? PlatformError.systemError({
              _tag: "Unknown",
              module: "FileSystem",
              method,
              pathOrDescriptor: String(args[0] ?? ""),
              cause: error,
            })
          : error,
      ),
    )
  return {
    files,
    fsUtil(original: FSUtil.Interface): FSUtil.Interface {
      const methods = Object.fromEntries(
        Object.keys(original)
          .filter((key) => typeof original[key as keyof FSUtil.Interface] === "function")
          .map((method) => [method, (...args: unknown[]) => fsError(method, args)]),
      )
      const remote = { ...original, ...methods } as FSUtil.Interface
      const unavailable = (method: string, path: string) =>
        PlatformError.systemError({
          _tag: "Unknown",
          module: "FileSystem",
          method,
          pathOrDescriptor: path,
          cause: new Error("file worker does not expose persistent handles"),
        })
      return {
        ...remote,
        globMatch: original.globMatch,
        isDir: (path) => fsError("isDir", [path]).pipe(Effect.orElseSucceed(() => false)) as Effect.Effect<boolean>,
        isFile: (path) => fsError("isFile", [path]).pipe(Effect.orElseSucceed(() => false)) as Effect.Effect<boolean>,
        existsSafe: (path) =>
          fsError("existsSafe", [path]).pipe(Effect.orElseSucceed(() => false)) as Effect.Effect<boolean>,
        resolve: (path) => fsError("resolve", [path]).pipe(Effect.orElseSucceed(() => path)) as Effect.Effect<string>,
        open: (path) => Effect.fail(unavailable("open", path)),
        watch: (path) => Stream.fail(unavailable("watch", path)),
        sink: (path, options) =>
          Sink.collect<Uint8Array>().pipe(
            Sink.mapEffect((chunks) => remote.writeFile(path, Buffer.concat(chunks), options)),
          ),
        stream: (path, options) =>
          Stream.unfold(byteCount(options?.offset), (offset) => {
            const end =
              options?.bytesToRead === undefined ? Infinity : byteCount(options.offset) + byteCount(options.bytesToRead)
            const length = Math.min(options?.chunkSize ?? 64 * 1024, end - offset)
            if (length <= 0) return Effect.succeed(undefined)
            return (
              fsError("streamRange", [path, offset, length]) as Effect.Effect<Uint8Array, PlatformError.PlatformError>
            ).pipe(Effect.map((bytes) => (bytes.length ? ([bytes, offset + bytes.length] as const) : undefined)))
          }),
        makeTempDirectoryScoped: (options) =>
          Effect.acquireRelease(remote.makeTempDirectory(options), (path) =>
            remote.remove(path, { recursive: true, force: true }).pipe(Effect.orDie),
          ),
        makeTempFileScoped: (options) =>
          Effect.acquireRelease(remote.makeTempFile(options), (path) =>
            remote.remove(path, { force: true }).pipe(Effect.orDie),
          ),
      }
    },
    async revise(next: Pick<FenceRevisionCommand, "revision" | "profile">) {
      if (closed) throw new Error("file worker unavailable")
      if (next.revision <= appliedRevision) return false
      const ready = await launch(next.profile)
      // Readiness may finish after a newer worker has already become current.
      if (closed || next.revision <= appliedRevision) {
        ready.retire()
        if (closed) throw new Error("file worker unavailable")
        return false
      }
      profile = next.profile
      const previous = current
      current = ready
      appliedRevision = next.revision
      previous.retire()
      return true
    },
    close() {
      closed = true
      workers.forEach((worker) => worker.retire())
    },
  }
}
