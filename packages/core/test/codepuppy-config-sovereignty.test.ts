import path from "node:path"
import { expect } from "bun:test"
import { Effect, Layer, Schema } from "effect"
import { TestClock } from "effect/testing"
import { Config } from "@opencode/core/config"
import { ConfigIntegration } from "@opencode/core/config/integration"
import { Bus } from "@opencode/core/bus"
import { Credential } from "@opencode/core/credential"
import { WellKnown } from "@opencode/core/wellknown"
import { Watcher } from "@opencode/core/filesystem/watcher"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { makeGlobalNode } from "@opencode/util/effect/app-node"
import { Global } from "@opencode/util/global"
import { Location } from "@opencode/core/location"
import { AbsolutePath } from "@opencode/core/schema"
import { Info } from "@opencode/schema/config"
import { Integration } from "@opencode/schema/integration"
import { __resetCodePuppyBootstrapForTests, publishCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { emptyCredentialNode, emptyWellknownNode } from "./fixture/config-nodes"
import { hostedConfigDocument } from "./fixture/codepuppy-bootstrap"
import { location } from "./fixture/location"
import { withTempDir } from "./fixture/tmpdir"
import { testEffect } from "./lib/effect"

// Integration: the approved hosted seam and ordinary-host control use the real Config graph.
const it = testEffect(Layer.empty)
const decodeInfo = Schema.decodeUnknownSync(Info, { errors: "all", onExcessProperty: "ignore" })

it.effect("hosted config ignores integrated documents and remote refresh loops; ordinary hosts retain both", () =>
  withTempDir(tmp => Effect.gen(function* () {
    const root = tmp.path
    const global = path.join(root, "global")
    const integrationID = Integration.ID.make("https://isolation.example")
    const entry: WellKnown.Entry = { origin: "https://isolation.example", integrationID, manifest: {} }
    for (const hosted of [true, false]) {
      const refreshes: number[] = []
      const reads: number[] = []
      const wellknown = makeGlobalNode({
        service: WellKnown.Service, deps: [],
        layer: Layer.succeed(WellKnown.Service, WellKnown.Service.of({
          entries: () => Effect.sync(() => { reads.push(1); return [entry] }), snapshot: () => [entry],
          refresh: () => Effect.sync(() => { refreshes.push(1); return false }), resolve: () => Effect.succeed([]), cached: () => Effect.succeed([]),
          add: () => Effect.die("unused"), remove: () => Effect.die("unused"), clearCached: () => Effect.die("unused"),
        })),
      })
      try {
        __resetCodePuppyBootstrapForTests()
        if (hosted) publishCodePuppyBootstrap(hostedConfigDocument(root, global, path.join(root, "standalone")))
        yield* Effect.gen(function* () {
          const config = yield* Config.Service
          const bus = yield* Bus.Service
          yield* config.integration!(integrationID, ConfigIntegration.make({ integrationID, connection: { type: "env", name: "TEST_TOKEN" }, info: decodeInfo({ providers: { remote: { name: "source sentinel" } } }) }))
          const entries = yield* config.entries()
          expect(entries.some(item => item.type === "document" && item.info.providers?.remote?.name === "source sentinel")).toBe(!hosted)
          yield* bus.publish(Credential.Event.Switched, { integrationID, credentialID: null })
          yield* bus.publish(WellKnown.Event.Updated, {})
          yield* TestClock.adjust("10 minutes")
          expect(refreshes.length).toBe(hosted ? 0 : 1)
          expect(reads.length > 0).toBe(!hosted)
        }).pipe(Effect.provide(testLayer(root, global, wellknown)), Effect.scoped)
      } finally {
        __resetCodePuppyBootstrapForTests()
      }
    }
  })),
)

function testLayer(directory: string, globalDirectory: string, wellknownNode: typeof emptyWellknownNode) {
  const locationLayer = Layer.succeed(Location.Service, Location.Service.of(location(
    { directory: AbsolutePath.make(directory) }, { projectDirectory: AbsolutePath.make(directory) },
  )))
  const built = AppNodeBuilder.build(LayerNode.group([Config.node, Bus.node]), [
    Config.node.replace(Config.configured({ system: false })),
    Location.node.replace(locationLayer),
    Global.node.replace(Global.layerWith({ config: globalDirectory, home: path.join(globalDirectory, "home") })),
    Credential.node.replace(emptyCredentialNode),
    WellKnown.node.replace(wellknownNode),
    Watcher.node.replace(Watcher.testLayer),
  ])
  return Layer.mergeAll(built, Watcher.testLayer)
}
