import { Deferred, Effect } from "effect"

export function forwardInitializationFailure<A>(initialization: Deferred.Deferred<A, unknown>) {
  return <B, E, R>(effect: Effect.Effect<B, E, R>) =>
    effect.pipe(Effect.tapCause((cause) => Deferred.failCause(initialization, cause)))
}

/**
 * Window-first boot waits until initialization settles, whatever its outcome; the renderer reports a failure itself.
 * #1891: a rejected spawn arrives as a defect (Effect.promise), so every cause is absorbed, not only typed failures.
 */
export function initializationSettled<A>(initialization: Deferred.Deferred<A, unknown>) {
  return Deferred.await(initialization).pipe(Effect.catchCause(() => Effect.void))
}
