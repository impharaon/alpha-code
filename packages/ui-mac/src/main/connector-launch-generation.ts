import { readFileSync } from "node:fs"
import { isLaunchSnapshot, type AppEndpointsV1, type ConnectorAppRef, type ConnectorLaunchMainMessage, type ContainerStartV1, type ContainerStartedV1, type CuaHostGrantV1, type LaunchIdentity } from "../../../util/src/codepuppy-connector-launch"
import { connectorSecretNeed } from "./connector-secret-needs"
import { beginConnectorEgressAttempt, endConnectorEgressAttempt } from "./connector-egress-attribution"
import type { PinnedFiles } from "../../../util/src/codepuppy-pinned-files"
import { createConnectorLaunchMainBridge } from "./connector-launch-host"
import type { createConnectorLaunchState } from "./connector-launch-state"
import { createLauncherAssetAuthority, hostLauncherPlatform, readLauncherBundle } from "./connector-launchers"
import type { DesktopResources } from "../shared/desktop-resources"
import { connectorRuntimeDependencyReader, hostProgramEnvironment, installedConnectorDeclaration } from "./connector-runtime-dependencies"

/**
 * This generation's launcher authority (design §4.3): the descriptor consumes #1759's location binding for this fork and
 * never computes a package-manager path. A packaged app always ships the bundle; a dev tree without the launcher prebuild
 * gets no descriptor, so its package runners keep their declared commands.
 * #1882 R-04: reads only this generation's resolved resources. Source-only resources carry no generated descriptor, so it never
 * probes native/*\/build; a missing Office declaration publishes an empty declaration table instead of reading a missing tools.json.
 * #1891: the fence runs this Node launcher for every sandboxed Node child, so the authority is handed out only after resolveAssets
 * verified every bundled byte (and expanded archives); required resources refuse the fork, a dev tree runs without launchers.
 */
export async function forkLauncherAuthority(input: {
  userData: string
  resources: DesktopResources
  /** packaged / explicit fixture: a missing or unreadable bundle or declaration is a failure, not the dev "not built" line. */
  required: boolean
  pins: PinnedFiles
  /** The location binding #1759's planner returned for this fork (its R2 cache projection); the fence code decides it. */
  packageManagerEnv: Readonly<Record<string, string>>
  /** Main's own state directory (`mainStateHome`), the connectors' XDG_STATE_HOME (ruling S1). */
  stateHome: string
  log: (line: string) => void
}) {
  const platform = hostLauncherPlatform()
  if (!platform) return undefined
  const bundleDirectory = input.resources.generatedAssets?.connectorLaunchers
  if (!bundleDirectory) {
    input.log("connector launchers: this generation reads tracked sources only; package runners keep their declared commands")
    return undefined
  }
  const bundle = readBundle(bundleDirectory, platform, input.required)
  if (!bundle) {
    input.log(`connector launchers are not built in this dev tree (${bundleDirectory}); package runners keep their declared commands`)
    return undefined
  }
  const authority = createLauncherAssetAuthority({
    bundleDirectory, userData: input.userData, platform, bundle, pins: input.pins, packageManagerEnv: input.packageManagerEnv, stateHome: input.stateHome,
    declarations: readOfficeDeclarations(input.resources.officeMcpManifest, input.required, input.log),
  })
  try {
    await authority.resolveAssets()
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error)
    if (input.required) throw new Error(`bundled connector launchers failed verification: ${detail}`)
    input.log(`connector launchers failed verification in this dev tree (${detail}); package runners keep their declared commands`)
    return undefined
  }
  return authority
}

type OfficeDeclarations = Parameters<typeof createLauncherAssetAuthority>[0]["declarations"]
function readOfficeDeclarations(manifest: string | undefined, required: boolean, log: (line: string) => void): OfficeDeclarations {
  try {
    if (!manifest) throw new Error("no generated Office declaration for this generation")
    return (JSON.parse(readFileSync(manifest, "utf8")) as { formats: OfficeDeclarations }).formats
  } catch (error) {
    if (required) throw error
    log(`connector launchers: no Office/Video declarations this generation (${error instanceof Error ? error.message : String(error)})`)
    return {}
  }
}

/** Main's end of §4.7 for one generation, bound to the launcher authority, the current projection and the installed declarations. */
export function openConnectorLaunchMain(input: {
  sidecarGeneration: string
  authority: NonNullable<Awaited<ReturnType<typeof forkLauncherAuthority>>>
  launches: Pick<ReturnType<typeof createConnectorLaunchState>, "changed">
  /** The policy proxy port of this generation; undefined where no proxy runs (no attribution, the inherited environment). */
  proxyPort: number | undefined
  /** Main's package/secret facts for a server (connectorSecretNeed); they refine only an unclassified failure. */
  secretNeed?: (server: string) => { fields: string[]; packageId?: string } | undefined
  /** DESIGN-connector-local-reach §4.4: an app's open endpoints now (app-endpoints.ts). */
  appEndpoints?: (app: ConnectorAppRef) => Promise<AppEndpointsV1>
  /** §4.4 C11: main's container owner (container-connectors.ts). */
  containers?: {
    startContainer(identity: LaunchIdentity, start: ContainerStartV1, proxyEnvironment: Record<string, string>): Promise<{ started: ContainerStartedV1; port: unknown }>
    release(identity: LaunchIdentity): void
  }
  /** DESIGN-computer-use §4.2: the computer-use host's grant for one bridge launch (cua-daemon-host.ts). */
  cuaHostGrant?: (identity: LaunchIdentity) => CuaHostGrantV1 & { revoke(): void }
  post: (message: ConnectorLaunchMainMessage, transfer?: unknown[]) => void
}) {
  const attributed = new Map<string, LaunchIdentity>()
  /** The proxy variables each attempt's attribution began with; a container's relay points them at the same proxy and mark. */
  const proxies = new Map<string, Record<string, string>>()
  const key = (identity: LaunchIdentity) => JSON.stringify([identity.directory, identity.server, identity.attempt])
  const bridge: ReturnType<typeof createConnectorLaunchMainBridge> = createConnectorLaunchMainBridge({
    sidecarGeneration: input.sidecarGeneration,
    runtimeRoot: input.authority.environment.runtimeRoot,
    changed: (value) => input.launches.changed(withSecretNeed(value, input.secretNeed ?? connectorSecretNeed)),
    resolveAssets: () => input.authority.resolveAssets(),
    runtimeDependencies: connectorRuntimeDependencyReader({
      installed: async (identity) =>
        installedConnectorDeclaration({ identity }),
      environment: hostProgramEnvironment,
    }),
    beginEgress: async (identity) => {
      if (input.proxyPort === undefined) return { proxyEnvironment: {} }
      attributed.set(key(identity), identity)
      const begun = beginConnectorEgressAttempt({ identity, proxyPort: input.proxyPort, report: (evidence) => bridge.evidence(evidence) })
      proxies.set(key(identity), begun.proxyEnvironment)
      return begun
    },
    endEgress: (identity) => {
      attributed.delete(key(identity))
      proxies.delete(key(identity))
      endConnectorEgressAttempt(identity)
    },
    ...(input.appEndpoints ? { appEndpoints: (_identity: LaunchIdentity, app: ConnectorAppRef) => input.appEndpoints!(app) } : {}),
    ...(input.containers
      ? {
          containerStart: (identity: LaunchIdentity, start: ContainerStartV1) => input.containers!.startContainer(identity, start, proxies.get(key(identity)) ?? {}),
          containerRelease: (identity: LaunchIdentity) => input.containers!.release(identity),
        }
      : {}),
    ...(input.cuaHostGrant ? { cuaHostGrant: input.cuaHostGrant } : {}),
    post: input.post,
  })
  return {
    ...bridge,
    // A stopped generation's marks stop attributing at once; a late CONNECT from its processes is no one's evidence.
    dispose() {
      for (const identity of attributed.values()) {
        endConnectorEgressAttempt(identity)
        input.containers?.release(identity)
      }
      attributed.clear()
      proxies.clear()
      bridge.dispose()
    },
  }
}

/** §4.5: main's authorization facts may name a missing key, but never overwrite a concrete download/egress/dependency fact. */
function withSecretNeed(value: unknown, need: (server: string) => { fields: string[]; packageId?: string } | undefined) {
  if (!isLaunchSnapshot(value) || value.state.phase !== "failed" || value.state.failure.kind !== "unknown") return value
  const secret = need(value.identity.server)
  return secret ? { ...value, state: { ...value.state, failure: { kind: "secret" as const, ...secret } } } : value
}

function readBundle(directory: string, platform: NonNullable<ReturnType<typeof hostLauncherPlatform>>, required: boolean) {
  try {
    return readLauncherBundle(directory, platform)
  } catch (error) {
    if (required) throw new Error(`bundled connector launchers are unreadable: ${error instanceof Error ? error.message : String(error)}`)
    return undefined
  }
}
