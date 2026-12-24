// DESIGN-connector-local-reach §4.4 C4: which local endpoints an app has open right now — the loopback ports and local
// sockets listened on by processes of the app's own bundle (identified by bundle identifier), never by Code Puppy's own
// process tree (a fenced command running the app's bundled binary included), never by a bundle the fence can write.
// One atomic native snapshot per answer; nothing here is cached between answers.
import { lstatSync, realpathSync } from "node:fs"
import { homedir } from "node:os"
import { basename, dirname, join } from "node:path"
import type { AppEndpointsV1, ConnectorAppRef } from "../../../util/src/codepuppy-connector-launch"
import { outermostAppBundle } from "./app-bundles"
import { loadFenceAddon } from "../../../ext/host/main/process-fence-apply"
import { assertSeatbeltSafePath } from "../../../ext/host/main/process-fence-profile"

/** One listening process (native `listeningProcesses()`, codepuppy-fence package_manager.c). */
export type ListeningProcessV1 = {
  pid: number
  /** Kernel birth (`ri_proc_start_abstime`), the same identity packageManagerProcessIdentity uses. */
  startAbstime: bigint
  /** proc_pidpath's real path. */
  executable: string
  /** Main itself, a process whose parent chain reaches main, or one in main's resource coalition. */
  descendsFromHost: boolean
  /** LISTEN on a loopback (127/8, ::1) or wildcard (0.0.0.0, ::) address. */
  tcpPorts: number[]
  /** Listening (SO_ACCEPTCONN) local sockets bound to a path. */
  unixPaths: string[]
}

export function loadListeningProcesses(addonPath: string): () => ListeningProcessV1[] {
  const native = loadFenceAddon(addonPath) as unknown as { listeningProcesses?: () => ListeningProcessV1[] }
  if (typeof native.listeningProcesses !== "function") throw new Error("native module does not export listeningProcesses (stale build?)")
  return () => native.listeningProcesses!()
}

/** Main's own state directory, every local connector's XDG_STATE_HOME: where a bridge connector finds its app's connection file (B-3). */
export function mainStateHome(env: NodeJS.ProcessEnv = process.env, home = homedir()): string {
  return env.XDG_STATE_HOME || join(home, ".local", "state")
}

export function createAppEndpoints(deps: {
  listeningProcesses: () => ListeningProcessV1[]
  /** The bundle identifier a bundle's own Info.plist declares (app-bundles.ts). */
  bundleId: (appPath: string) => Promise<string | undefined>
  /** Whether this generation's fence reaches the bundle — it, an ancestor or anything inside (processFenceRulesReachBundle). */
  fenceWritable: (bundle: string) => boolean
  /** The real path of a listening socket: its directory resolved, the socket itself (not a link to one); throws otherwise. */
  socketPath?: (path: string) => string
}) {
  const socketPath = deps.socketPath ?? realSocketPath
  return async (app: ConnectorAppRef): Promise<AppEndpointsV1> => {
    const ports = new Set<number>()
    const sockets = new Set<string>()
    const owners = new Map<string, Promise<string | undefined>>()
    for (const listener of deps.listeningProcesses()) {
      if (listener.descendsFromHost) continue
      const bundle = outermostAppBundle(listener.executable)
      if (!bundle || deps.fenceWritable(bundle)) continue
      if (!owners.has(bundle)) owners.set(bundle, deps.bundleId(bundle))
      if ((await owners.get(bundle)) !== app.bundleId) continue
      for (const port of listener.tcpPorts) if (Number.isInteger(port) && port >= 1 && port <= 65535) ports.add(port)
      for (const path of listener.unixPaths) {
        try {
          sockets.add(assertSeatbeltSafePath(socketPath(path), "app socket"))
        } catch {
          /* gone since the snapshot, or not expressible in a profile: not granted */
        }
      }
    }
    return { loopbackPorts: [...ports].sort((a, b) => a - b), unixSockets: [...sockets].sort() }
  }
}

function realSocketPath(path: string): string {
  if (!lstatSync(path).isSocket()) throw new Error("not a socket")
  return join(realpathSync.native(dirname(path)), basename(path))
}
