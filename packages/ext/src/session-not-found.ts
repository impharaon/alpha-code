/** How the plugin session API reports a session that does not exist (OpenCode 2.6.7, `@opencode/plugin` promise adapter). */
export const sessionNotFound = (error: unknown): boolean =>
  typeof error === "object" && error !== null && "_tag" in error && error._tag === "SessionNotFoundError"
