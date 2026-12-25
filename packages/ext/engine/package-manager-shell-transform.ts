/** H2's approved Core/Plugin seam. Exact anchors fail the build on upstream drift. */
export function packageManagerShellSource(code: string, file: string): string | undefined {
  const sources = ["core/src/shell", "core/src/plugin/hooks", "core/src/plugin/host", "plugin/src/effect/shell", "plugin/src/promise/shell", "plugin/src/promise/adapter"]
  const source = sources.find((source) => file.endsWith(`/${source}.ts`))
  if (!source) return
  const replace = (from: string, to: string) => {
    if (code.split(from).length !== 2) throw new Error(`Prepared Shell seam moved in ${source}: ${from.slice(0, 60)}`)
    code = code.replace(from, to)
  }
  const types = 'import type { PreparedShellExecution, PreparedShellDelegate } from "@opencode/plugin/codepuppy-package-manager"\n'
  if (source.endsWith("/effect/shell") || source.endsWith("/promise/shell")) {
    code = types + code
    const effect = source.includes("/effect/")
    if (effect) code = 'import type { Effect } from "effect"\n' + code
    replace("export interface ShellDomain {", `export interface ShellDomain {
  readonly delegatePreparedShell: (handler: (input: PreparedShellExecution) => ${effect ? "Effect.Effect<PreparedShellDelegate | undefined>" : "Promise<PreparedShellDelegate | undefined>"}) => ${effect ? "Effect.Effect<void, never, import('effect').Scope.Scope>" : "Promise<void>"}`)
    return code
  }
  if (source === "core/src/plugin/hooks") {
    code = types + code
    replace("readonly shell: ShellHooks", 'readonly shell: ShellHooks & { "codepuppy.prepared": { input: PreparedShellExecution; delegate?: PreparedShellDelegate } }')
    replace("readonly shell: NoFailures<ShellHooks>", 'readonly shell: NoFailures<Domains["shell"]>')
    return code
  }
  if (source === "core/src/plugin/host") {
    replace('shell: {\n      hook: (name, callback) => hooks.register("shell", name, callback),', `shell: {
      delegatePreparedShell: (handler) => hooks.register("shell", "codepuppy.prepared", (event) => handler(event.input).pipe(Effect.map((delegate) => { event.delegate = delegate }))).pipe(Effect.asVoid),
      hook: (name, callback) => hooks.register("shell", name, callback),`)
    return code
  }
  if (source === "plugin/src/promise/adapter") {
    replace('shell: {\n            hook: (name, callback) =>', `shell: {
            delegatePreparedShell: (handler) => run(host.shell.delegatePreparedShell((input) => Effect.promise(() => handler(input)))),
            hook: (name, callback) =>`)
    return code
  }
  code = types + code
  // The run pool owns stop and removal; a delegated run hears about both before its process does.
  const cancelled = '  readonly cancelled?: (reason: "cancelled" | "timeout") => Effect.Effect<void>'
  replace("type CommandProcess = {", `type CommandProcess = {\n${cancelled}`)
  replace("type StartedCommand = {", `type StartedCommand = {\n${cancelled}`)
  replace("              pid: proc.pid,\n", "              pid: proc.pid,\n              ...(proc.cancelled ? { cancelled: proc.cancelled } : {}),\n")
  replace("    yield* run.process.remove().pipe(Effect.ignore)\n", `    if (run.info.status === "running" && run.process.cancelled) yield* run.process.cancelled("cancelled")
    yield* run.process.remove().pipe(Effect.ignore)
`)
  replace('      yield* store(run)\n      yield* run.process.signal("SIGTERM").pipe(Effect.ignore)', `      yield* store(run)
      if (run.process.cancelled) yield* run.process.cancelled(reason === "timeout" ? "timeout" : "cancelled")
      yield* run.process.signal("SIGTERM").pipe(Effect.ignore)`)
  // Prepared last, once nothing but the spawn is left to fail: the lease then ends in the run's own scope.
  replace("        const args = ShellSelect.args(invocation.shell, invocation.command)\n", "")
  replace("        yield* annotate(info)\n\n        const baseInput: RunCreateInput = {", `        yield* annotate(info)

        const call = input.toolCall
        const decision = yield* (executionHost()?.decide(executionScope?.origin) ?? Effect.succeed({ fenced: true as const }))
        const prepared: { input: PreparedShellExecution; delegate?: PreparedShellDelegate } | undefined = decision.fenced && target.local && call
          ? { input: { fenced: true, shellID: id, sessionID: call.sessionID, messageID: call.assistantMessageID, callID: call.callID, command: invocation.command, cwd: invocation.cwd, shell: invocation.shell } } : undefined
        if (prepared) yield* hooks.trigger("shell", "codepuppy.prepared", prepared).pipe(Effect.provideService(ExecutionScope, undefined))
        const delegate = prepared?.delegate
        const args = ShellSelect.args(invocation.shell, delegate?.executionSource ?? invocation.command)

        const baseInput: RunCreateInput = {`)
  replace("const spawnInput = { ...baseInput, target, executionScope, capture }", "const spawnInput = { ...baseInput, target, executionScope, capture, delegate }")
  // The private input is a pipe of this process, which the daemon cannot pass on.
  replace("if (daemonRuns && target.local && !capture) {", "if (daemonRuns && target.local && !capture && !delegate) {")
  replace("type SpawnExtra = {", "type SpawnExtra = {\n  readonly delegate: PreparedShellDelegate | undefined")
  replace("      if (input.target.local) {\n        const handle = ", `      if (input.target.local) {
        const delegate = input.delegate
        if (delegate?.fence !== undefined && input.executionScope) executionHost()?.within(input.executionScope.origin, delegate.fence)
        const finished = delegate ? Effect.promise(() => delegate.finish()) : Effect.void
        // The lease ends on every outcome: a failed spawn, a removal and a closing Location only close this scope.
        yield* Effect.addFinalizer(() => finished)
        const handle = `)
  replace('              stdin: "ignore",\n', `              stdin: "ignore",
              ...(delegate?.privateInput ? { additionalFds: { ["fd" + delegate.privateInput.fd]: { type: "input" as const, stream: Stream.make(delegate.privateInput.data) } } } : {}),
`)
  replace("            Effect.mapError(asProcessError),\n            Effect.tapError(", `            Effect.mapError(asProcessError),
            Effect.tap((spawned) => delegate ? Effect.tryPromise({ try: () => delegate.bindProcess({ pid: spawned.pid }), catch: asProcessError }) : Effect.void),
            Effect.tapError(`)
  replace("          pid: handle.pid,\n          output: capture,\n", `          pid: handle.pid,
          ...(delegate ? { cancelled: (reason: "cancelled" | "timeout") => Effect.promise(() => delegate.cancel(reason)) } : {}),
          output: capture,
`)
  replace("          afterExit: outputDone.await,\n", "          afterExit: outputDone.await.pipe(Effect.andThen(finished)),\n")
  return code
}
