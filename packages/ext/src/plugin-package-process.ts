import { Effect, ManagedRuntime, Redacted, Stream } from "effect"
import { ChildProcess } from "effect/process"
import { statSync } from "node:fs"
import { AppProcess } from "../../util/src/process"
import { ExtensionExecutionOrigin, extensionProcessLayer } from "./execution"
import { ShellSelect } from "../../core/src/shell/select"
import { bindPackageShellCommand, type RuntimeLocation } from "@opencode/plugin/codepuppy-package-runtime"
import { pluginProcessConfig } from "../../ui-mac/src/shared/plugin-mcp-config"
import type { Text } from "../../ui-mac/src/shared/host-extension-package-contract/plugin-package"

type PackageProcessInput = {
  source: Parameters<typeof pluginProcessConfig>[0]
  command: Text
  args?: Text[]
  environment: Record<string, string | undefined>
  environmentFile?: string
  signal: AbortSignal
}

/** CLAUDE_ENV_FILE holds POSIX-shell exports (Claude Code sources it in bash; on Windows that bash is Git Bash). PowerShell and cmd cannot source it. */
function sessionEnvironmentShell() {
  return process.platform === "win32" ? ShellSelect.gitbash() : "bash"
}

/** Source/value binding stays in core; AppProcess owns the only spawn, stdin and cancellation path. */
export function createPackageProcesses(location: RuntimeLocation) {
  const runtime = ManagedRuntime.make(extensionProcessLayer())
  const environment = async (input: Pick<PackageProcessInput, "source" | "environment" | "environmentFile" | "signal">, timeout?: number): Promise<Record<string, string | undefined>> => {
    const windows = process.platform === "win32"
    const environmentFile = windows ? input.environmentFile?.replaceAll("\\", "/") : input.environmentFile
    if (!environmentFile || (statSync(environmentFile, { throwIfNoEntry: false })?.size ?? 0) === 0) return {}
    const config = pluginProcessConfig(input.source)
    const owned = config.environment()
    // Every package in the session writes this file: source it without this package's decrypted secret options.
    const neutral = Object.fromEntries(Object.entries(owned).filter(([, value]) => !config.secretValues.has(value)))
    const shell = sessionEnvironmentShell()
    if (!shell) throw Error("runtime-failed: the session environment file needs Git Bash on Windows; install Git for Windows")
    const script = [
      ...(windows ? ["set -o igncr 2>/dev/null || true"] : []),
      'codepuppy_env=$(command -p -v env)',
      '"$codepuppy_env" -0',
      'printf "\\0"',
      ...(windows ? ["codepuppy_path_before=$PATH", "codepuppy_cygpath=$(command -v cygpath)"] : []),
      '. "$1" >/dev/null',
      // MSYS exports a POSIX PATH; native children need a Windows list. Keep the sourced value if cygpath is absent.
      ...(windows ? ['if [ "$PATH" != "$codepuppy_path_before" ] && [ -n "$codepuppy_cygpath" ]; then codepuppy_windows_path=$("$codepuppy_cygpath" -wp "$PATH" 2>/dev/null) && export PATH="$codepuppy_windows_path"; fi'] : []),
      '"$codepuppy_env" -0',
    ].join("; ")
    const result = await runtime.runPromise(Effect.gen(function* () {
      const processes = yield* AppProcess.Service
      return yield* processes.run(ChildProcess.make(shell, ["-c", script, "package-session-environment", environmentFile], {
        cwd: input.source.projectDir, extendEnv: true, env: { ...neutral, ...input.environment },
      }), { signal: input.signal, timeout })
    }).pipe(Effect.provideService(ExtensionExecutionOrigin, { kind: "extension", packageId: input.source.settings.packageId, role: "session-environment" })))
    if (result.exitCode !== 0) throw Error("runtime-failed: session environment shell exited " + result.exitCode)
    const split = result.stdout.toString("utf8").split("\0\0")
    if (split.length !== 2) throw Error("runtime-failed: session environment export failed")
    const pathKey = windows ? Object.keys(process.env).find(key => key.toUpperCase() === "PATH") ?? "PATH" : "PATH"
    const variables = (text: string) => new Map(text.split("\0").filter(Boolean).map(entry => {
      const separator = entry.indexOf("=")
      const key = entry.slice(0, separator)
      return [windows && key.toUpperCase() === "PATH" ? pathKey : key, entry.slice(separator + 1)] as const
    }))
    const before = variables(split[0]!)
    const after = variables(split[1]!)
    return Object.fromEntries([...new Set([...before.keys(), ...after.keys()])]
      .filter(key => key !== "CLAUDE_ENV_FILE" && !Object.hasOwn(owned, key) && before.get(key) !== after.get(key))
      .map(key => [key, after.get(key)]))
  }
  const prepare = async (input: PackageProcessInput, timeout?: number) => {
    const inherited = await environment(input, timeout)
    const owned = pluginProcessConfig(input.source).environment()
    const config = pluginProcessConfig({ ...input.source, resolveEnvironment: name => Object.hasOwn(owned, name) ? owned[name] : Object.hasOwn(inherited, name) ? inherited[name] : input.environment[name] ?? input.source.resolveEnvironment(name) })
    const bound =
      input.args === undefined
        ? await bindPackageShellCommand(location, {
            parts: input.command.map((part) =>
              typeof part === "string" ? part : { boundValue: config.render([part]) },
            ),
          })
        : { executable: config.render(input.command), argv: input.args.map(config.render), env: {} }
    const command = ChildProcess.make(
      bound.executable,
      bound.argv.map((value) =>
        [...config.secretValues].some((secret) => value.includes(secret)) ? Redacted.make(value) : value,
      ),
      { cwd: input.source.projectDir, extendEnv: true, env: { ...input.environment, ...inherited, ...config.environment(), ...bound.env } },
    )
    const redact = (text: string) =>
      [...config.secretValues]
        .toSorted((left, right) => right.length - left.length)
        .reduce((text, secret) => text.replaceAll(secret, "[redacted]"), text)
    return { command, redact }
  }
  return {
    environment,
    command: async (input: PackageProcessInput & { stdin: Record<string, unknown>; timeoutSeconds: number }) => {
      const deadline = performance.now() + input.timeoutSeconds * 1000
      const prepared = await prepare(input, input.timeoutSeconds * 1000)
      const result = await runtime
        .runPromise(
          Effect.gen(function* () {
            const processes = yield* AppProcess.Service
            return yield* processes.run(prepared.command, {
              stdin: JSON.stringify(input.stdin),
              signal: input.signal,
              timeout: Math.max(0, deadline - performance.now()),
            })
          }).pipe(Effect.provideService(ExtensionExecutionOrigin, { kind: "extension", packageId: input.source.settings.packageId, role: "hook" })),
        )
        .catch((error) => {
          throw new Error(prepared.redact(error instanceof Error ? error.message : String(error)))
        })
      return {
        exitCode: result.exitCode,
        stdout: result.stdout.toString("utf8"),
        redact: prepared.redact,
        stderr: prepared.redact(result.stderr.toString("utf8")),
      }
    },
    monitor: async (input: PackageProcessInput, onLine: (line: string) => void | Promise<void>) => {
      const prepared = await prepare(input)
      try {
        await runtime.runPromise(
          Effect.gen(function* () {
            const processes = yield* AppProcess.Service
            yield* processes
              .runStream(prepared.command, { signal: input.signal, okExitCodes: [0] })
              .pipe(
                Stream.runForEach((line) =>
                  input.signal.aborted
                    ? Effect.void
                    : Effect.promise(() => Promise.resolve(onLine(prepared.redact(line)))),
                ),
              )
          }).pipe(Effect.provideService(ExtensionExecutionOrigin, { kind: "extension", packageId: input.source.settings.packageId, role: "monitor" })),
        )
      } catch (error) {
        if (!input.signal.aborted)
          throw new Error(prepared.redact(error instanceof Error ? error.message : String(error)))
      }
    },
    dispose: () => runtime.dispose(),
  }
}
