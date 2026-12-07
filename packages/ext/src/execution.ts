import { Cause, Context, Effect, Exit, Layer } from "effect"
import { ChildProcessSpawner, make } from "effect/process/ChildProcessSpawner"
import { readFile } from "node:fs/promises"
import { AppProcess } from "../../util/src/process"
import { CrossSpawnSpawner } from "../../util/src/cross-spawn-spawner"
import { LayerNode } from "../../util/src/effect/layer-node"
import { executionHost, type ExecutionFileError, type ExecutionOrigin } from "../../util/src/codepuppy-execution"
import { unreadableCode } from "./secret-diagnostics"

export const ExtensionExecutionOrigin = Context.Reference<Extract<ExecutionOrigin, { kind: "extension" }> | undefined>(
  "@codepuppy/ExtensionExecutionOrigin",
  { defaultValue: () => undefined },
)

/** AppProcess keeps its streaming, Redacted argv and cancellation contracts; only its spawn port changes. */
export function extensionProcessLayer() {
  const spawner = CrossSpawnSpawner.node.mapLayer((layer) =>
    Layer.flatMap(layer, (context) => {
      const original = Context.get(context, ChildProcessSpawner)
      return Layer.succeed(
        ChildProcessSpawner,
        make((command) =>
          Effect.gen(function* () {
            const origin = yield* ExtensionExecutionOrigin
            return yield* (executionHost()?.spawner(origin ?? { kind: "location", role: "engine" }) ?? original).spawn(
              command,
            )
          }),
        ),
      )
    }),
  )
  return LayerNode.compile(AppProcess.node, { replacements: [CrossSpawnSpawner.node.replace(spawner)] })
}

/** Internal file inspection has no interactive execution scope. The kernel, including symlink resolution, decides. */
export async function readExecutionFile(path: string, origin?: ExecutionOrigin): Promise<Buffer> {
  const host = executionHost()
  if (!host) return readFile(path)
  const exit = await Effect.runPromiseExit(host.files(origin).read(path))
  if (Exit.isSuccess(exit)) return Buffer.from(exit.value.bytes)
  throw executionFileFailure(exit.cause)
}

/**
 * #1994 (DESIGN-desktop-sole-authority-and-ux §4.4.2 point 1): the host's typed failure as an error carrying its errno, so
 * `unreadableCode` sees the code `runPromise` would have hidden inside a FiberFailure. `Environment.NotFound` is ENOENT,
 * `Environment.Failed` carries its cause's own code; a defect, an interruption or a failure without a code stays unnamed.
 * Of several failures, an errno no process could overcome is reported only when every failure has one; never read from text.
 */
export function executionFileFailure(cause: Cause.Cause<ExecutionFileError>): Error {
  const codes = cause.reasons.map((reason) => (Cause.isFailReason(reason) ? fileErrorCode(reason.error) : undefined))
  const code = codes.every((value) => value !== undefined && unreadableCode({ code: value }) !== undefined)
    ? codes[0]
    : codes.find((value) => value !== undefined && unreadableCode({ code: value }) === undefined)
  return Object.assign(new Error("Execution file read failed"), code === undefined ? {} : { code })
}

function fileErrorCode(error: ExecutionFileError): string | undefined {
  if (error._tag === "Environment.NotFound") return "ENOENT"
  if (error._tag === "Environment.WrongKind") return error.actual === "directory" ? "EISDIR" : undefined
  const inner = error.cause && typeof error.cause === "object" ? (error.cause as { code?: unknown }).code : undefined
  return typeof inner === "string" && /^E[A-Z0-9]+$/.test(inner) ? inner : undefined
}
