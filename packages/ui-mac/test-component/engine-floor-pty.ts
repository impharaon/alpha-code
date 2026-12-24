import Module from "node:module"
import { resolve } from "node:path"
import { projectPackageManagerEnvironment } from "../../ext/host/shared/package-manager-environment"
import type { Opts, Proc } from "../../core/src/pty/pty"

export type { Disp, Exit, Opts, Proc } from "../../core/src/pty/pty"

// The source-loaded engine's `#pty` (installEngineFloorPty), in place of production's packages/ext/engine/package-manager-pty.ts. Production
// loads its PTY binding with require() — through Module._load, where the spawn floor wraps it (execution-spawn-floor.ts) — at
// OPENCODE_NODE_PTY_PATH when that names one. Bun drives only bun-pty, so here the binding is core's pty.bun.ts, named the same
// way and loaded the same way: the floor wraps it with its production projection.
const binding = resolve(import.meta.dir, "../../core/src/pty/pty.bun.ts")
const loader = Module as unknown as { _load(request: string, parent: unknown, isMain: boolean): { spawn(file: string, args: string[], options: Opts): Proc } }
const previous = process.env.OPENCODE_NODE_PTY_PATH
process.env.OPENCODE_NODE_PTY_PATH = binding
const native = (() => {
  try {
    return loader._load(binding, null, false)
  } finally {
    if (previous === undefined) delete process.env.OPENCODE_NODE_PTY_PATH
    else process.env.OPENCODE_NODE_PTY_PATH = previous
  }
})()

export function spawn(file: string, args: string[], options: Opts): Proc {
  return native.spawn(file, args, { ...options, env: projectPackageManagerEnvironment(options.env) })
}
