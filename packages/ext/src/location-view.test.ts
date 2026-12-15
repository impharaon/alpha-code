// #2000 D2: the RPC the desktop calls for the folder it shows renews that folder's lease, and only that folder's.
import { expect, test } from "bun:test"
import { Effect } from "effect"
import { LOCATION_VIEW_RPC, locationViewed } from "../../util/src/codepuppy-location-view"
import { LOCATION_VIEW_RPC_DEFINITION, registerLocationView } from "./location-view"

// #2018: the promise adapter (packages/plugin/src/promise/adapter.ts `register`) runs each handler inside Effect.tryPromise,
// which chains `.then` on what the handler returns; a synchronous `null` failed every call (`null.then`, HTTP 500).
test("the viewing call renews the lease of the folder it is registered in, through the adapter's promise chain", async () => {
  const shown = { directory: `/work/shown-${crypto.randomUUID()}` }
  const other = { directory: `/work/other-${crypto.randomUUID()}` }
  const registered: Array<{ definition: { id: string }; handlers: Record<string, (input: unknown, context: unknown) => unknown> }> = []
  await registerLocationView({
    location: shown as never,
    rpc: { register: async (definition: never, handlers: never) => void registered.push({ definition, handlers }) } as never,
  })
  expect(registered.map((item) => item.definition.id)).toEqual([LOCATION_VIEW_RPC_DEFINITION.id])
  expect(locationViewed(shown)).toBe(false)
  const handler = registered[0]!.handlers[LOCATION_VIEW_RPC.methods.viewing]!
  const result = await Effect.runPromise(
    Effect.tryPromise({ try: (signal) => handler(undefined, { signal }) as Promise<unknown>, catch: (error) => error }).pipe(Effect.result),
  )
  expect(result).toMatchObject({ _tag: "Success", success: null })
  expect(locationViewed(shown)).toBe(true)
  expect(locationViewed(other)).toBe(false)
})
