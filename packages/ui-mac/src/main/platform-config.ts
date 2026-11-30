import { ENVIRONMENTS, LIMITS, loadEnvironments, loadLimits, selectEnvironment } from "@codepuppy/contracts-consumer"

export const environmentRegistry = loadEnvironments(ENVIRONMENTS)
export function alphaEnvironment() { return selectEnvironment(import.meta.env.ALPHA_ENV, environmentRegistry) }
export const platformLimits = loadLimits(LIMITS)
