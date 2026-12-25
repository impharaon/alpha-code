// What Code Puppy is to the system it is installed in and to the updater of an installed one. The packaging
// configuration and the route manifest of the released client (`packages/ui-mac`) and the native candidate all take it from here,
// because an update takes the place of an installed application only when it is the same one. Nothing is imported: pages read the
// schemes too.

export type Channel = "dev" | "beta" | "prod"
export const CHANNELS: readonly Channel[] = ["dev", "beta", "prod"]

/**
 * The bundle identifier. macOS ties what the user granted to it, and the updater takes nothing with another one. The older client
 * also calls its data folder so, the native one does not (`DATA_ROOTS` in `candidate.ts`).
 */
export const APP_IDS = { dev: "com.tide.codepuppy.dev", beta: "com.tide.codepuppy.beta", prod: "com.tide.codepuppy" } as const satisfies Record<Channel, string>

/** The name under which the user knows it, and that of the application folder. */
export const PRODUCT_NAMES = { dev: "Code Puppy", beta: "Code Puppy Beta", prod: "Code Puppy" } as const satisfies Record<Channel, string>

/** The links the system hands to it: those of the application and the way back from a sign-in. */
export const URL_SCHEMES = { application: "opencode", auth: "codepuppy" } as const

/** What the name of a released file starts with, in front of its system and processor. */
export const RELEASE_FILE = "codepuppy"
