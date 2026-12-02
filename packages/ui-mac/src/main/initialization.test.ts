import { expect, test } from "bun:test"
import { Deferred, Effect } from "effect"
import { forwardInitializationFailure, initializationSettled } from "./initialization"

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
