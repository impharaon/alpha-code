// #2000 D2 (owner decision 2026-12-08): a folder whose view is open in the desktop is never evicted for idleness;
// a folder nobody shows still is. Measured on the production idle sweep (location-activity.ts) with real Locations,
// wired like location-retain.test.ts. The lease lives in packages/util/src/codepuppy-location-view.ts.
// Red on 08c18a2c30: the sweep knows nothing of the view, so the shown folder is evicted with its idle sibling.
import { expect } from "bun:test"
import { Clock, Duration, Effect, Layer, RcMap, Schedule } from "effect"
import { AppNodeBuilder } from "@opencode/core/effect/app-node-builder"
import { LayerNode } from "@opencode/util/effect/layer-node"
import { makeGlobalNode } from "@opencode/util/effect/app-node"
import { Global } from "@opencode/util/global"
import { LOCATION_VIEW_LEASE_MS, markLocationViewed } from "@opencode/util/codepuppy-location-view"
import { Bus } from "@opencode/core/bus"
import { Database } from "@opencode/core/database/database"
import { Job } from "@opencode/core/job"
import { Location } from "@opencode/core/location"
import { LocationActivity } from "@opencode/core/location-activity"
import { LocationServiceMap } from "@opencode/core/location-services"
import { AbsolutePath } from "@opencode/core/schema"
import { Session } from "@opencode/core/session"
import { SessionExecution } from "@opencode/core/session/execution"
import { SessionStore } from "@opencode/core/session/store"
import { tempGlobalLayer } from "./fixture/global"
import { offlineModels } from "./fixture/models"
import { tmpdirScoped } from "./fixture/tmpdir"
import { testEffect } from "./lib/effect"

// The sweep measures idleness on this clock; only the test moves it past the TTL (see location-retain.test.ts).
const timeToLive = Duration.minutes(1)
const idle = { millis: 0 }
const live = Clock.Clock.defaultValue()
const activityClock: Clock.Clock = {
  currentTimeMillisUnsafe: () => live.currentTimeMillisUnsafe() + idle.millis,
  currentTimeMillis: Effect.sync(() => live.currentTimeMillisUnsafe() + idle.millis),
  currentTimeNanosUnsafe: () => live.currentTimeNanosUnsafe() + BigInt(idle.millis) * 1_000_000n,
  currentTimeNanos: Effect.sync(() => live.currentTimeNanosUnsafe() + BigInt(idle.millis) * 1_000_000n),
  monotonicTimeNanosUnsafe: () => live.monotonicTimeNanosUnsafe(),
  monotonicTimeNanos: live.monotonicTimeNanos,
  sleep: (duration) => live.sleep(duration),
}

const it = testEffect(
  AppNodeBuilder.build(
    LayerNode.group([Database.node, Bus.node, Session.node, LocationServiceMap.node, LocationActivity.node]),
    [
      Global.node.replace(tempGlobalLayer),
      offlineModels,
      LocationActivity.node.replace(
        makeGlobalNode({
          service: LocationActivity.Service,
          layer: LocationActivity.layer({ timeToLive, sweepInterval: "100 millis" }).pipe(
            Layer.provide(Layer.succeed(Clock.Clock, activityClock)),
          ),
          deps: [Bus.node, Job.node, LocationServiceMap.node, SessionExecution.node, SessionStore.node],
        }),
      ),
    ],
  ),
)

it.live(
  "#2000 D2: the idle sweep keeps the folder the desktop shows and evicts it once nobody shows it",
  () =>
    Effect.gen(function* () {
      const locations = yield* LocationServiceMap.Service
      const [shown, sibling] = yield* Effect.forEach([0, 1], () =>
        tmpdirScoped().pipe(
          Effect.map((dir) =>
            LocationServiceMap.canonical(Location.Ref.make({ directory: AbsolutePath.make(dir.path) })),
          ),
        ),
      )
      yield* locations.contextEffect(shown).pipe(Effect.scoped)
      yield* locations.contextEffect(sibling).pipe(Effect.scoped)
      markLocationViewed(shown)
      const cached = (ref: Location.Ref) => RcMap.has(locations.rcMap, ref)
      // Each poll idles every location for a full TTL, whenever the sweep first saw it.
      const until = (check: Effect.Effect<boolean>) =>
        Effect.sync(() => {
          idle.millis += Duration.toMillis(timeToLive)
        }).pipe(
          Effect.andThen(check),
          Effect.flatMap((done) => (done ? Effect.void : Effect.fail("pending"))),
          Effect.retry(Schedule.spaced("20 millis")),
          Effect.timeout("10 seconds"),
          Effect.orDie,
        )

      // Both are idle; the sweep that evicts the sibling keeps the shown folder.
      yield* until(cached(sibling).pipe(Effect.map((has) => !has)))
      expect(yield* cached(shown)).toBe(true)

      // The desktop stopped showing it: its last renewal is older than one lease.
      markLocationViewed(shown, Date.now() - LOCATION_VIEW_LEASE_MS - 1)
      yield* until(cached(shown).pipe(Effect.map((has) => !has)))
    }),
  30_000,
)
