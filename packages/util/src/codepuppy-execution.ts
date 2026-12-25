import { Context } from "effect"
import type { Effect } from "effect"
import type { ChildProcessSpawner } from "effect/process/ChildProcessSpawner"
import type { FSUtil } from "./fs-util.js"

export type SessionToolName = "shell" | "read" | "write" | "edit" | "patch" | "glob" | "grep"
export const SESSION_TOOL_NAMES: readonly SessionToolName[] = [
  "shell",
  "read",
  "write",
  "edit",
  "patch",
  "glob",
  "grep",
]

export type ExecutionOrigin =
  | {
      readonly kind: "session-tool"
      readonly directory: string
      readonly sessionID: string
      readonly agent: string
      readonly messageID: string
      readonly callID: string
      readonly tool: SessionToolName
    }
  | {
      readonly kind: "extension"
      readonly packageId: string
      readonly role: "hook" | "monitor" | "language-server" | "mcp" | "session-environment" | "command-source"
    }
  | {
      readonly kind: "location"
      readonly role: "mcp" | "language-server" | "formatter" | "vcs" | "terminal" | "search" | "engine"
    }

export type FenceDecision =
  | { readonly fenced: true; readonly reason: "origin" | "tier" | "not-authorized" | "no-scope" | "no-decider" }
  | { readonly fenced: false; readonly rootSessionID: string; readonly callID: string }

export interface ExecutionOriginHandle {
  readonly origin: Extract<ExecutionOrigin, { kind: "session-tool" }>
}

// Keep authentication private to this module; spreading the Promise context preserves the handle, not its authority.
const handles = new WeakSet<ExecutionOriginHandle>()
export function mintExecutionOrigin(origin: ExecutionOriginHandle["origin"]): ExecutionOriginHandle {
  const handle = Object.freeze({ origin: Object.freeze({ ...origin }) })
  handles.add(handle)
  return handle
}
export function isExecutionOrigin(value: unknown): value is ExecutionOriginHandle {
  return typeof value === "object" && value !== null && handles.has(value as ExecutionOriginHandle)
}
export const ExecutionScope = Context.Reference<ExecutionOriginHandle | undefined>("@codepuppy/ExecutionScope", {
  defaultValue: () => undefined,
})
export const EXECUTION_ORIGIN_KEY: unique symbol = Symbol("codepuppy.execution.origin")

export type ExecutionFileType = "file" | "directory" | "symlink" | "other"
export interface ExecutionFileInfo {
  readonly type: ExecutionFileType
  readonly size: number
  readonly mtimeMs: number
}
export interface ExecutionDirEntry {
  readonly name: string
  readonly type: ExecutionFileType
}
export type ExecutionFileError =
  | { readonly _tag: "Environment.NotFound"; readonly path: string }
  | { readonly _tag: "Environment.WrongKind"; readonly path: string; readonly actual: ExecutionFileType }
  | { readonly _tag: "Environment.Failed"; readonly path: string; readonly cause: unknown }
export interface ExecutionFiles {
  readonly read: (
    path: string,
    range?: { readonly offset: number; readonly length: number },
  ) => Effect.Effect<{ readonly info: ExecutionFileInfo; readonly bytes: Uint8Array }, ExecutionFileError>
  readonly write: (path: string, bytes: Uint8Array) => Effect.Effect<void, ExecutionFileError>
  readonly stat: (path: string) => Effect.Effect<ExecutionFileInfo, ExecutionFileError>
  readonly list: (path: string) => Effect.Effect<ReadonlyArray<ExecutionDirEntry>, ExecutionFileError>
  readonly remove: (path: string) => Effect.Effect<void, ExecutionFileError>
  readonly move: (from: string, to: string) => Effect.Effect<void, ExecutionFileError>
  readonly mkdir: (path: string) => Effect.Effect<void, ExecutionFileError>
  readonly append: (path: string, bytes: Uint8Array) => Effect.Effect<void, ExecutionFileError>
  readonly realpath: (path: string) => Effect.Effect<string, ExecutionFileError>
}

/** Every file primitive the execution host answers; nothing outside this list may reach a raw handle. */
export const EXECUTION_FILE_METHODS = Object.values({
  read: "read",
  write: "write",
  stat: "stat",
  list: "list",
  remove: "remove",
  move: "move",
  mkdir: "mkdir",
  append: "append",
  realpath: "realpath",
} satisfies { readonly [Method in keyof ExecutionFiles]: Method })

export interface ExecutionLifecycleHost {
  readonly spawner: (origin: ExecutionOrigin | undefined) => ChildProcessSpawner["Service"]
  readonly files: (origin: ExecutionOrigin | undefined) => ExecutionFiles
  readonly fsUtil: (origin: ExecutionOrigin | undefined) => FSUtil.Interface
  readonly decide: (origin: ExecutionOrigin | undefined) => Effect.Effect<FenceDecision>
  /** The next command of `origin` runs under `profile` in place of the engine's fence. An unfenced one stays unfenced. */
  readonly within: (origin: ExecutionOrigin, profile: string) => void
}
const hostKey = Symbol.for("codepuppy.execution.host")
export function publishExecutionHost(host: ExecutionLifecycleHost): void {
  const target = globalThis as { [hostKey]?: ExecutionLifecycleHost }
  if (target[hostKey]) throw new Error("execution host already published for this process")
  target[hostKey] = host
}
export function executionHost(): ExecutionLifecycleHost | undefined {
  return (globalThis as { [hostKey]?: ExecutionLifecycleHost })[hostKey]
}

export type FenceDecider = (
  origin: Extract<ExecutionOrigin, { kind: "session-tool" }>,
) => Promise<{ candidate: true; rootSessionID: string } | { candidate: false; reason: "tier" }>
const decidersKey = Symbol.for("codepuppy.execution.deciders")
function deciders() {
  const target = globalThis as { [decidersKey]?: Map<string, FenceDecider> }
  return (target[decidersKey] ??= new Map())
}
export function registerFenceDecider(directory: string, decider: FenceDecider): () => void {
  deciders().set(directory, decider)
  return () => {
    if (deciders().get(directory) === decider) deciders().delete(directory)
  }
}
export function fenceDecider(directory: string): FenceDecider | undefined {
  return deciders().get(directory)
}
