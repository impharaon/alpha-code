import { createManagedMcpConvergence, managedMcpNamesOf } from "./package-mcp-activation"
import { installedPackages } from "./packages-store/queries"
import { codepuppyGlobalRoot } from "./engine-config-truth"
import { codepuppyUserWorkspaceDir } from "./codepuppy-user-workspace"
import { credentialsPublished } from "./sidecar-credentials"
import { createServer } from "node:net"
import { randomUUID } from "node:crypto"
import type { EngineConnection } from "./engine-authorization"
import { spawnLocalServer, type SidecarListener, type SpawnLocalServerOptions } from "./server"

/** One on-demand OS engine. Its failure never selects or restarts the interactive instance. */
export function createAutomationEngine(deps: {
  options(): Omit<SpawnLocalServerOptions, "purpose" | "generation" | "onExit">
  preflight(): Promise<boolean>
  publish(connection: EngineConnection | undefined): void
}) {
  let generation = 0
  let connection: EngineConnection | undefined
  let listener: SidecarListener | undefined
  let starting: Promise<EngineConnection> | undefined
  let closed = false
  const convergence = new Map<string, ReturnType<typeof createManagedMcpConvergence>>()
  const ensure = (): Promise<EngineConnection> => {
      if (closed) return Promise.reject(Error("runtime-unavailable"))
      if (connection) return Promise.resolve(connection)
      if (starting) return starting
      const current = ++generation
      starting = (async () => {
        if (!await deps.preflight()) throw Error("runtime-unavailable")
        const port = await new Promise<number>((resolve, reject) => {
          const socket = createServer()
          socket.once("error", reject)
          socket.listen(0, "127.0.0.1", () => {
            const address = socket.address()
            if (!address || typeof address === "string") { socket.close(); reject(Error("runtime-unavailable")); return }
            socket.close(error => error ? reject(error) : resolve(address.port))
          })
        })
        const password = randomUUID()
        const spawned = await spawnLocalServer("127.0.0.1", port, password, { ...deps.options(), purpose: "automation", generation: current, onExit() {
          if (current !== generation) return
          listener = undefined
          connection = undefined
          starting = undefined
          convergence.clear()
          deps.publish(undefined)
        } })
        if (closed || current !== generation) { await spawned.listener.stop(); throw Error("runtime-unavailable") }
        listener = spawned.listener
        await spawned.health.wait.catch(async error => { await spawned.listener.stop(); throw error })
        if (!listener) throw Error("runtime-unavailable")
        connection = { url: `http://127.0.0.1:${port}`, username: "opencode", password }
        deps.publish(connection)
        return connection
      })().catch(() => { if (current === generation) starting = undefined; throw Error("runtime-unavailable") })
      return starting
  }
  return {
    async connection(directory = codepuppyUserWorkspaceDir()): Promise<EngineConnection> {
      const ready = await ensure()
      const run = convergence.get(directory) ?? createManagedMcpConvergence({ purpose: "automation", root: codepuppyGlobalRoot, awaitServer: async () => ready, directory: () => directory, userDataPath: () => deps.options().userDataPath, credentialsPublished })
      convergence.set(directory, run)
      await run(installedPackages().flatMap(pkg => managedMcpNamesOf(codepuppyGlobalRoot(), pkg.manifest.id)))
      return ready
    },
    async stop() {
      closed = true
      await listener?.stop()
      listener = undefined
      connection = undefined
      deps.publish(undefined)
    },
  }
}
