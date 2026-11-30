import { Effect, Layer, ManagedRuntime, Result, Stream } from "effect"
import { layer } from "@effect/platform-node/NodeFileSystem"
import { FSUtil } from "@opencode/util/fs-util"
import { makeLocalDriver } from "@opencode/core/environment/local"
import { makeFiles } from "@opencode/core/environment/exec-defaults"
import { make } from "effect/process/ChildProcessSpawner"
import { encodeFileError, encodeFileValue, fileMessageReader, frameFileMessage } from "./execution-file-protocol"

// This entry runs under sandbox-exec. It imports the original implementations, never the L1 adapter.
const runtime = ManagedRuntime.make(FSUtil.layer.pipe(Layer.provide(layer)))
const fsUtil = await runtime.runPromise(FSUtil.Service)
const files = makeFiles(makeLocalDriver(make(() => Effect.die("file worker does not spawn processes"))))
const receive = fileMessageReader((value) => {
  if (!("port" in value)) return
  const request = value
  const methods = request.port === "files" ? files : fsUtil
  const method = methods[request.method as keyof typeof methods] as unknown as (
    ...args: unknown[]
  ) => Effect.Effect<unknown, unknown>
  void runtime
    .runPromise(
      Effect.result(
        Effect.suspend(() =>
          request.port === "fsUtil" && request.method === "streamRange"
            ? Stream.runCollect(
                fsUtil.stream(String(request.args[0]), {
                  offset: Number(request.args[1]),
                  bytesToRead: Number(request.args[2]),
                  chunkSize: Number(request.args[2]),
                }),
              ).pipe(Effect.map((chunks) => Buffer.concat(chunks)))
            : method(...request.args),
        ),
      ),
    )
    .then(
      (result) => {
        process.stdout.write(
          frameFileMessage(
            Result.isSuccess(result)
              ? { id: request.id, ok: true, value: encodeFileValue(request.port, request.method, result.success) }
              : { id: request.id, ok: false, error: encodeFileError(result.failure) },
          ),
        )
      },
      (error: unknown) => {
        process.stdout.write(frameFileMessage({ id: request.id, ok: false, error: encodeFileError(error) }))
      },
    )
})
process.stdin.on("data", receive)
process.stdin.on("end", () => {
  void runtime.dispose().then(() => process.exit(0))
})
process.stdout.write(frameFileMessage({ ready: true }))
