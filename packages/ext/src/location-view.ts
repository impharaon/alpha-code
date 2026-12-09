// #2000 D2: the desktop tells this folder's Location that its view is open; the engine's idle sweep then keeps it
// (packages/util/src/codepuppy-location-view.ts holds the lease and the rule).
import type { Plugin } from "@opencode/plugin"
import { LOCATION_VIEW_RPC, markLocationViewed } from "../../util/src/codepuppy-location-view"

/** Pass-through Standard Schema (same as the document preview RPC): the call carries no input. */
const ANY = { "~standard": { version: 1, vendor: "codepuppy", validate: (value: unknown) => ({ value }) } } as const

export const LOCATION_VIEW_RPC_DEFINITION = {
  id: LOCATION_VIEW_RPC.id,
  methods: { [LOCATION_VIEW_RPC.methods.viewing]: { input: ANY, output: ANY } },
  events: {},
} as const

export async function registerLocationView(context: Pick<Plugin.Context, "rpc" | "location">) {
  await context.rpc.register(LOCATION_VIEW_RPC_DEFINITION as never, {
    [LOCATION_VIEW_RPC.methods.viewing]: () => {
      markLocationViewed(context.location)
      return null
    },
  } as never)
}
