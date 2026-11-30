import { Context, Effect, Layer } from "effect"
import { ChildProcessSpawner, make } from "effect/process/ChildProcessSpawner"
import { readFile } from "node:fs/promises"
import { AppProcess } from "../../util/src/process"
import { CrossSpawnSpawner } from "../../util/src/cross-spawn-spawner"
import { LayerNode } from "../../util/src/effect/layer-node"
import { executionHost, type ExecutionOrigin } from "../../util/src/codepuppy-execution"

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
  return Effect.runPromise(host.files(origin).read(path)).then((result) => Buffer.from(result.bytes))
}
