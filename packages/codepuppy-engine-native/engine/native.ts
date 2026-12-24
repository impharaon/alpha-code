// The module of ../src, loaded when the engine loads. An engine built for the Rust AI SDK has no second way to ask a model, so
// without the module it does not start.
import { createRequire } from "node:module"

declare const call: unique symbol
/** One step the SDK asks. It holds the memory of the step until it is closed. */
export type Call = { readonly [call]: true }

/** What the engine does next (`Step` in ../src/call.rs). */
export type Step =
  | { readonly type: "send"; readonly url: string; readonly headers: Record<string, string>; readonly body: string }
  | { readonly type: "part"; readonly callId: string; readonly seq: number; readonly events: ReadonlyArray<Record<string, unknown>> }
  | { readonly type: "read" }
  | { readonly type: "end" }
  | { readonly type: "failed"; readonly error: Record<string, unknown> }

/** `../src/node_api.rs`. Every function returns at once. */
export interface Native {
  open(ask: string): Call
  /** A `Step` as JSON. */
  next(call: Call): string
  respond(call: Call, status: number, headers: string): void
  push(call: Call, bytes: Uint8Array): void
  finish(call: Call): void
  close(call: Call): void
  /** How many steps this process has asked, and how many of them are not closed yet. */
  opened(): number
  held(): number
}

/** Where `./vite.ts` puts the module, seen from the engine it is built into. */
export const native: Native = createRequire(import.meta.url)("./assets/codepuppy-engine-native.node")
