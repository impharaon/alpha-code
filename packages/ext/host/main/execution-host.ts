import { withEgressProxyEnv, SIDECAR_EGRESS_NO_PROXY } from "./sidecar-env"
import { randomUUID } from "node:crypto"
import { Effect, ManagedRuntime, Redacted, Sink, Stream } from "effect"
import { ChildProcess } from "effect/process"
import { ChildProcessSpawner, make } from "effect/process/ChildProcessSpawner"
import { CrossSpawnSpawner } from "@opencode/util/cross-spawn-spawner"
import { FSUtil } from "@opencode/util/fs-util"
import { LayerNode } from "@opencode/util/effect/layer-node"
import {
  EXECUTION_FILE_METHODS,
  fenceDecider,
  publishExecutionHost,
  type ExecutionFiles,
  type ExecutionLifecycleHost,
  type ExecutionOrigin,
  type FenceDecision,
} from "@opencode/util/codepuppy-execution"
import { localFiles } from "../../engine/execution-local-files.js"
import { refreshPackageManagerEnvironment } from "../shared/package-manager-environment"
import { projectPackageManagerCommand } from "../../engine/package-manager-spawner"
import { createExecutionFileClient } from "./execution-file-client"
import { fileWorkerLaunch, installExecutionSpawnFloor } from "./execution-spawn-floor"
import { parseUnfenceReply, type UnfenceRequest, type FenceRevisionCommand } from "../shared/execution-wire"
import { WRITE_PROBE_TIMEOUT_MS, type WorkspaceWriteProbeFact } from "./workspace-write-probe"

export async function installExecutionHost(input: {
  profile: string
  originalProxyEnvironment: Record<string, string | undefined>
  workerFile: string
  /** The bundled Node launcher (bootstrap launchers.node); required when the worker file is inside app.asar. */
  nodeExecutable?: string
  post(message: UnfenceRequest): void
}) {
  const launch = fileWorkerLaunch(input.workerFile, input.nodeExecutable)
  const floor = installExecutionSpawnFloor(input.profile, { nodeExecutable: launch.nodeExecutable })
  const runtime = ManagedRuntime.make(LayerNode.compile(LayerNode.group([FSUtil.node, CrossSpawnSpawner.node])))
  const original = await runtime.runPromise(FSUtil.Service)
  const spawner = await runtime.runPromise(ChildProcessSpawner)
  const worker = await createExecutionFileClient(input.profile, floor.spawnFileWorker, launch.workerFile)
  const remote = worker.fsUtil(original)
  let generation: number | undefined
  const pending = new Map<string, (granted: boolean) => void>()
  const decisions = new WeakMap<ExecutionOrigin, Promise<FenceDecision>>()
  const authorize = (origin: Extract<ExecutionOrigin, { kind: "session-tool" }>) => {
    if (generation === undefined) return Promise.resolve(false)
    const id = randomUUID()
    return new Promise<boolean>((resolve) => {
      const settle = (granted: boolean) => {
        clearTimeout(timer)
        pending.delete(id)
        resolve(granted)
      }
      const timer = setTimeout(() => settle(false), WRITE_PROBE_TIMEOUT_MS)
      pending.set(id, settle)
      try {
        input.post({
          type: "codepuppy.execution.unfence",
          id,
          session: { generation: generation!, directory: origin.directory, sessionID: origin.sessionID },
          messageID: origin.messageID,
          callID: origin.callID,
          tool: origin.tool,
        })
      } catch {
        settle(false)
      }
    })
  }
  const decide: ExecutionLifecycleHost["decide"] = (origin) =>
    Effect.gen(function* () {
      if (!origin) return { fenced: true, reason: "no-scope" } as const
      if (origin.kind !== "session-tool") return { fenced: true, reason: "origin" } as const
      const decider = fenceDecider(origin.directory)
      if (!decider) return { fenced: true, reason: "no-decider" } as const
      const previous = decisions.get(origin)
      if (previous) return yield* Effect.promise(() => previous)
      const decision = (async (): Promise<FenceDecision> => {
        const candidate = await decider(origin).catch(() => ({ candidate: false as const, reason: "tier" as const }))
        if (!candidate.candidate) return { fenced: true, reason: "tier" }
        if (!(await authorize(origin))) return { fenced: true, reason: "not-authorized" }
        return { fenced: false, rootSessionID: candidate.rootSessionID, callID: origin.callID }
      })()
      decisions.set(origin, decision)
      return yield* Effect.promise(() => decision)
    })
  // Each is for one command, whose tool call has an origin of its own.
  const fences = new WeakMap<ExecutionOrigin, string>()
  const files: ExecutionLifecycleHost["files"] = (origin) =>
    Object.fromEntries(
      EXECUTION_FILE_METHODS.map((key) => [
        key,
        (...args: unknown[]) =>
          decide(origin).pipe(
            Effect.flatMap((decision) => {
              const selected = decision.fenced ? worker.files : localFiles
              const method = selected[key as keyof ExecutionFiles] as (
                ...args: unknown[]
              ) => Effect.Effect<unknown, unknown>
              return method(...args)
            }),
          ),
      ]),
    ) as unknown as ExecutionFiles
  const fsUtil: ExecutionLifecycleHost["fsUtil"] = (origin) => {
    const select = decide(origin).pipe(Effect.map((decision) => (decision.fenced ? remote : original)))
    const methods = Object.fromEntries(
      Object.keys(original)
        .filter(
          (key) =>
            typeof original[key as keyof FSUtil.Interface] === "function" &&
            !["globMatch", "stream", "watch", "sink"].includes(key),
        )
        .map((key) => [
          key,
          (...args: unknown[]) =>
            select.pipe(
              Effect.flatMap((fs) => {
                const method = fs[key as keyof FSUtil.Interface] as (
                  ...args: unknown[]
                ) => Effect.Effect<unknown, unknown>
                return method(...args)
              }),
            ),
        ]),
    )
    return {
      ...original,
      ...methods,
      stream: (path, options) => Stream.unwrap(select.pipe(Effect.map((fs) => fs.stream(path, options)))),
      watch: (path, options) => Stream.unwrap(select.pipe(Effect.map((fs) => fs.watch(path, options)))),
      sink: (path, options) => Sink.unwrap(select.pipe(Effect.map((fs) => fs.sink(path, options)))),
    }
  }
  const host: ExecutionLifecycleHost = {
    decide,
    within: (origin, profile) => void fences.set(origin, profile),
    files,
    fsUtil,
    spawner: (origin) =>
      make((command) =>
        Effect.gen(function* () {
          const decision = yield* decide(origin)
          const fence = origin && fences.get(origin)
          if (origin) fences.delete(origin)
          yield* Effect.promise(refreshPackageManagerEnvironment)
          const grants: ReturnType<typeof floor.grant>[] = []
          const project = (command: ChildProcess.Command): ChildProcess.Command => {
            if (command._tag === "PipedCommand")
              return ChildProcess.pipeTo(project(command.left), project(command.right), command.options)
            const args = command.args.map((arg) => (Redacted.isRedacted(arg) ? Redacted.value(arg) : arg))
            if (decision.fenced) {
              if (fence === undefined) return command
              const grant = floor.fence(command.command, args, fence)
              grants.push(grant)
              return ChildProcess.make(command.command, command.args, { ...command.options, env: { ...command.options.env, ...grant.environment } })
            }
            const env = withEgressProxyEnv({ ...(command.options.extendEnv === false ? {} : process.env), ...command.options.env }, { NO_PROXY: SIDECAR_EGRESS_NO_PROXY, no_proxy: SIDECAR_EGRESS_NO_PROXY, ...input.originalProxyEnvironment })
            const grant = floor.grant(
              command.command,
              args,
              decision.rootSessionID,
              decision.callID,
            )
            grants.push(grant)
            return ChildProcess.make(command.command, command.args, {
              ...command.options,
              env: { ...env, ...grant.environment },
              extendEnv: false,
            })
          }
          const projected = project(projectPackageManagerCommand(command))
          return yield* spawner
            .spawn(projected)
            .pipe(Effect.ensuring(Effect.sync(() => grants.forEach((grant) => grant.revoke()))))
        }),
      ),
  }
  const probe = async (directory: string): Promise<WorkspaceWriteProbeFact> => {
    const path = `${directory}/.codepuppy-write-probe-${randomUUID()}`
    const result = await runtime.runPromise(
      worker.files.write(path, new Uint8Array()).pipe(Effect.andThen(worker.files.remove(path)), Effect.result),
    )
    if (result._tag === "Success") return { outcome: "writable" }
    const error = result.failure
    return {
      outcome:
        "cause" in error && error.cause instanceof Error && "code" in error.cause && error.cause.code === "EPERM"
          ? "denied"
          : "unknown",
    }
  }
  publishExecutionHost(host)
  let revisions = Promise.resolve()
  return {
    receive(value: unknown) {
      if (
        value &&
        typeof value === "object" &&
        "type" in value &&
        value.type === "codepuppy.network.attached" &&
        "generation" in value &&
        typeof value.generation === "number"
      )
        generation = value.generation
      const reply = parseUnfenceReply(value)
      if (!reply) return false
      pending.get(reply.id)?.(reply.granted)
      return true
    },
    revise(next: Pick<FenceRevisionCommand, "revision" | "profile">) {
      const applied = revisions.then(async () => {
        // R-06:未应用的修订(旧于或等于当前)是失败,sidecar 据此回 fence-revision-failed,不发成功 ACK。
        if (!(await worker.revise(next))) throw new Error(`fence revision ${next.revision} is not newer than the applied one`)
        floor.revise(next.profile)
      })
      // A failed revision must not prevent the next valid revision from applying.
      revisions = applied.catch(() => {})
      return applied
    },
    probe,
    /** One exact connector launch stays fenced but may reach its local reach (execution-spawn-floor `withLocalReach`). */
    reach: floor.reach,
    async close() {
      pending.forEach((settle) => settle(false))
      worker.close()
      await runtime.dispose()
    },
  }
}
