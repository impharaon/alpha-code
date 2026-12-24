export * as CodePuppyShellCapture from "./codepuppy-capture.js"

// north-star:codepuppy-owned — ADR-050: the masked capture behind the shell `capture` hook, as a 2.6.7 OutputStore.
import { createWriteStream } from "node:fs"
import { rename, stat, unlink, writeFile } from "node:fs/promises"
import path from "node:path"
import { Effect, Exit, Scope } from "effect"
import { ProtectedFiles } from "@opencode/schema/codepuppy-protected-files"
import type { Shell } from "@opencode/schema/shell"
import type { ShellCapture as CaptureEvent } from "@opencode/plugin/effect/shell"
import { ExecutionScope } from "@opencode/util/codepuppy-execution"
import { Environment } from "../environment/index.js"
import type { PluginHooks } from "../plugin/hooks.js"
import { ShellCapture } from "./capture.js"

const NOTICE = Buffer.from(ProtectedFiles.MASKING_FAILED_TEXT)

export interface LocalCapture extends ShellCapture.OutputStore {
  readonly write: (chunk: Uint8Array) => Effect.Effect<void>
  readonly dispose: () => Effect.Effect<void>
}

export interface Capture {
  /** Opens the output file once the process has started; nothing raw is ever written to it. */
  readonly open: () => Effect.Effect<LocalCapture, never, Scope.Scope>
  /** The process stream failed or never started: whatever follows stays withheld. */
  readonly withhold: Effect.Effect<void>
  /** Ends a capture whose process never spawned. */
  readonly abandon: Effect.Effect<void>
}

/**
 * Starts the capture of one local command, or returns undefined when no plugin holds the hook. From here on the hook
 * owns every byte that reaches disk: a missing, failing, late or concurrent publication withholds the output, and only
 * a verified replacement file becomes the terminal output. `lost` reports that no output file could be left in place.
 */
export const begin = Effect.fnUntraced(function* (
  hooks: PluginHooks.Interface,
  input: { readonly id: Shell.ID; readonly file: string; readonly lost: () => void },
) {
  if (!(yield* hooks.has("shell", "capture"))) return
  const file = input.file
  let withheld = false
  let announced = false
  let hidden = false
  // A phase interrupted half way (the command was removed) must not count as published.
  let open = false
  let write: ((bytes: Uint8Array) => Promise<void>) | undefined
  let size = 0
  let newlines = 0

  const phase = Effect.fnUntraced(function* (name: CaptureEvent["phase"], bytes = new Uint8Array()) {
    if (open) withheld = true
    open = true
    let active = true
    let inflight: Promise<void> | undefined
    const event: CaptureEvent = {
      id: input.id,
      phase: name,
      file,
      withheld,
      bytes,
      disposition: "hold",
      publish: (chunk) => {
        const fault = () => new Error("Shell capture publication failed")
        if (!active) return Promise.reject(fault())
        if (name === "start" || withheld || inflight || !write) {
          withheld = true
          return Promise.reject(fault())
        }
        const operation = write(chunk).catch(() => {
          withheld = true
          throw fault()
        })
        inflight = operation
        const settled = () => {
          if (inflight === operation) inflight = undefined
        }
        operation.then(settled, settled)
        return operation
      },
    }
    const present = yield* hooks.has("shell", "capture")
    if (!present) withheld = true
    if (present) {
      const exit = yield* hooks
        .trigger("shell", "capture", event)
        .pipe(Effect.provideService(ExecutionScope, undefined), Effect.exit)
      if (Exit.isFailure(exit)) withheld = true
    }
    active = false
    const writing = inflight
    if (writing)
      yield* Effect.promise(() =>
        writing.catch(() => {
          withheld = true
        }),
      )
    if (event.disposition === "withhold" || (name !== "end" && event.disposition === "replace")) withheld = true
    open = false
    return event
  })

  const withhold = Effect.sync(() => {
    withheld = true
  })

  const openFile = Effect.fnUntraced(function* () {
    const stream = createWriteStream(file, { mode: 0o600 })
    stream.on("error", () => {
      withheld = true
    })
    const closed = () =>
      new Promise<void>((resolve) => {
        if (stream.closed) return resolve()
        stream.once("close", resolve)
        stream.end(() => resolve())
      })
    write = (bytes) =>
      new Promise<void>((resolve, reject) => {
        if (!bytes.length) return resolve()
        let written = false
        let drained = false
        let settled = false
        const failed = () => {
          if (settled) return
          settled = true
          stream.off("drain", drain)
          stream.off("error", failed)
          reject(new Error("Shell capture write failed"))
        }
        const complete = () => {
          if (settled || !written || !drained) return
          settled = true
          stream.off("drain", drain)
          stream.off("error", failed)
          size += bytes.length
          for (const byte of bytes) if (byte === 10) newlines++
          resolve()
        }
        const drain = () => {
          drained = true
          complete()
        }
        stream.once("drain", drain)
        stream.once("error", failed)
        try {
          const accepted = stream.write(bytes, (error) => {
            if (error) return failed()
            written = true
            complete()
          })
          if (accepted) drain()
        } catch {
          failed()
        }
      })
    const announce = Effect.promise(async () => {
      if (!withheld || announced) return
      announced = true
      await write!(NOTICE).catch(() => {})
    })
    yield* Effect.promise(
      () =>
        new Promise<void>((resolve) => {
          stream.once("open", () => resolve())
          stream.once("error", () => resolve())
        }),
    )
    yield* announce

    // The terminal file is the hook's verified replacement, or the notice; never what was streamed so far.
    const settle = Effect.fnUntraced(function* (terminal: CaptureEvent) {
      const replacement = terminal.replacement
      const beside =
        replacement !== undefined &&
        path.dirname(path.resolve(replacement.file)) === path.dirname(file) &&
        path.resolve(replacement.file) !== file
      const replaced = yield* Effect.promise(async () => {
        if (withheld || terminal.disposition !== "replace" || !replacement || !beside) return false
        if ((await stat(replacement.file)).size !== replacement.size) return false
        await rename(replacement.file, file)
        size = replacement.size
        newlines = replacement.newlines
        return true
      }).pipe(
        Effect.exit,
        Effect.map((exit) => Exit.isSuccess(exit) && exit.value),
      )
      if (replaced) return
      withheld = true
      hidden = true
      const notice = `${file}.hidden.${crypto.randomUUID()}`
      const saved = yield* Effect.promise(async () => {
        try {
          await writeFile(notice, NOTICE, { mode: 0o600, flag: "wx" })
          await rename(notice, file)
          return true
        } catch {
          await unlink(notice).catch(() => {})
          return false
        }
      })
      if (!saved) {
        input.lost()
        yield* Effect.promise(() => unlink(file).catch(() => {}))
      }
      if (replacement && beside) yield* Effect.promise(() => unlink(replacement.file).catch(() => {}))
    })

    let disposed = false
    const dispose = () =>
      Effect.gen(function* () {
        if (disposed) return
        disposed = true
        yield* announce
        const terminal = yield* phase("end")
        yield* Effect.promise(closed)
        yield* settle(terminal)
      }).pipe(Effect.uninterruptible)
    yield* Effect.addFinalizer(dispose)

    const disk = ShellCapture.createFileStore({
      files: Environment.localFiles,
      storagePath: file,
      retry: false,
      knownSize: () => size,
      newlines: () => newlines,
      writeError: () => undefined,
    })
    const notice = (start: number, length: number) => NOTICE.subarray(start, Math.max(start, start + length))
    return {
      knownSize: () => (hidden ? NOTICE.length : size),
      size: () => (hidden ? Effect.succeed(NOTICE.length) : disk.size()),
      read: (start, length) => (hidden ? Effect.succeed(notice(start, length)) : disk.read(start, length)),
      slice: (start, length) =>
        hidden ? Effect.succeed({ bytes: notice(start, length), size: NOTICE.length }) : disk.slice(start, length),
      newlines: () => (hidden ? 0 : newlines),
      error: () => undefined,
      removeFile: disk.removeFile,
      write: (chunk) =>
        Effect.gen(function* () {
          if (!withheld) yield* phase("chunk", chunk)
          yield* announce
        }),
      dispose,
    } satisfies LocalCapture
  })

  yield* phase("start")
  return {
    open: openFile,
    withhold,
    abandon: withhold.pipe(Effect.andThen(phase("end")), Effect.asVoid),
  } satisfies Capture
})
