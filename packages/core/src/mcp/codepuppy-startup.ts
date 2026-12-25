import type { ConnectorLaunchFailure, PinnedFileDelivery } from "@opencode/util/codepuppy-connector-launch"
/**
 * Code Puppy's MCP startup rules on OpenCode 2 (#1563, #1572; #1662 L4 ruling item 5). Used by the re-taken
 * `client.ts` (classification at the source), `connection.ts` (start concurrency) and `index.ts` (background
 * reconnect). One definition of each rule; the re-taken files only call it.
 *
 *   · AC2  a start that fails names its cause: workspace_missing / dependency_missing / docker_missing /
 *          docker_stopped / download_failed / spawn_failed for a local server, handshake_timeout, auth, protocol, or the network layer Code Puppy's classifier attributes
 *          (packages/schema/src/codepuppy-net-failure.ts) for a remote one; `transport` when no layer is attributed.
 *   · AC3  a failed remote server reconnects in the background after 30 s, doubling per consecutive failure up to
 *          10 min, reset by a success. Deterministic answers another attempt will not change (auth, policy,
 *          tls-cert, http 4xx, protocol) and every local failure stay failed.
 *   · AC5  at most four servers start (spawn or connect, handshake, tools/list) at once, across every Location.
 */
import { Semaphore } from "effect"
import { PlatformError } from "effect"
import { classifyNetFailure, engineNetFailurePath, type CodepuppyFailureCode } from "@opencode/schema/codepuppy-net-failure"
import { tryCodePuppyBootstrap } from "@opencode/util/codepuppy-bootstrap"

export const START_CONCURRENCY = 4
/** Shared by every Location in the process, like v1's instance-wide limit. */
export const startPermits = Semaphore.makeUnsafe(START_CONCURRENCY)

export const RECONNECT_BASE_MS = 30_000
export const RECONNECT_CAP_MS = 600_000

/** I-02: a local server process that exits on its own is restarted this many times, then waits for the user. */
export const LOCAL_RESTART_LIMIT = 3

/** Delay before the background reconnect that follows the `failures`-th consecutive failure (1-based). */
export const reconnectDelay = (failures: number) =>
  Math.min(RECONNECT_BASE_MS * 2 ** Math.max(0, failures - 1), RECONNECT_CAP_MS)

export interface StartFailure {
  /** A registered code: index.ts prefixes the failed status with it, and the desktop reads it back (#1564). */
  readonly code: CodepuppyFailureCode
  readonly reconnect: boolean
  readonly failure?: ConnectorLaunchFailure
}

// The cause travels beside upstream's error classes rather than on them, so `errors.ts` stays upstream's.
const startFailures = new WeakMap<object, StartFailure>()
/** Records why a connection attempt failed on the error that reports it, and returns that error. */
export const nameStartFailure = <E extends object>(error: E, cause: StartFailure): E => {
  startFailures.set(error, cause)
  return error
}
export const namedStartFailure = (error: unknown): StartFailure | undefined =>
  typeof error === "object" && error !== null ? startFailures.get(error) : undefined

/** #1563, #2000: the registered code of a launch that failed before its server ran. */
export function launchFailureCode(failure: ConnectorLaunchFailure): StartFailure["code"] {
  switch (failure.kind) {
    case "dependency":
      return "dependency_missing"
    case "workspace":
      return failure.reason === "missing" ? "workspace_missing" : "workspace_not_git" // a distinct reason, not a spawn failure
    case "docker":
      return failure.state === "not-installed" ? "docker_missing" : "docker_stopped"
    case "download":
      return "download_failed"
    default:
      return "spawn_failed"
  }
}

const RECONNECT_CODES = new Set([
  "transport",
  "dns",
  "tcp",
  "connect-timeout",
  "tls-silent",
  "tls-failed",
  "timeout",
  "handshake_timeout",
])

/**
 * Names why a connection attempt failed. `hints` carries what only the MCP client module can tell from its own
 * error classes: whether the SDK timed out waiting for the server, and the HTTP status a remote server answered.
 */
export function classifyStartFailure(
  error: unknown,
  config: { readonly type: string; readonly url?: string; readonly command?: readonly string[] },
  hints: { readonly timedOut?: boolean; readonly httpStatus?: number; readonly download?: PinnedFileDelivery; readonly preparation?: { readonly stderr: string } } = {},
  env: Record<string, string | undefined> = process.env,
  egressProxy: string | undefined = tryCodePuppyBootstrap()?.network.egressProxy,
): StartFailure {
  if (hints.preparation) {
    const detail = hints.preparation.stderr
    const http = /(?:^Requirement source HTTP (\d{3})(?: https?:\/\/\S+)?\s*$|^npm (?:error|ERR!) code E(\d{3})\s*$|HTTP status (?:client|server) error \((\d{3})\b)/m.exec(detail)
    const code = /(?:^(?:npm (?:error|ERR!) code|Connector source code) ([A-Z][A-Z_0-9]+)\s*$|\breason: connect ([A-Z][A-Z_0-9]+)\b)/m.exec(detail)
    const status = http ? Number(http[1] ?? http[2] ?? http[3]) : undefined
    const errno = code?.[1] ?? code?.[2]
    const network = classifyNetFailure({ code: errno, status, message: detail }, { via: "other" })
    const temporary = status !== undefined ? status === 429 || status >= 500 && status < 600
      : network !== undefined && ["dns", "tcp", "connect-timeout", "timeout"].includes(network.layer) || errno === "ETIMEDOUT" || errno === "ESOCKETTIMEDOUT" || /Failed to (?:fetch|download)[\s\S]*\b(?:operation|request) timed out\b/.test(detail)
    return { code: "spawn_failed", reconnect: false, failure: { kind: temporary ? "download" : "unknown", detail } }
  }
  if (hints.download && !hints.download.result.ok) {
    const fact = hints.download.failure
    const temporary = fact?.kind === "connect" || fact?.kind === "timeout" || (fact?.kind === "http" && (fact.status === 429 || fact.status >= 500))
    return { code: "spawn_failed", reconnect: false, failure: { kind: temporary ? "download" : "unknown", detail: fact?.detail ?? hints.download.result.error } }
  }
  const remote = config.type === "remote"
  if (hints.timedOut) return { code: "handshake_timeout", reconnect: remote }
  if (!remote) {
    if (PlatformError.isPlatformError(error) && error.reason._tag === "NotFound") {
      // The spawner checks the working directory (FileSystem.access) before it spawns the command.
      if (error.reason.module === "FileSystem")
        return { code: "workspace_missing", reconnect: false, failure: { kind: "workspace", reason: "missing" } }
      if (error.reason.module === "ChildProcess")
        return {
          code: "dependency_missing", reconnect: false,
          ...(config.command?.[0] !== undefined
            ? { failure: { kind: "dependency", program: config.command[0] } as const }
            : {}),
        }
    }
    return { code: "spawn_failed", reconnect: false }
  }
  if (hints.httpStatus === 401 || hints.httpStatus === 403) return { code: "auth", reconnect: false }
  const net = classifyNetFailure(error, engineNetFailurePath(config.url, env, egressProxy))
  if (net && net.layer !== "http") return { code: net.layer, reconnect: RECONNECT_CODES.has(net.layer) }
  if (hints.httpStatus !== undefined) return { code: "http", reconnect: hints.httpStatus >= 500 }
  if (!net) return { code: "transport", reconnect: true }
  return { code: net.layer, reconnect: RECONNECT_CODES.has(net.layer) || (net.layer === "http" && Number(net.code) >= 500) }
}
