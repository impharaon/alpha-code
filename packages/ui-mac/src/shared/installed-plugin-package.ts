/** Main's local receipt of one located command source (DESIGN-local-plugin-install §4.16); it never enters a catalog payload. */
export type CommandSourceBinding = { command: string; resolvedRoot: string; mode: "copy" | "link"; identity: string }
