import { expect, test } from "bun:test"
import { Deferred, Effect } from "effect"
import { forwardInitializationFailure, initializationSettled, openWindowFirst } from "./initialization"

// #1891: spawnLocalServer runs inside Effect.promise, so a rejected spawn is a defect (Cause.die), not a typed failure.
const spawnRejected = (initialization: Deferred.Deferred<{ url: string }, unknown>) =>
  Effect.promise<{ url: string }>(() => Promise.reject(new Error("sidecar exited before health check passed"))).pipe(
    Effect.flatMap((connection) => Deferred.succeed(initialization, connection)),
    forwardInitializationFailure(initialization),
    Effect.forkChild,
  )

test("a rejected sidecar spawn settles initialization, so window-first boot goes on to open the window", async () => {
  const serverReady = Deferred.makeUnsafe<{ url: string }, unknown>()
  let windowOpened = false
  const boot = await Effect.runPromiseExit(
    Effect.gen(function* () {
      yield* spawnRejected(serverReady)
      yield* initializationSettled(serverReady)
      windowOpened = true
    }),
  )
  expect(boot._tag).toBe("Success")
  expect(windowOpened).toBe(true)
})

test("the renderer's awaitInitialization rejects with the spawn error instead of hanging", async () => {
  const serverReady = Deferred.makeUnsafe<{ url: string }, unknown>()
  await Effect.runPromiseExit(Effect.gen(function* () {
    yield* spawnRejected(serverReady)
    yield* initializationSettled(serverReady)
  }))
  const awaitInitialization = Effect.runPromise(Deferred.await(serverReady))
  await expect(awaitInitialization).rejects.toThrow("sidecar exited before health check passed")
})

// #2000 F8: red on 08c18a2c30 — boot opened the window only after the engine's ready message (6.6 s on the owner's launch).
// The window opens while the engine is still starting; boot itself still waits for the engine (the steps after it, and the
// forked spawn, depend on that), and a failed start still ends with the window open to show it.
test.each(["ready", "failed"] as const)("the window opens before the engine is %s, and boot goes on only once it is", async (outcome) => {
  const serverReady = Deferred.makeUnsafe<{ url: string }, unknown>()
  const order: string[] = []
  const boot = Effect.runPromise(
    openWindowFirst(serverReady, () => order.push("window")).pipe(Effect.andThen(Effect.sync(() => order.push("after engine")))),
  )
  await new Promise((resolve) => setTimeout(resolve, 20))
  expect(order).toEqual(["window"])
  order.push(`engine ${outcome}`)
  if (outcome === "ready") Deferred.doneUnsafe(serverReady, Effect.succeed({ url: "http://127.0.0.1:0" }))
  else Deferred.doneUnsafe(serverReady, Effect.fail(new Error("sidecar exited before ready")))
  await boot
  expect(order).toEqual(["window", `engine ${outcome}`, "after engine"])
})
