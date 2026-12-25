export * as FSUtil from "./fenced-fs-util"

import { Context, Effect, Layer, Sink, Stream } from "effect"
import { FSUtil } from "../../util/src/fs-util"
import { ExecutionScope, executionHost } from "@opencode/util/codepuppy-execution"

export const Service = FSUtil.Service
export type Service = FSUtil.Service
export type Interface = FSUtil.Interface
export type Error = FSUtil.Error
export type UpOptions = FSUtil.UpOptions
export const FileSystemError = FSUtil.FileSystemError
export type FileSystemError = FSUtil.FileSystemError
export const isAccessDenied = FSUtil.isAccessDenied
export const mimeType = FSUtil.mimeType
export const normalizePath = FSUtil.normalizePath
export const resolve = FSUtil.resolve
export const windowsPath = FSUtil.windowsPath
export const ignoredDirectories = FSUtil.ignoredDirectories
export const ignoreGlobs = FSUtil.ignoreGlobs
export const overlaps = FSUtil.overlaps
export const contains = FSUtil.contains

function fenced(original: Interface): Interface {
  if (process.platform !== "darwin") return original
  const port = Effect.gen(function* () {
    const host = executionHost()
    if (!host) return yield* Effect.die(new globalThis.Error("execution file host missing before engine startup"))
    const scope = yield* ExecutionScope
    return host.fsUtil(scope?.origin)
  })
  const methods = Object.fromEntries(
    Object.keys(original)
      .filter(
        (key) =>
          typeof original[key as keyof Interface] === "function" &&
          !["globMatch", "stream", "sink", "watch"].includes(key),
      )
      .map((key) => [
        key,
        (...args: unknown[]) =>
          port.pipe(
            Effect.flatMap((fs) => {
              const method = fs[key as keyof Interface] as (...args: unknown[]) => Effect.Effect<unknown, Error>
              return method(...args)
            }),
          ),
      ]),
  )
  return {
    ...original,
    ...methods,
    stream: (path, options) => Stream.unwrap(port.pipe(Effect.map((fs) => fs.stream(path, options)))),
    watch: (path, options) => Stream.unwrap(port.pipe(Effect.map((fs) => fs.watch(path, options)))),
    sink: (path, options) => Sink.unwrap(port.pipe(Effect.map((fs) => fs.sink(path, options)))),
  }
}
export const layer = Layer.flatMap(FSUtil.layer, (context) =>
  Layer.succeed(Service, fenced(Context.get(context, Service))),
)
export const node = FSUtil.node.mapLayer((layer) =>
  Layer.flatMap(layer, (context) => Layer.succeed(Service, fenced(Context.get(context, Service)))),
)
