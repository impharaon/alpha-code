import path from "node:path"
import fs from "node:fs/promises"
import { expect } from "bun:test"
import { Effect, Layer } from "effect"
import { Config } from "@opencode/core/config"
import { Bus } from "@opencode/core/bus"
import { Credential } from "@opencode/core/credential"
import { WellKnown } from "@opencode/core/wellknown"
import { Watcher } from "@opencode/core/filesystem/watcher"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { Global } from "@opencode/util/global"
import { Location } from "@opencode/core/location"
import { AbsolutePath } from "@opencode/core/schema"
import { emptyCredentialNode, emptyWellknownNode } from "./fixture/config-nodes"
import { location } from "./fixture/location"
import { withTempDir } from "./fixture/tmpdir"
import { testEffect } from "./lib/effect"

// Integration: real Config loading, with the native config inputs from the priority-order fixture.
const it = testEffect(Layer.empty)

it.live("explicit model sets replace stale inline models while inline connections and standalone models remain intact", () =>
  withTempDir(tmp => Effect.gen(function* () {
    const explicit = path.join(tmp.path, "explicit.json")
    yield* Effect.promise(() => fs.writeFile(explicit, JSON.stringify({ providers: {
      shared: { models: { fresh: { limit: { context: 128000, output: 16000 } } } },
      emptied: { models: {} },
    } })))
    const content = JSON.stringify({ providers: {
      shared: { settings: { baseURL: "https://gateway.test/v1", apiKey: "fixture-key" }, models: { stale: {} } },
      emptied: { models: { stale: {} } },
      "inline-only": { models: { standalone: {} } },
    } })
    for (const file of [explicit, undefined]) {
      const layer = AppNodeBuilder.build(LayerNode.group([Config.node, Bus.node]), [
        Config.node.replace(Config.configured({ global: false, system: false, file, content })),
        Location.node.replace(Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(tmp.path) })))),
        Global.node.replace(Global.layerWith({ config: path.join(tmp.path, "global"), home: tmp.path })),
        Credential.node.replace(emptyCredentialNode),
        WellKnown.node.replace(emptyWellknownNode),
        Watcher.node.replace(Watcher.testLayer),
      ])
      yield* Effect.gen(function* () {
        const config = yield* Config.Service
        const providers = Config.latest(yield* config.entries(), "providers")!
        expect(providers.shared?.models).toEqual(file
          ? { fresh: expect.objectContaining({ limit: { context: 128000, output: 16000 } }) }
          : { stale: expect.anything() })
        expect(providers.shared?.settings).toEqual({ baseURL: "https://gateway.test/v1", apiKey: "fixture-key" })
        expect(Object.keys(providers.emptied?.models ?? {})).toEqual(file ? [] : ["stale"])
        expect(Object.keys(providers["inline-only"]?.models ?? {})).toEqual(["standalone"])
      }).pipe(Effect.provide(layer), Effect.scoped)
    }
  })),
)
