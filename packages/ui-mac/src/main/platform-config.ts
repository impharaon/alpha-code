import { ENVIRONMENTS, LIMITS, loadEnvironments, loadLimits, selectEnvironment } from "@codepuppy/contracts-consumer"

export const environmentRegistry = loadEnvironments(ENVIRONMENTS)
export const alphaEnvironment = selectEnvironment(import.meta.env.ALPHA_ENV, environmentRegistry)
export const platformLimits = loadLimits(LIMITS)
