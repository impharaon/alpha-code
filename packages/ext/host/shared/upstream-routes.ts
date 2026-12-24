/**
 * Every HTTP route of the engine and what Code Puppy does about it: one closed set, no pattern and no default.
 * `upstream-perception-dispositions.test.ts` compares it with the routes the engine declares, so a route that a new OpenCode
 * brings fails that test until someone decides about it here. A route is reached with the engine's password only.
 *   · `served` — was there in OpenCode 2.2.5, or is used by Code Puppy;
 *   · `off`    — the engine itself refuses it, for the reason given;
 *   · `unused` — new in 2.6.7 and served, but called by nothing of ours;
 *   · `closed` — `engine/engine-embed.ts` answers it as a path that does not exist.
 */
export type UpstreamRoutes = {
  readonly state: "served" | "off" | "unused" | "closed"
  readonly reason?: string
  readonly routes: readonly string[]
}
const off = (reason: string) => ({ state: "off", reason }) as const
const unused = (reason: string) => ({ state: "unused", reason }) as const
const closed = (reason: string) => ({ state: "closed", reason }) as const

export const UPSTREAM_ROUTES: readonly UpstreamRoutes[] = [
  { ...closed("No phone receives notifications of Code Puppy, and nothing of ours registers one. Open, a request could leave a device that is told about conversations."), routes: [
    "DELETE /api/experimental/push/device/:deviceID", "DELETE /api/experimental/push/device/:deviceID/session/:sessionID",
    "DELETE /api/experimental/push/session/:sessionID", "GET /api/experimental/push", "PATCH /api/experimental/push/device/:deviceID",
    "PUT /api/experimental/push/device/:deviceID", "PUT /api/experimental/push/device/:deviceID/session/:sessionID",
    "PUT /api/experimental/push/session/:sessionID", "PUT /api/experimental/push/settings",
  ] },
  { ...closed("Shared values for upstream's own screens. Nothing of ours reads or writes them."), routes: [
    "POST /api/experimental/space/reset", "POST /api/experimental/space/subscribe", "POST /api/experimental/space/sync",
    "POST /api/experimental/space/unsubscribe", "POST /api/experimental/space/write",
  ] },
  { ...off("ADR-022: Code Puppy's own scheduler is the only one; the engine answers that automations are disabled, and lists none."), routes: [
    "DELETE /api/experimental/automation/:automationID", "GET /api/experimental/automation", "GET /api/experimental/automation/:automationID",
    "PATCH /api/experimental/automation/:automationID", "POST /api/experimental/automation", "POST /api/experimental/automation/:automationID/pause",
    "POST /api/experimental/automation/:automationID/resume", "POST /api/experimental/automation/:automationID/run",
  ] },
  { ...off("The switch `machines` is off."), routes: [
    "DELETE /api/experimental/machine/:name", "GET /api/experimental/machine", "GET /api/experimental/machine/file/list",
    "GET /api/experimental/machine/file/read", "GET /api/experimental/machine/link", "POST /api/experimental/machine",
    "POST /api/experimental/machine/:name/update", "POST /api/experimental/machine/file/ticket",
  ] },
  { ...off("The switch `env_secrets` is off."), routes: [
    "DELETE /api/experimental/secret", "GET /api/experimental/secret", "PUT /api/experimental/secret",
  ] },
  { ...off("The switch `session_asset` is off."), routes: [
    "GET /api/experimental/session/:sessionID/asset",
  ] },
  { ...off("The switch `no_project` is off."), routes: [
    "POST /api/experimental/location/scratch",
  ] },
  { ...off("Needs a ticket of the upstream browser plugin, which Code Puppy does not load."), routes: [
    "GET /api/experimental/browser/tunnel",
  ] },
  { ...unused("Writes files into the engine's data folder, which conversations and automation runs share; see `media_blob`."), routes: [
    "DELETE /api/experimental/blob/:blobID", "GET /api/experimental/blob", "GET /api/experimental/blob/:blobID",
    "GET /api/experimental/blob/:blobID/content", "PATCH /api/experimental/blob/:blobID", "POST /api/experimental/blob",
  ] },
  { ...unused("Asks a model of the user's for speech, a transcript or a video, and is paid like any request."), routes: [
    "GET /api/experimental/generate/video/:id", "POST /api/experimental/generate/speech", "POST /api/experimental/generate/transcription",
    "POST /api/experimental/generate/video",
  ] },
  { ...off("The switch `mcp_apps` is off; Code Puppy shows these views itself (#1886)."), routes: [
    "POST /api/experimental/mcp/:server/app/call", "POST /api/experimental/mcp/:server/app/resource",
  ] },
  { ...unused("Stops one background job of a conversation."), routes: [
    "POST /api/experimental/job/:id/cancel",
  ] },
  { ...unused("Reads what the engine knows: its switches, a conversation's context and its size, a file of a skill."), routes: [
    "GET /api/experimental/flag", "GET /api/experimental/session/:sessionID/context/raw", "GET /api/experimental/session/:sessionID/context/usage",
    "GET /api/experimental/skill/:skillID/file/*",
  ] },
  { state: "served", routes: [
    "DELETE /api/credential/:credentialID", "DELETE /api/debug/location", "DELETE /api/experimental/artifacts/:artifactID",
    "DELETE /api/experimental/fs/watch", "DELETE /api/experimental/mcp/:server", "DELETE /api/experimental/persistent-pty/:ptyID",
    "DELETE /api/experimental/session/:sessionID/instructions/entries/:key", "DELETE /api/integration/:integrationID/connect/command/:attemptID",
    "DELETE /api/integration/:integrationID/connect/oauth/:attemptID", "DELETE /api/permission/saved/:id", "DELETE /api/pty/:ptyID",
    "DELETE /api/session/:sessionID", "DELETE /api/session/:sessionID/form/:formID", "DELETE /api/session/:sessionID/inbox/:inboxID",
    "DELETE /api/session/:sessionID/revert", "DELETE /api/shell/:id", "DELETE /api/worktree", "GET /api/agent", "GET /api/agent/:agentID",
    "GET /api/command", "GET /api/config", "GET /api/config/shell", "GET /api/credential", "GET /api/debug/location", "GET /api/event",
    "GET /api/experimental/artifacts", "GET /api/experimental/artifacts/:artifactID", "GET /api/experimental/artifacts/:artifactID/view/*",
    "GET /api/experimental/artifacts/providers", "GET /api/experimental/client-mcp", "GET /api/experimental/job",
    "GET /api/experimental/media/:hash", "GET /api/experimental/migration/v1", "GET /api/experimental/persistent-pty/:ptyID",
    "GET /api/experimental/persistent-pty/:ptyID/connect", "GET /api/experimental/persistent-pty/:ptyID/snapshot",
    "GET /api/experimental/session/:sessionID/export", "GET /api/experimental/session/:sessionID/instructions/entries",
    "GET /api/experimental/session/:sessionID/log", "GET /api/experimental/session/:sessionID/terminal",
    "GET /api/experimental/session/:sessionID/terminal/read", "GET /api/experimental/session/stats", "GET /api/experimental/usage/limits",
    "GET /api/experimental/voice/models", "GET /api/form", "GET /api/fs/find", "GET /api/fs/list", "GET /api/fs/read/*", "GET /api/info",
    "GET /api/integration", "GET /api/integration/:integrationID", "GET /api/integration/:integrationID/connect/command/:attemptID",
    "GET /api/integration/:integrationID/connect/oauth/:attemptID", "GET /api/location", "GET /api/mcp", "GET /api/mcp/resource", "GET /api/model",
    "GET /api/model/default", "GET /api/permission/request", "GET /api/permission/saved", "GET /api/plugin", "GET /api/plugin/gui",
    "GET /api/project", "GET /api/provider", "GET /api/provider/:providerID", "GET /api/pty", "GET /api/pty/:ptyID", "GET /api/pty/:ptyID/connect",
    "GET /api/reference", "GET /api/session", "GET /api/session/:sessionID", "GET /api/session/:sessionID/context",
    "GET /api/session/:sessionID/diff", "GET /api/session/:sessionID/form", "GET /api/session/:sessionID/form/:formID",
    "GET /api/session/:sessionID/inbox", "GET /api/session/:sessionID/message", "GET /api/session/:sessionID/message/:messageID",
    "GET /api/session/:sessionID/permission", "GET /api/session/:sessionID/permission/:requestID", "GET /api/session/active", "GET /api/shell",
    "GET /api/shell/:id", "GET /api/shell/:id/output", "GET /api/skill", "GET /api/vcs", "GET /api/vcs/base", "GET /api/vcs/branch",
    "GET /api/vcs/diff", "GET /api/vcs/status", "GET /api/websearch/provider", "GET /api/worktree", "GET /auth/connect/:code",
    "PATCH /api/credential/:credentialID", "PATCH /api/experimental/artifacts/:artifactID", "PATCH /api/experimental/config",
    "PATCH /api/permission/saved/:id", "PATCH /api/project/:projectID", "PATCH /api/session/:sessionID",
    "PATCH /api/session/:sessionID/inbox/:inboxID", "POST /api/credential", "POST /api/credential/:credentialID/activate",
    "POST /api/debug/heap-dump", "POST /api/experimental/artifacts", "POST /api/experimental/client-mcp/token", "POST /api/experimental/fs/watch",
    "POST /api/experimental/fs/write", "POST /api/experimental/generate", "POST /api/experimental/generate/decisions",
    "POST /api/experimental/generate/image", "POST /api/experimental/generate/text", "POST /api/experimental/integration/wellknown",
    "POST /api/experimental/mcp/:server/connect", "POST /api/experimental/mcp/:server/disconnect",
    "POST /api/experimental/persistent-pty/:ptyID/connect-token", "POST /api/experimental/persistent-pty/handoff",
    "POST /api/experimental/persistent-pty/shutdown", "POST /api/experimental/session/:sessionID/skill",
    "POST /api/experimental/session/:sessionID/terminal", "POST /api/experimental/session/:sessionID/wait", "POST /api/experimental/session/import",
    "POST /api/experimental/voice/session", "POST /api/integration/:integrationID/connect/command",
    "POST /api/integration/:integrationID/connect/external", "POST /api/integration/:integrationID/connect/key",
    "POST /api/integration/:integrationID/connect/oauth", "POST /api/integration/:integrationID/connect/oauth/:attemptID/complete",
    "POST /api/location/reload", "POST /api/pair", "POST /api/plugin/check", "POST /api/plugin/update", "POST /api/pty",
    "POST /api/pty/:ptyID/connect-token", "POST /api/rpc/:rpcID/:method", "POST /api/session", "POST /api/session/:sessionID/agent",
    "POST /api/session/:sessionID/background", "POST /api/session/:sessionID/command", "POST /api/session/:sessionID/compact",
    "POST /api/session/:sessionID/fork", "POST /api/session/:sessionID/form", "POST /api/session/:sessionID/form/:formID/reply",
    "POST /api/session/:sessionID/generate", "POST /api/session/:sessionID/interrupt", "POST /api/session/:sessionID/model",
    "POST /api/session/:sessionID/move", "POST /api/session/:sessionID/permission", "POST /api/session/:sessionID/permission/:requestID/reply",
    "POST /api/session/:sessionID/prompt", "POST /api/session/:sessionID/revert/commit", "POST /api/session/:sessionID/revert/stage",
    "POST /api/session/:sessionID/shell", "POST /api/session/:sessionID/synthetic", "POST /api/session/:sessionID/view", "POST /api/shell",
    "POST /api/vcs/init", "POST /api/websearch", "POST /api/worktree", "POST /api/worktree/refresh", "PUT /api/experimental/mcp/:server",
    "PUT /api/experimental/persistent-pty/:ptyID", "PUT /api/experimental/session/:sessionID/instructions/entries/:key", "PUT /api/pty/:ptyID",
    "PUT /api/session/:sessionID/environment",
  ] },
]

const CLOSED_ROOTS = [
  ...new Set(
    UPSTREAM_ROUTES.filter((group) => group.state === "closed").flatMap((group) =>
      group.routes.map((route) => route.slice(route.indexOf("/")).split("/").slice(0, 4).join("/")),
    ),
  ),
]

/** Whether `url` leads to a closed route, read as the engine's router reads it: any case, doubled slashes and escapes included. */
export function isClosedRoute(url: string): boolean {
  let path = url.replace(/^[a-z]+:\/\/[^/]*/i, "").replace(/[?#].*$/, "")
  try {
    path = decodeURIComponent(path)
  } catch {}
  path = path.replace(/\/{2,}/g, "/").toLowerCase()
  return CLOSED_ROOTS.some((root) => path === root || path.startsWith(root + "/"))
}
