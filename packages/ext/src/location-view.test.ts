// #2000 D2: the RPC the desktop calls for the folder it shows renews that folder's lease, and only that folder's.
import { expect, test } from "bun:test"
import { LOCATION_VIEW_RPC, locationViewed } from "../../util/src/codepuppy-location-view"
import { LOCATION_VIEW_RPC_DEFINITION, registerLocationView } from "./location-view"

test("the viewing call renews the lease of the folder it is registered in", async () => {
  const shown = { directory: `/work/shown-${crypto.randomUUID()}` }
  const other = { directory: `/work/other-${crypto.randomUUID()}` }
  const registered: Array<{ definition: { id: string }; handlers: Record<string, () => unknown> }> = []
  await registerLocationView({
    location: shown as never,
    rpc: { register: async (definition: never, handlers: never) => void registered.push({ definition, handlers }) } as never,
  })
  expect(registered.map((item) => item.definition.id)).toEqual([LOCATION_VIEW_RPC_DEFINITION.id])
  expect(locationViewed(shown)).toBe(false)
  registered[0]!.handlers[LOCATION_VIEW_RPC.methods.viewing]!()
  expect(locationViewed(shown)).toBe(true)
  expect(locationViewed(other)).toBe(false)
})
