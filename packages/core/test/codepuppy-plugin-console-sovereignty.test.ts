import { expect } from "bun:test"
import { Effect } from "effect"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { Location } from "@opencode/core/location"
import { PluginInternal } from "@opencode/core/plugin/internal"
import { __resetCodePuppyBootstrapForTests, publishCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"
import { tempLocationLayer } from "./fixture/location"
import { offlineModels } from "./fixture/models"
import { hostedConfigDocument } from "./fixture/codepuppy-bootstrap"
import { testEffect } from "./lib/effect"
import { PluginTestLayer } from "./plugin/fixture"

// Integration: both arms construct the real builtin inventory; guarded policy remains upstream-owned.
const it = testEffect(PluginTestLayer)

it.effect("desktop excludes Console before generation construction while ordinary hosts and guarded policy stay intact", () =>
  Effect.gen(function* () {
    try {
      __resetCodePuppyBootstrapForTests()
      const ordinary = yield* PluginInternal.list()
      const ids = (list: typeof ordinary) => [...list.pre, ...list.post].map(plugin => plugin.id)
      expect(ids(ordinary)).toContain("opencode.provider.opencode")
      publishCodePuppyBootstrap(hostedConfigDocument("/isolated/plugin-test"))
      const hosted = yield* PluginInternal.list()
      expect(ids(hosted)).not.toContain("opencode.provider.opencode")
      expect(ids(hosted)).toContain("opencode.config.policy")
      expect(PluginInternal.guarded.has("opencode.config.policy")).toBe(true)
      expect(PluginInternal.guarded.has("opencode.provider.opencode")).toBe(true)
      // The other plugin a hosted engine leaves out registers every connected server's skills with their full text; Code Puppy
      // lists and loads them itself, on demand and behind its own consent (ADR-054).
      expect(ids(ordinary)).toContain("opencode.mcp.skill")
      expect(ids(hosted)).toEqual(ids(ordinary).filter(id => !["opencode.provider.opencode", "opencode.mcp.skill"].includes(id)))
    } finally {
      __resetCodePuppyBootstrapForTests()
    }
  }).pipe(Effect.provide(AppNodeBuilder.build(PluginInternal.requirements, [Location.node.replace(tempLocationLayer), offlineModels]))),
)
