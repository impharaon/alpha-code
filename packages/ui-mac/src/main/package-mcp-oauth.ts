import type { EngineConnection } from "../../../ext/host/main/engine-authorization"
import { engineClient, type EngineClient } from "./engine-client"
import {
  evaluatePackageMcpOauthStatusV1,
  type PackageMcpOauthEngineStatusV1,
  type PackageMcpOauthEvaluationV1,
  type PackageMcpOauthPrerequisiteItemV1,
} from "../shared/package-mcp-oauth"
import { connectorAuthFailureOf, type ConnectorAuthFailure, type PackageScopeKey } from "../../../ext/host/shared/extension-status-projection"

/**
 * Main's only MCP OAuth duty on OpenCode 2 is the admission readiness probe. Sign-in itself is the
 * engine's integration OAuth (`/api/integration/:id/connect/oauth`): the engine runs discovery,
 * DCR, PKCE, its own loopback callback listener and the token store; the renderer's adapter drives
 * it and main only opens the browser and adds the engine password (design 1662 "MCP OAuth on
 * OpenCode 2", decision 3). There is no main-side attempt, listener or callback any more.
 */
export type PackageMcpOauthEngineV1 = {
  read(name: string): Promise<
    | { ok: true; status: PackageMcpOauthEngineStatusV1 | "pending"; authenticated: boolean; integrationID?: string }
    | { ok: false; reason: string }
  >
  /** #1994 D-1:main 自己读一次授权尝试的状态(renderer 只交尝试身份)。 */
  attempt?(integrationID: string, attemptID: string): Promise<{ ok: true; status: { status: string; message?: string } } | { ok: false; reason: string }>
  /**
   * #1994 D-2「重置授权配置」:先结束进行中的尝试(`integration.oauth.cancel`),再只删除**该集成**的 OAuth 凭据行
   * (旧 DCR 客户端随之丢弃,下一次授权重新注册)。其他服务的凭据不动。
   */
  resetClient?(name: string, attemptID?: string): Promise<{ ok: true } | { ok: false; reason: string }>
  /** #1994:「取消」只结束进行中的那一次授权尝试(`integration.oauth.cancel`);已存的凭据一行不动。 */
  cancelAttempt?(name: string, attemptID: string): Promise<{ ok: true } | { ok: false; reason: string }>
  /**
   * `PUT /api/experimental/mcp/:server { config }`, then `GET /api/mcp` until this server is no
   * longer `pending`. Runtime state only, nothing durable (same meaning as v1's `POST /mcp`).
   */
  add(
    name: string,
    config: { type: "remote"; url: string },
  ): Promise<{ ok: true; status: PackageMcpOauthEngineStatusV1 } | { ok: false; reason: string }>
}

/** Same value as the engine's MCP startup timeout (`packages/core/src/mcp/client.ts:35`). */
const ADD_SETTLE_MS = 30_000
const ADD_POLL_MS = 200

/**
 * Answer, for one signed prerequisite, whether the engine is ready **right now**. Deliberately not
 * a main-owned record: the durable truth is the engine's credential store, and asking it each time
 * is what makes token↔server binding fail closed — the probe's URL comes from the re-validated
 * signed envelope, and the engine binds credentials to name + URL, so a credential granted for any
 * other URL leaves this server at `needs_auth`.
 */
export async function probePackageMcpOauthPrerequisiteV1(
  engine: PackageMcpOauthEngineV1,
  item: PackageMcpOauthPrerequisiteItemV1,
): Promise<PackageMcpOauthEvaluationV1> {
  const added = await engine.add(item.serviceId, { type: "remote", url: item.serverUrl })
  if (!added.ok) return { state: "blocked", reasonCode: "mcp-oauth-engine-unavailable" }
  return evaluatePackageMcpOauthStatusV1(added.status)
}

/**
 * #2000: every question goes to a folder the engine already has open. A request without a folder makes the engine open its
 * internal scratch folder — a whole Location with its connectors — just to answer it; with none open there is nothing to
 * ask. A folder where the package does not apply still lists the name as a neutralised placeholder (no integration), so
 * the folder whose listing carries the integration answers; the placeholder only answers when no open folder owns it.
 */
async function openFolders(client: EngineClient) {
  return (await client.debug.location.list()).map((location) => ({ directory: location.directory }))
}

async function serverAt(client: EngineClient, name: string) {
  const listed = []
  for (const location of await openFolders(client)) {
    const server = (await client.mcp.list({ location })).data.find((entry) => entry.name === name)
    if (server?.integrationID) return { location, server }
    if (server) listed.push({ location, server })
  }
  return listed[0]
}

/** A sign-in attempt lives in the folder that started it; only that folder can answer for it. */
async function attemptAt(client: EngineClient, integrationID: string, attemptID: string) {
  for (const location of await openFolders(client)) {
    const status = await client.integration.oauth.status({ integrationID, attemptID, location }).then((response) => response.data, () => undefined)
    if (status) return { location, status }
  }
}

/** The production engine seam: OpenCode 2 routes through `engineClient` (password stays in main, I8). */
export function createPackageMcpOauthEngineV1(
  awaitServer: () => Promise<EngineConnection>,
  fetchImpl: typeof fetch = fetch,
): PackageMcpOauthEngineV1 {
  return {
    read: async (name) => {
      try {
        const client = engineClient(await awaitServer(), fetchImpl)
        const found = await serverAt(client, name)
        if (!found) return { ok: false, reason: "engine lists no status for the service" }
        const { server, location } = found
        const integration = server.integrationID ? (await client.integration.get({ integrationID: server.integrationID, location })).data : undefined
        return {
          ok: true,
          status: server.status.status,
          authenticated: integration?.connections.some((connection) => connection.type === "credential" && connection.method === "oauth" && !connection.status) ?? false,
          ...(server.integrationID ? { integrationID: server.integrationID } : {}),
        }
      } catch {
        return { ok: false, reason: "connector account status is unavailable" }
      }
    },
    attempt: async (integrationID, attemptID) => {
      try {
        const client = engineClient(await awaitServer(), fetchImpl)
        const status = (await attemptAt(client, integrationID, attemptID))?.status
        if (!status) return { ok: false, reason: "authorization attempt status is unavailable" }
        return { ok: true, status: { status: status.status, ...("message" in status && typeof status.message === "string" ? { message: status.message } : {}) } }
      } catch {
        return { ok: false, reason: "authorization attempt status is unavailable" }
      }
    },
    resetClient: async (name, attemptID) => {
      try {
        const client = engineClient(await awaitServer(), fetchImpl)
        const found = await serverAt(client, name)
        const integrationID = found?.server.integrationID
        if (!found || !integrationID) return { ok: false, reason: "engine lists no integration for the service" }
        const attempt = attemptID ? await attemptAt(client, integrationID, attemptID) : undefined
        if (attempt) await client.integration.oauth.cancel({ integrationID, attemptID: attemptID!, location: attempt.location }).catch(() => undefined)
        const integration = (await client.integration.get({ integrationID, location: found.location })).data
        for (const connection of integration.connections)
          if (connection.type === "credential" && connection.method === "oauth") await client.credential.remove({ credentialID: connection.id })
        return { ok: true }
      } catch (cause) {
        return { ok: false, reason: cause instanceof Error ? cause.message : String(cause) }
      }
    },
    cancelAttempt: async (name, attemptID) => {
      try {
        const client = engineClient(await awaitServer(), fetchImpl)
        const integrationID = (await serverAt(client, name))?.server.integrationID
        if (!integrationID) return { ok: false, reason: "engine lists no integration for the service" }
        const attempt = await attemptAt(client, integrationID, attemptID)
        if (!attempt) return { ok: false, reason: "no open folder holds the authorization attempt" }
        await client.integration.oauth.cancel({ integrationID, attemptID, location: attempt.location })
        return { ok: true }
      } catch (cause) {
        return { ok: false, reason: cause instanceof Error ? cause.message : String(cause) }
      }
    },
    add: async (name, config) => {
      try {
        const client = engineClient(await awaitServer(), fetchImpl)
        await client.experimental.mcp.add({ server: name, config })
        const deadline = Date.now() + ADD_SETTLE_MS
        for (;;) {
          const listed = await client.mcp.list()
          const status = Array.isArray(listed?.data)
            ? listed.data.find((server) => server.name === name)?.status.status
            : undefined
          if (status === undefined) return { ok: false, reason: "engine lists no status for the service" }
          if (status !== "pending") return { ok: true, status }
          if (Date.now() >= deadline)
            return { ok: false, reason: `engine still connecting the service after ${ADD_SETTLE_MS} ms` }
          await new Promise((resolve) => setTimeout(resolve, ADD_POLL_MS))
        }
      } catch (cause) {
        return { ok: false, reason: cause instanceof Error ? cause.message : String(cause) }
      }
    },
  }
}

// ── #1994 D-1:main 侧的授权尝试跟踪 ─────────────────────────────────────────────────────────────────
// renderer 发起授权后只把尝试身份交给 main;main 自己读引擎的尝试状态直到终态,失败原因按连接器记下来,
// 由 projection 读取(四处同源)。成功、取消跟踪、重置都清掉记下的失败。

export type OAuthAttemptIdentity = PackageScopeKey & { componentId: string; serviceName: string; integrationID: string; attemptID: string }

export type OAuthAttemptTracker = {
  track(identity: OAuthAttemptIdentity): void
  failure(key: PackageScopeKey, componentId: string): ConnectorAuthFailure | undefined
  lastAttempt(key: PackageScopeKey, componentId: string): OAuthAttemptIdentity | undefined
  clear(key: PackageScopeKey, componentId: string): void
  /** #1994 R1 #13:尝试建出来之前就被拒(只认客户端配置类的码);没有尝试身份可读,由授权框报上来。 */
  record(key: PackageScopeKey, componentId: string, failure: ConnectorAuthFailure): void
}

const OAUTH_ATTEMPT_POLL_MS = 1_000
/** 与引擎的授权尝试期限同量级;到点仍 pending 就不再读(引擎自己会把它判成 expired)。 */
const OAUTH_ATTEMPT_MAX_POLLS = 15 * 60

export function createOAuthAttemptTracker(
  engine: Pick<PackageMcpOauthEngineV1, "attempt">,
  onChange: () => void,
  sleep: (ms: number) => Promise<void> = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
): OAuthAttemptTracker {
  const slot = (key: PackageScopeKey, componentId: string) => JSON.stringify([key.packageId, key.scopeKey, componentId])
  const attempts = new Map<string, OAuthAttemptIdentity>()
  const failures = new Map<string, ConnectorAuthFailure>()
  const follow = async (id: string, identity: OAuthAttemptIdentity) => {
    for (let poll = 0; poll < OAUTH_ATTEMPT_MAX_POLLS; poll++) {
      if (attempts.get(id) !== identity) return
      const read = await engine.attempt?.(identity.integrationID, identity.attemptID)
      if (attempts.get(id) !== identity) return
      if (read?.ok && read.status.status !== "pending") {
        const failure = connectorAuthFailureOf(read.status)
        if (failure) failures.set(id, failure)
        else failures.delete(id)
        onChange()
        return
      }
      await sleep(OAUTH_ATTEMPT_POLL_MS)
    }
  }
  return {
    track: (identity) => {
      const id = slot(identity, identity.componentId)
      attempts.set(id, identity)
      if (failures.delete(id)) onChange()
      void follow(id, identity)
    },
    failure: (key, componentId) => failures.get(slot(key, componentId)),
    lastAttempt: (key, componentId) => attempts.get(slot(key, componentId)),
    clear: (key, componentId) => {
      const id = slot(key, componentId)
      attempts.delete(id)
      if (failures.delete(id)) onChange()
    },
    record: (key, componentId, failure) => {
      const id = slot(key, componentId)
      attempts.delete(id)
      failures.set(id, failure)
      onChange()
    },
  }
}

/**
 * #1994「取消」(安装后的密钥 / 授权框、「切换账户」中途取消):只结束这个连接器进行中的授权尝试并清掉跟踪。
 * 不删任何凭据 —— 删凭据只有显式的「重置授权配置」(`resetClient`)会做,取消「切换账户」不能把已登录的账户登出。
 */
export async function cancelOAuthPrerequisite(
  engine: Pick<PackageMcpOauthEngineV1, "cancelAttempt">,
  tracker: Pick<OAuthAttemptTracker, "lastAttempt" | "clear">,
  key: PackageScopeKey,
  componentId: string,
): Promise<void> {
  const attempt = tracker.lastAttempt(key, componentId)
  if (!attempt) return
  await engine.cancelAttempt?.(attempt.serviceName, attempt.attemptID).catch(() => undefined)
  tracker.clear(key, componentId)
}
