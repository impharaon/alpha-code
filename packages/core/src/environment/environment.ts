import { CrossSpawnSpawner } from "@opencode/util/cross-spawn-spawner"
import { makeLocationNode } from "@opencode/util/effect/app-node"
import { Context, Effect, Layer } from "effect"
import { ExecutionScope, executionHost, type ExecutionFileError, type ExecutionFiles } from "@opencode/util/codepuppy-execution"
import { ChildProcessSpawner, make } from "effect/process/ChildProcessSpawner"
import { Failed, NotFound, WrongKind, type Files } from "./files.js"
import { makeFiles } from "./exec-defaults.js"
import { makeLocalDriver } from "./local.js"
import { Location } from "../location.js"
import { Workspace } from "../workspace.js"

export interface Interface {
  readonly files: Files
  readonly spawner: ChildProcessSpawner["Service"]
}

export class Service extends Context.Service<Service, Interface>()("@opencode/Environment") {}

const layer = Layer.effect(
  Service,
  Effect.gen(function* () {
    const spawner = yield* ChildProcessSpawner
    const location = yield* Location.Service
    const workspace = yield* Workspace.Service
    const driver = location.workspaceID
      ? yield* workspace.connect(location.workspaceID).pipe(
          // Environment has no error channel; an unknown or destroyed placement is a configuration defect by design.
          Effect.mapError(
            (cause) => new Error(`Failed to bind Environment to workspace ${location.workspaceID}`, { cause }),
          ),
          Effect.orDie,
        )
      : executionHost() ? executionDriver() : makeLocalDriver(spawner)
    return Service.of({ files: makeFiles(driver), spawner: driver.spawner })
  }),
)

// ADR-051: keep placement Location-scoped and choose the execution port at call time.
function executionDriver() {
  const host = executionHost()!
  const call = <A, E>(run: (files: ExecutionFiles) => Effect.Effect<A, E>) => Effect.gen(function* () {
    const scope = yield* ExecutionScope
    return yield* run(host.files(scope?.origin))
  })
  const failed = (error: ExecutionFileError) => error instanceof Failed ? error : new Failed({ path: error.path, cause: "cause" in error ? error.cause : error })
  const missing = (error: ExecutionFileError) => error._tag === "Environment.NotFound"
    ? error instanceof NotFound ? error : new NotFound({ path: error.path })
    : failed(error)
  const restore = (error: ExecutionFileError) => error._tag === "Environment.WrongKind"
    ? error instanceof WrongKind ? error : new WrongKind({ path: error.path, actual: error.actual })
    : missing(error)
  const overrides: Files = {
    read: (path, range) => call((files) => files.read(path, range)).pipe(Effect.mapError(restore)),
    write: (path, bytes) => call((files) => files.write(path, bytes)).pipe(Effect.mapError(failed)),
    stat: (path) => call((files) => files.stat(path)).pipe(Effect.mapError(missing)),
    list: (path) => call((files) => files.list(path)).pipe(Effect.mapError(restore)),
    remove: (path) => call((files) => files.remove(path)).pipe(Effect.mapError(failed)),
    move: (from, to) => call((files) => files.move(from, to)).pipe(Effect.mapError(missing)),
    mkdir: (path) => call((files) => files.mkdir(path)).pipe(Effect.mapError(failed)),
  }
  return {
    overrides,
    spawner: make((command) => Effect.gen(function* () {
      const scope = yield* ExecutionScope
      return yield* host.spawner(scope?.origin).spawn(command)
    })),
  }
}

export const node = makeLocationNode({
  service: Service,
  layer,
  deps: [CrossSpawnSpawner.node, Location.node, Workspace.node],
})

export * as EnvironmentService from "./environment.js"
