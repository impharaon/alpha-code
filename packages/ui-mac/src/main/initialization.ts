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

/**
 * #2000 F8: the window opens before the engine is ready. The renderer shows its starting splash and gates every action on
 * this same initialization (awaitInitialization); boot still waits here until it settles, so the forked spawn lives to
 * completion and the steps after it (menu, updater, sign-in renewal) still start only once the engine is up.
 */
export function openWindowFirst<A>(initialization: Deferred.Deferred<A, unknown>, open: () => void) {
  return Effect.sync(open).pipe(Effect.andThen(initializationSettled(initialization)))
}
