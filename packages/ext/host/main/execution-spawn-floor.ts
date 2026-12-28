import childProcess from "node:child_process"
import Module, { syncBuiltinESMExports } from "node:module"
import { createHash, randomBytes } from "node:crypto"
import { promisify } from "node:util"
import { existsSync } from "node:fs"
import { join } from "node:path"
import { ProcessFenceError } from "./process-fence-apply"
import { assertSeatbeltSafePath } from "./process-fence-profile"

const SANDBOX_EXEC = "/usr/bin/sandbox-exec"
const GRANT = "CODEPUPPY_EXEC_GRANT"
const RUN_AS_NODE = "ELECTRON_RUN_AS_NODE"
type SpawnOptions = { env?: NodeJS.ProcessEnv; shell?: boolean | string; argv0?: string }
type Grant =
  | { command: string; argsHash: string; rootSessionID: string; callID: string }
  /** A connector launch that stays fenced but may reach its local reach (DESIGN-connector-local-reach §4.3). */
  | { command: string; argsHash: string; reach: LocalReach }
  /** A command that stays fenced, under this profile in place of the engine's. */
  | { command: string; argsHash: string; fence: string }
type Pty = { spawn: (file: string, args: string[], options: SpawnOptions) => unknown }

/**
 * #1891: the bundled Node launcher cannot read app.asar, so a packaged worker runs from app.asar.unpacked, and only that
 * launcher can run it (the runAsNode fuse is off, so the Electron helper is never a Node). Outside an asar the worker file is used as is.
 */
export function fileWorkerLaunch(workerFile: string, nodeExecutable: string | undefined) {
  const unpacked = workerFile.replace(/\.asar([/\\])/, ".asar.unpacked$1")
  if (unpacked === workerFile) return { workerFile, nodeExecutable }
  if (!nodeExecutable) throw new ProcessFenceError("bundled Node launcher missing from bootstrap in packaged build")
  return { workerFile: unpacked, nodeExecutable }
}

/** What one authorized connector launch may reach on this Mac besides the policy proxy: loopback ports and local sockets (real paths). */
export type LocalReach = { loopbackPorts: readonly number[]; unixSockets: readonly string[] }

/**
 * The fence profile plus outbound access to this reach (an app's open ports and sockets, a connector's declared ports), for one
 * connector process and its children only. Only allow lines are appended; every other rule of the profile is unchanged.
 */
export function withLocalReach(profile: string, reach: LocalReach) {
  if (!reach.loopbackPorts.length && !reach.unixSockets.length) throw new ProcessFenceError("a local reach grant names nothing")
  if (reach.loopbackPorts.some((port) => !Number.isSafeInteger(port) || port < 1 || port > 65535))
    throw new ProcessFenceError("loopback ports must be integers 1..65535")
  const sockets = reach.unixSockets.map((path) => {
    try {
      return assertSeatbeltSafePath(path, "local socket")
    } catch (error) {
      throw new ProcessFenceError(error instanceof Error ? error.message : String(error))
    }
  })
  return [
    profile,
    ...reach.loopbackPorts.map((port) => `(allow network-outbound (remote ip "localhost:${port}"))`),
    ...sockets.map((path) => `(allow network-outbound (remote unix-socket (path-literal "${path}")))`),
  ].join("\n")
}

/**
 * Installed before importing the engine. Profiles and grants never leave process memory as files.
 * `nodeExecutable` is the bundled Node launcher; without it Node children run as this Electron binary in Node mode (unpacked dev only).
 */
export function installExecutionSpawnFloor(initialProfile: string, options: { nodeExecutable?: string } = {}) {
  if (process.platform !== "darwin") throw new ProcessFenceError("seatbelt is darwin-only")
  if (!existsSync(SANDBOX_EXEC)) throw new ProcessFenceError("sandbox-exec missing")
  const checked = (next: string) => {
    if (!next.includes("(deny file-write*)")) throw new ProcessFenceError("refusing a profile without (deny file-write*)")
    return next
  }
  let profile = checked(initialProfile)
  const launcher = options.nodeExecutable
  const node = launcher ?? process.execPath
  const nodeEnv = (): NodeJS.ProcessEnv => {
    const env: NodeJS.ProcessEnv = { ...process.env }
    if (launcher) delete env[RUN_AS_NODE]
    else env[RUN_AS_NODE] = "1"
    return env
  }
  const grants = new Map<string, Grant>()
  const original = { ...childProcess }
  const hash = (args: readonly string[]) => createHash("sha256").update(JSON.stringify(args)).digest("hex")
  const project = (file: string, args: string[], options: SpawnOptions = {}, terminal = false) => {
    const env = { ...(options.env ?? process.env) }
    const token = env[GRANT]
    delete env[GRANT]
    const grant = token && grants.get(token)
    if (token) grants.delete(token)
    const granted = !terminal && grant && grant.command === file && grant.argsHash === hash(args) ? grant : undefined
    if (granted && "rootSessionID" in granted) return { file, args, options: { ...options, env } }
    if (token && !granted) console.warn("execution fence: invalid or consumed spawn grant; using sandbox")
    if (options.argv0 !== undefined) console.warn("execution fence: sandbox wrapper uses target path as argv[0]")
    const target = options.shell
      ? [typeof options.shell === "string" ? options.shell : "/bin/sh", "-c", [file, ...args].join(" ")]
      : [file, ...args]
    const applied = !granted ? profile : "reach" in granted ? withLocalReach(profile, granted.reach) : granted.fence
    return { file: SANDBOX_EXEC, args: ["-p", applied, "--", ...target], options: { ...options, env, shell: false } }
  }

  childProcess.spawn = ((file: string, args?: string[] | SpawnOptions, options?: SpawnOptions) => {
    const call = project(file, Array.isArray(args) ? args : [], Array.isArray(args) ? options : (args ?? options))
    return original.spawn(call.file, call.args, call.options)
  }) as typeof childProcess.spawn
  childProcess.spawnSync = ((file: string, args?: string[] | SpawnOptions, options?: SpawnOptions) => {
    const call = project(file, Array.isArray(args) ? args : [], Array.isArray(args) ? options : (args ?? options))
    return original.spawnSync(call.file, call.args, call.options)
  }) as typeof childProcess.spawnSync

  childProcess.execFile = ((file: string, args?: unknown, options?: unknown, callback?: unknown) => {
    const argv = Array.isArray(args) ? (args as string[]) : []
    const opts = (Array.isArray(args) ? options : args) as SpawnOptions | undefined
    const done =
      typeof callback === "function"
        ? callback
        : typeof options === "function"
          ? options
          : typeof args === "function"
            ? args
            : undefined
    const call = project(file, argv, typeof opts === "object" ? opts : undefined)
    return original.execFile(call.file, call.args, call.options, done as Parameters<typeof original.execFile>[3])
  }) as typeof childProcess.execFile
  childProcess.execFileSync = ((file: string, args?: string[] | SpawnOptions, options?: SpawnOptions) => {
    const call = project(file, Array.isArray(args) ? args : [], Array.isArray(args) ? options : (args ?? options))
    return original.execFileSync(call.file, call.args, call.options)
  }) as typeof childProcess.execFileSync
  childProcess.exec = ((
    command: string,
    options?: SpawnOptions | ((...args: unknown[]) => void),
    callback?: (...args: unknown[]) => void,
  ) => {
    const opts = typeof options === "object" ? options : undefined
    const call = project(typeof opts?.shell === "string" ? opts.shell : "/bin/sh", ["-c", command], {
      ...opts,
      shell: false,
    })
    return original.execFile(
      call.file,
      call.args,
      call.options,
      (typeof options === "function" ? options : callback) as Parameters<typeof original.execFile>[3],
    )
  }) as typeof childProcess.exec
  childProcess.execSync = ((command: string, options?: SpawnOptions) => {
    const call = project(typeof options?.shell === "string" ? options.shell : "/bin/sh", ["-c", command], {
      ...options,
      shell: false,
    })
    return original.execFileSync(call.file, call.args, call.options)
  }) as typeof childProcess.execSync
  childProcess.fork = ((
    modulePath: string | URL,
    args?: string[] | childProcess.ForkOptions,
    options?: childProcess.ForkOptions,
  ) => {
    const opts = Array.isArray(args) ? options : (args ?? options)
    const env = { ...(opts?.env ?? process.env) }
    delete env[GRANT]
    if (launcher) delete env[RUN_AS_NODE]
    return original.fork(modulePath, Array.isArray(args) ? args : [], {
      ...opts,
      env,
      execPath: SANDBOX_EXEC,
      execArgv: ["-p", profile, "--", opts?.execPath ?? node, ...(opts?.execArgv ?? process.execArgv)],
    })
  }) as typeof childProcess.fork

  const moduleLoader = Module as unknown as {
    _load: (request: string, parent: unknown, isMain?: boolean) => unknown
    _resolveFilename: (request: string, parent: unknown) => string
  }
  const load = moduleLoader._load
  const ptys = new WeakMap<object, object>()
  moduleLoader._load = function (request, parent, isMain) {
    const loaded = load.call(this, request, parent, isMain)
    const isPty =
      request === "@lydell/node-pty" ||
      request.startsWith("@lydell/node-pty-") ||
      (process.env.OPENCODE_NODE_PTY_PATH &&
        moduleLoader._resolveFilename(request, parent) === process.env.OPENCODE_NODE_PTY_PATH)
    if (!isPty || !loaded || typeof loaded !== "object" || !("spawn" in loaded) || typeof loaded.spawn !== "function")
      return loaded
    const present = ptys.get(loaded)
    if (present) return present
    const native = loaded as Pty
    const wrapped = {
      ...native,
      spawn(file: string, args: string[], options: SpawnOptions) {
        const call = project(file, args, options, true)
        return native.spawn(call.file, call.args, call.options)
      },
    }
    ptys.set(loaded, wrapped)
    ptys.set(wrapped, wrapped)
    return wrapped
  }
  for (const method of [childProcess.exec, childProcess.execFile]) {
    Object.defineProperty(method, promisify.custom, {
      value: (...args: unknown[]) => {
        let child: childProcess.ChildProcess | undefined
        const result = new Promise((resolve, reject) => {
          child = Reflect.apply(method, childProcess, [
            ...args,
            (error: Error | null, stdout: string | Buffer, stderr: string | Buffer) => {
              if (error) {
                reject(Object.assign(error, { stdout, stderr }))
                return
              }
              resolve({ stdout, stderr })
            },
          ])
        })
        return Object.assign(result, { child })
      },
    })
  }
  syncBuiltinESMExports()
  const probe = (directory: string) => {
    const file = join(directory, `codepuppy-fence-probe-${process.pid}-${randomBytes(8).toString("hex")}`)
    const result = childProcess.spawnSync(
      node,
      [
        "-e",
        'try { const fs = require("node:fs"); fs.writeFileSync(process.argv[1], "probe"); fs.rmSync(process.argv[1]); console.log("writable") } catch(error) { console.log(error.code) }',
        file,
      ],
      { encoding: "utf8", env: nodeEnv() },
    )
    if (result.error || result.status !== 0)
      throw new ProcessFenceError(
        `sandbox_init failed (rc=${result.status}): ${result.error?.message ?? result.stderr.trim()}`,
      )
    return { file, result: result.stdout.trim() }
  }
  const outside = probe("/private/var/tmp")
  if (outside.result !== "EPERM")
    throw new ProcessFenceError(
      `sandbox_init returned 0 but a write outside the writable set landed (${outside.file}) — the fence is void, refusing to start the engine`,
    )
  const inside = probe(process.cwd())
  if (inside.result !== "writable")
    throw new ProcessFenceError(`fence applied but the engine cwd is not writable (${inside.file}): ${inside.result}`)

  return {
    revise(next: string) {
      profile = next
    },
    spawnFileWorker(file: string, nextProfile: string) {
      const env = nodeEnv()
      delete env[GRANT]
      return original.spawn(SANDBOX_EXEC, ["-p", nextProfile, "--", node, "--no-warnings", file], {
        env,
        stdio: ["pipe", "pipe", "pipe"],
      })
    },
    grant(command: string, args: readonly string[], rootSessionID: string, callID: string) {
      const token = randomBytes(32).toString("hex")
      grants.set(token, { command, argsHash: hash(args), rootSessionID, callID })
      return {
        environment: { [GRANT]: token },
        revoke: () => {
          grants.delete(token)
        },
      }
    },
    /** This exact command, spawned once, runs under `fence` in place of the engine's own profile. */
    fence(command: string, args: readonly string[], fence: string) {
      const token = randomBytes(32).toString("hex")
      grants.set(token, { command, argsHash: hash(args), fence: checked(fence) })
      return {
        environment: { [GRANT]: token },
        revoke: () => {
          grants.delete(token)
        },
      }
    },
    /** This exact command, spawned once, runs fenced plus `reach` (see `withLocalReach`). */
    reach(command: string, args: readonly string[], reach: LocalReach) {
      withLocalReach(profile, reach)
      const token = randomBytes(32).toString("hex")
      grants.set(token, { command, argsHash: hash(args), reach: { loopbackPorts: [...reach.loopbackPorts], unixSockets: [...reach.unixSockets] } })
      return {
        environment: { [GRANT]: token },
        revoke: () => {
          grants.delete(token)
        },
      }
    },
  }
}
