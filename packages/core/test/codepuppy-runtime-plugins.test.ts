import { expect } from "bun:test"
import { Effect, Layer } from "effect"
import path from "node:path"
import { existsSync, symlinkSync } from "node:fs"
import {
  bindRuntimePluginHost,
  createRuntimePluginHost,
  runtimePluginAttempt,
  type RuntimePluginHost,
} from "@opencode/plugin/codepuppy-runtime-plugins"
import { PluginModule } from "@opencode/core/plugin/module"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { Npm } from "@opencode/util/npm"
import { Global } from "@opencode/util/global"
import { Watcher } from "@opencode/core/filesystem/watcher"
import { PluginTestLayer } from "./plugin/fixture"
import { setOrganizationPolicy } from "./fixture/policy"
import { host } from "./plugin/host"
import { tempGlobalLayer } from "./fixture/global"
import { tmpdirScoped } from "./fixture/tmpdir"
import { testEffect } from "./lib/effect"
import type { HostCodeOutcome } from "@opencode/schema/codepuppy-runtime-plugins"

let active: RuntimePluginHost
bindRuntimePluginHost({
  purpose: "interactive",
  admit: (ref) => active.admit(ref),
  begin: (ref, directory) => active.begin(ref, directory),
  settle: (attempt, outcome) => active.settle(attempt, outcome),
})
const it = testEffect(
  Layer.mergeAll(
    PluginTestLayer,
    AppNodeBuilder.build(Npm.node, [Global.node.replace(tempGlobalLayer)]),
    Watcher.layer().pipe(Layer.provide(Watcher.nativeLayer)),
  ),
)

it.live("runtime admission precedes evaluation and settles setup and reserved identities", () =>
  Effect.gen(function* () {
    const directory = yield* tmpdirScoped()
    const modules = yield* PluginModule.make()
    const outcomes: HostCodeOutcome[] = []
    let checkpoint = false
    const snapshot = {
      v: 1 as const,
      revision: 1,
      projectTrust: [],
      enabledSkillDirs: [],
      packages: [] as import("@opencode/schema/codepuppy-runtime-plugins").RuntimePluginPackage[],
    }
    active = createRuntimePluginHost({
      purpose: "interactive",
      snapshot,
      begin: async () => (checkpoint ? { ok: true, attemptId: "attempt" } : { ok: false, code: "runtime-unavailable" }),
      settle: async (_attempt, outcome) => {
        outcomes.push(outcome)
      },
    })
    for (const id of ["ordinary", "codepuppy.ext", "opencode.config.policy", "broken"]) {
      const target = path.join(directory.path, id)
      const sentinel = path.join(target, "evaluated")
      yield* Effect.promise(() =>
        Bun.write(
          path.join(target, "server.mjs"),
          `import { writeFileSync } from 'node:fs'; writeFileSync(${JSON.stringify(sentinel)}, 'yes'); ${id === "broken" ? "throw new Error('import failed');" : ""} export default { id: ${JSON.stringify(id)}, async setup() {} }`,
        ),
      )
      yield* Effect.promise(() =>
        Bun.write(path.join(target, "gui-experimental.cjs"), "throw new Error('must not load GUI')"),
      )
      snapshot.packages.push({
        packageId: "local:" + id,
        scope: "global",
        grants: ["host-code"],
        entries: [
          {
            entry: { kind: "opencode-plugin", id },
            enabled: true,
            tripped: false,
            hostCode: {
              materialization: "copy",
              sourceKey: target,
              policyResources: [target],
              runtimeDigest: `sha256:${"0".repeat(64)}`,
              runtimeRoot: target,
              loadTarget: target,
            },
          },
        ],
      })
      const operation = { type: "add" as const, target, options: {} }
      checkpoint = false
      expect(yield* modules.load(operation, { directory: directory.path })).toEqual({ blocked: true })
      expect(existsSync(sentinel)).toBe(false)
      checkpoint = true
      const loaded = yield* modules.load(operation, { directory: directory.path })
      expect(existsSync(sentinel)).toBe(true)
      if (id !== "ordinary") {
        expect(loaded).toEqual({ blocked: true })
        continue
      }
      if ("blocked" in loaded || "pending" in loaded) throw Error("generation expected")
      expect(loaded.features).toEqual({ server: true })
      expect(loaded.gui).toBeUndefined()
      expect(runtimePluginAttempt({ ...loaded })).toBe("attempt")
      yield* loaded.effect(host())
    }
    expect(outcomes).toEqual([
      { phase: "setup-complete" },
      { phase: "load-failed", reason: "reserved-id" },
      { phase: "load-failed", reason: "reserved-id" },
      { phase: "load-failed", reason: "load-failed" },
    ])
  }),
)

it.live("every original source and resolved load path can deny runtime code before its checkpoint", () =>
  Effect.gen(function* () {
    const directory = yield* tmpdirScoped()
    const modules = yield* PluginModule.make()
    for (const [index, [resource, denied]] of [
      ["@scope/name@^1", "@scope/name"],
      ["alias@npm:@scope/name@1.0.0", "@scope/name"],
      ["git+https://github.com/owner/runtime.git#" + "a".repeat(40), "runtime"],
      ["original-name", "original-name"],
      ["native", "raw-path"],
      ["native", "real-path"],
    ].entries()) {
      const real = path.join(directory.path, String(index))
      const target = real + "-alias"
      const sentinel = path.join(real, "evaluated")
      yield* Effect.promise(() =>
        Bun.write(
          path.join(real, "server.mjs"),
          `import { writeFileSync } from 'node:fs'; writeFileSync(${JSON.stringify(sentinel)}, 'yes'); export default { id:'ordinary', setup:async()=>{} }`,
        ),
      )
      symlinkSync(real, target)
      let begun = 0
      active = createRuntimePluginHost({
        purpose: "interactive",
        snapshot: {
          projectTrust: [],
          packages: [
            {
              packageId: "local:policy",
              scope: "global",
              grants: ["host-code"],
              entries: [
                {
                  entry: { kind: "opencode-plugin", id: "entry" },
                  enabled: true,
                  tripped: false,
                  hostCode: {
                    materialization: "copy",
                    sourceKey: resource!,
                    policyResources: [resource!],
                    runtimeDigest: `sha256:${"0".repeat(64)}`,
                    runtimeRoot: real,
                    loadTarget: target,
                  },
                },
              ],
            },
          ],
        },
        begin: async () => {
          begun++
          return { ok: true, attemptId: "policy-attempt" }
        },
        settle: async () => {},
      })
      yield* setOrganizationPolicy([
        {
          action: "plugin.use",
          resource: denied === "raw-path" ? target : denied === "real-path" ? real : denied!,
          effect: "deny",
        },
      ])
      expect(yield* modules.load({ type: "add", target, options: {} }, { directory: directory.path })).toEqual({
        blocked: true,
      })
      expect(begun).toBe(0)
      expect(existsSync(sentinel)).toBe(false)
    }
    yield* setOrganizationPolicy(undefined)
  }),
)
