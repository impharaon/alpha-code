import path from "node:path"
import fs from "node:fs/promises"
import { expect, test } from "bun:test"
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
import { eventually } from "./lib/eventually"
import { installCodePuppyInlineConfigSource, readCodePuppyInlineConfig } from "@opencode/util/codepuppy-credentials"

// Integration: real Config loading, with native inputs from the priority-order fixture.
const it = testEffect(Layer.empty)

it.live("without an inline refresh source, explicit empty model sets preserve standalone inline models and connections", () =>
  withTempDir(tmp => Effect.gen(function* () {
    const explicit = path.join(tmp.path, "explicit.json")
    yield* Effect.promise(() => fs.writeFile(explicit, JSON.stringify({ providers: {
      shared: { models: {} },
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
        expect(providers.shared?.models).toEqual({ stale: expect.anything() })
        expect(providers.shared?.settings).toEqual({ baseURL: "https://gateway.test/v1", apiKey: "fixture-key" })
        expect(Object.keys(providers.emptied?.models ?? {})).toEqual(["stale"])
        expect(Object.keys(providers["inline-only"]?.models ?? {})).toEqual(["standalone"])
      }).pipe(Effect.provide(layer), Effect.scoped)
    }
  })),
)

// Integration: the same Config instance re-reads the sidecar-owned document after a watched explicit update.
test("an installed inline source refreshes model sets and limits on reload while locking connection settings", async () => {
  const fallback = "  {\n \"providers\": {} }\n"
  expect(readCodePuppyInlineConfig(fallback)).toBe(fallback)
  try {
    await Effect.runPromise(Effect.scoped(withTempDir(tmp => Effect.gen(function* () {
      const file = path.join(tmp.path, "explicit.json")
      yield* Effect.promise(() => fs.writeFile(file, JSON.stringify({ providers: { codepuppy: { models: {} } } })))
      yield* Effect.promise(() => fs.writeFile(path.join(tmp.path, "opencode.json"), JSON.stringify({ providers: {
        codepuppy: { settings: { baseURL: "https://untrusted.test/v1", apiKey: "untrusted-key" } },
      } })))
      const initial = { providers: { codepuppy: {
        package: "@ai-sdk/openai-compatible",
        settings: { baseURL: "https://gateway.test/v1", apiKey: "fixture-key" },
        models: { stale: { limit: { context: 32000, output: 4000 } }, retained: { limit: { context: 64000, output: 8000 } } },
      } } }
      let content = JSON.stringify(initial)
      installCodePuppyInlineConfigSource(() => content)
      const layer = AppNodeBuilder.build(LayerNode.group([Config.node, Bus.node]), [
        Config.node.replace(Config.configured({ global: false, system: false, file, content })),
        Location.node.replace(Layer.succeed(Location.Service, Location.Service.of(location({ directory: AbsolutePath.make(tmp.path) })))),
        Global.node.replace(Global.layerWith({ config: path.join(tmp.path, "global"), home: tmp.path })),
        Credential.node.replace(emptyCredentialNode), WellKnown.node.replace(emptyWellknownNode),
        Watcher.node.replace(Watcher.testLayer),
      ])
      yield* Effect.gen(function* () {
        const config = yield* Config.Service
        const watcher = yield* Watcher.Test
        const providers = Config.latest(yield* config.entries(), "providers")!
        expect(Object.keys(providers.codepuppy!.models!)).toEqual(["stale", "retained"])
        content = JSON.stringify({ providers: { codepuppy: { ...initial.providers.codepuppy, models: {
          retained: { limit: { context: 128000, output: 16000 } },
          added: { limit: { context: 256000, output: 32000 } },
        } } } })
        yield* watcher.emit({ type: "update", path: file })
        const refreshed = yield* eventually(config.entries().pipe(Effect.map(entries => Config.latest(entries, "providers")!)),
          value => !!value.codepuppy?.models?.added)
        expect(Object.keys(refreshed.codepuppy!.models!)).toEqual(["retained", "added"])
        expect(refreshed.codepuppy!.models!.retained!.limit).toEqual({ context: 128000, output: 16000 })
        expect(refreshed.codepuppy!.settings).toEqual(initial.providers.codepuppy.settings)
        expect(refreshed.codepuppy!.package).toBe(initial.providers.codepuppy.package)
      }).pipe(Effect.provide(Layer.mergeAll(layer, Watcher.testLayer)))
    }))))
  } finally {
    installCodePuppyInlineConfigSource(undefined)
  }
  expect(readCodePuppyInlineConfig(fallback)).toBe(fallback)
}, 120_000)
