// DESIGN-connector-local-reach §4.4 C11: the one caller of the Docker Engine API, the one place a container image's digest is
// pinned, and the owner of every Docker resource a connector attempt creates. No docker CLI runs, nothing under ~/.docker
// and no DOCKER_HOST is read: main talks to a fixed socket candidate the fence cannot write. A connector container runs to a
// fixed spec built here from the installed entry (pinned image, its arguments as Cmd, its variables as Env, no mounts, no
// privileges, no published ports) on this attempt's internal network, reaching the internet only through a per-attempt relay
// to the policy proxy. Every resource carries labels; release, stop and quit force-remove by label.
import type { DockerStateV1 } from "../../../ext/host/shared/plugin-source-wire"
import { execFile } from "node:child_process"
import { createHash, randomUUID } from "node:crypto"
import { lstatSync, readlinkSync, realpathSync } from "node:fs"
import http from "node:http"
import net from "node:net"
import { homedir } from "node:os"
import { basename, dirname, join, resolve } from "node:path"
import type { Duplex } from "node:stream"
import { parseImageReference } from "@codepuppy/kernel"
import { isConnectorLaunchFailure, type ConnectorLaunchFailure, type ContainerStartV1, type ContainerStartedV1, type LaunchIdentity } from "../../../util/src/codepuppy-connector-launch"

export const RELAY_IMAGE = "docker.io/library/alpine:3.23@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2"
export const RELAY_PORT = 3128
export const RELAY_ALIAS = "codepuppy-relay"
export const CONTAINER_LABELS = { owner: "codepuppy.connector.owner", attempt: "codepuppy.connector.attempt", role: "codepuppy.connector.role" } as const
export const DOCKER_API = "/v1.44"
/** Docker Desktop's bundle identifier: tells "installed but not running" apart, and opens it. */
export const DOCKER_APP_ID = "com.docker.docker"
export const dockerSocketCandidates = (home = homedir()) => ["/var/run/docker.sock", join(home, ".docker", "run", "docker.sock")]
const PROXY_KEYS = new Set(["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"])
// Robustness bounds (bad input must not hang or exhaust main; no real sample comes near them). Message and stderr bounds are
// stdio.ts's.
const MAX_LINE_BYTES = 16 * 1024 * 1024
const STDERR_TAIL = 1_000
const PING_MS = 2_000
const OPEN_POLL_MS = 1_000
const OPEN_WAIT_MS = 120_000
const QUIT_MS = 5_000
const MANIFEST_ACCEPT = [
  "application/vnd.oci.image.index.v1+json",
  "application/vnd.docker.distribution.manifest.list.v2+json",
  "application/vnd.oci.image.manifest.v1+json",
  "application/vnd.docker.distribution.manifest.v2+json",
].join(", ")

export type { DockerStateV1 }
export type PinErrorCode = "image-not-found" | "image-needs-login" | "registry-unreachable" | "digest-mismatch"
export type PinError = Error & { code: PinErrorCode }
const pinError = (code: PinErrorCode, detail: string = code): PinError => Object.assign(new Error(detail), { code })
export const isPinError = (error: unknown): error is PinError =>
  error instanceof Error && ["image-not-found", "image-needs-login", "registry-unreachable", "digest-mismatch"].includes((error as { code?: unknown }).code as string)

/** Main's end of a container's channel (Electron MessagePortMain, adapted); the other end crosses to the sidecar. */
export type LocalChannelPort = { post(value: unknown): void; onMessage(listener: (value: unknown) => void): void; onClose(listener: () => void): void; close(): void }

export type ContainerConnectorsDeps = {
  /** Whether this generation's fence can write a path; a candidate socket (or a Docker.app) it can write is never used. */
  fenceWritable: (path: string) => boolean
  /** Installed copies of an app by bundle identifier (app-bundles.ts). */
  installedApps: (bundleId: string, names: readonly string[]) => Promise<string[]>
  /** A new message channel: `local` stays in main, `remote` is transferred to the sidecar. */
  channel: () => { local: LocalChannelPort; remote: unknown }
  /** This main's identity for the owner label (pid and kernel birth). */
  owner: { pid: number; birth: string }
  /**
   * A live process's kernel birth, for the leftover sweep; undefined when the process is gone. Absent when this main cannot
   * read process identity: a live owner cannot be told from a reused pid then, so nothing is swept.
   */
  processBirth?: (pid: number) => string | undefined
  /** A fetch whose connections go only to the admitted hosts through a dedicated policy-proxy listener (§4.2 pinImage). */
  openPinFetch: (admits: (host: string, port: number) => boolean) => Promise<{ fetch: typeof fetch; close(): Promise<void> }>
  home?: string
  /** The fixed socket candidates (dockerSocketCandidates); tests point them at a fake engine. */
  sockets?: readonly string[]
  openDocker?: () => Promise<void>
  log?: (line: string) => void
  timing?: { pollMs: number; waitMs: number; pingMs: number; quitMs: number }
  sleep?: (ms: number) => Promise<void>
}

type Engine = (method: string, path: string, body?: unknown, timeoutMs?: number) => Promise<{ status: number; body: Buffer }>
function engineAt(socketPath: string): Engine {
  return (method, path, body, timeoutMs) =>
    new Promise((resolve, reject) => {
      const payload = body === undefined ? undefined : Buffer.from(JSON.stringify(body))
      const request = http.request({ socketPath, method, path: DOCKER_API + path, headers: { Host: "docker", ...(payload ? { "Content-Type": "application/json", "Content-Length": payload.length } : {}) } }, (response) => {
        const chunks: Buffer[] = []
        response.on("data", (chunk: Buffer) => chunks.push(chunk))
        response.on("end", () => resolve({ status: response.statusCode ?? 0, body: Buffer.concat(chunks) }))
        response.on("error", reject)
      })
      request.on("error", reject)
      if (timeoutMs) request.setTimeout(timeoutMs, () => request.destroy(new Error("Docker did not answer in time")))
      request.end(payload)
    })
}
const engineError = (what: string, answer: { status: number; body: Buffer }) => {
  let message = answer.body.toString("utf8").slice(0, 300)
  try { message = String((JSON.parse(message) as { message?: unknown }).message ?? message) } catch { /* not JSON */ }
  return new Error(`${what}: ${answer.status} ${message}`)
}

/** A socket path resolved through links (the final one included) to the socket itself; undefined when it is not one. */
function resolvedSocket(path: string): string | undefined {
  let current = path
  try {
    for (let hop = 0; hop < 8; hop++) {
      const stat = lstatSync(current)
      if (stat.isSocket()) return join(realpathSync.native(dirname(current)), basename(current))
      if (!stat.isSymbolicLink()) return undefined
      current = resolve(dirname(current), readlinkSync(current))
    }
  } catch { /* missing or unreadable */ }
  return undefined
}

/** The pinned image as the Engine API names it: repository and digest (a tag beside a digest selects nothing). */
function engineReference(image: string): { name: string; fromImage: string; digest: string } {
  const parsed = parseImageReference(image)
  if (!parsed?.digest) throw new Error("container image is not pinned")
  const fromImage = `${parsed.registry}/${parsed.repository}`
  return { name: `${fromImage}@${parsed.digest}`, fromImage, digest: parsed.digest }
}

/** The policy-proxy listener a pin opens (network-egress-proxy `startEgressPolicyProxy` with `declared`). */
export type PinProxy = { host: string; port: number; close(): Promise<void> }
/**
 * §4.2 (production `openPinFetch`): a dedicated policy-proxy listener admitting only `admits`, and a throwaway Electron session
 * proxied to it; closing drops both. Every request of the pin — the manifest, the token realm — is that session's own fetch,
 * so each goes to the listener (loopback too: `<-loopback>` lifts Chromium's implicit bypass), where BR-05 refuses loopback and
 * private addresses. A redirect is an error (Codex round 1, 1: the default session's `net.fetch` went around the listener).
 */
export function electronPinFetch(electron: Pick<typeof import("electron"), "session">, startProxy: (admits: (host: string, port: number) => boolean) => Promise<PinProxy>): ContainerConnectorsDeps["openPinFetch"] {
  return async (admits) => {
    const proxy = await startProxy(admits)
    const partition = electron.session.fromPartition(`container-pin-${randomUUID()}`, { cache: false })
    await partition.setProxy({ mode: "fixed_servers", proxyRules: `http://${proxy.host}:${proxy.port}`, proxyBypassRules: "<-loopback>" })
    return {
      fetch: ((input: string | URL | Request, init?: RequestInit) => partition.fetch(input instanceof URL ? input.href : input, { ...init, credentials: "omit" })) as typeof fetch,
      close: async () => {
        await partition.closeAllConnections().catch(() => {})
        await proxy.close()
      },
    }
  }
}

export function createContainerConnectors(deps: ContainerConnectorsDeps) {
  const home = deps.home ?? homedir()
  const candidates = deps.sockets ?? dockerSocketCandidates(home)
  const timing = deps.timing ?? { pollMs: OPEN_POLL_MS, waitMs: OPEN_WAIT_MS, pingMs: PING_MS, quitMs: QUIT_MS }
  const sleep = deps.sleep ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)))
  const log = deps.log ?? (() => {})
  const openDocker = deps.openDocker ?? (() => new Promise<void>((resolve, reject) => execFile("/usr/bin/open", ["-g", "-b", DOCKER_APP_ID], { timeout: 10_000 }, (error) => (error ? reject(error) : resolve()))))
  const ownerLabel = `${deps.owner.pid}.${deps.owner.birth}`
  /** One open-and-wait per main; concurrent starts share it. */
  let opening: Promise<string> | undefined
  const attempts = new Map<string, string>()
  const releases = new Map<string, Promise<void>>()
  /** Attempts whose creation is in flight; a release marks them and their launch removes what it made once it settles. */
  const launching = new Map<string, { released: boolean }>()
  /** C-7: the leftover sweep runs the first time Docker answers in this run, and counts only once it completed. */
  let swept = false
  let sweeping: Promise<boolean> | undefined
  const identityKey = (identity: LaunchIdentity) => JSON.stringify([identity.directory, identity.server, identity.attempt])

  function socket(): string | undefined {
    for (const candidate of candidates) {
      const real = resolvedSocket(candidate)
      if (real && !deps.fenceWritable(candidate) && !deps.fenceWritable(real)) return real
    }
  }
  async function ping(path: string) {
    try {
      const answer = await engineAt(path)("GET", "/_ping", undefined, timing.pingMs)
      return answer.status === 200 && answer.body.toString("utf8").trim() === "OK"
    } catch {
      return false
    }
  }
  /** Search and start share it: ready, installed but not running, or not installed. Ready Docker gets the leftover sweep. */
  async function dockerState(): Promise<{ state: DockerStateV1; socket?: string }> {
    const answered = await readDockerState()
    if (answered.state === "ready") void sweepAt(answered.socket!)
    return answered
  }
  async function readDockerState(): Promise<{ state: DockerStateV1; socket?: string }> {
    const found = socket()
    if (found && (await ping(found))) return { state: "ready", socket: found }
    const present = found !== undefined || candidates.some((candidate) => { try { lstatSync(candidate); return true } catch { return false } })
    if (present) return { state: "not-running" }
    const apps = await deps.installedApps(DOCKER_APP_ID, ["Docker"]).catch(() => [])
    return { state: apps.some((path) => !deps.fenceWritable(path)) ? "not-running" : "not-installed" }
  }
  /** Ready Docker's socket; installed but not running ⇒ opened in the background and waited for (owner 2026-12-09). */
  async function readySocket(): Promise<string> {
    const now = await dockerState()
    if (now.state === "ready") return now.socket!
    if (now.state === "not-installed") throw { kind: "docker", state: "not-installed" } satisfies ConnectorLaunchFailure
    opening ??= (async () => {
      log("container: opening Docker")
      await openDocker().catch((error: unknown) => log(`container: opening Docker failed: ${error instanceof Error ? error.message : String(error)}`))
      for (let waited = 0; waited < timing.waitMs; waited += timing.pollMs) {
        await sleep(timing.pollMs)
        const state = await dockerState()
        if (state.state === "ready") return state.socket!
      }
      throw { kind: "docker", state: "not-running" } satisfies ConnectorLaunchFailure
    })().finally(() => { opening = undefined })
    return opening
  }

  async function ensureImage(engine: Engine, image: string) {
    const reference = engineReference(image)
    const inspected = await engine("GET", `/images/${encodeURIComponent(reference.name)}/json`)
    if (inspected.status === 200) return reference.name
    if (inspected.status !== 404) throw engineError("image inspect", inspected)
    const pulled = await engine("POST", `/images/create?fromImage=${encodeURIComponent(reference.fromImage)}&tag=${encodeURIComponent(reference.digest)}`)
    const failure = pulled.body.toString("utf8").split("\n").flatMap((line) => {
      try {
        const value = JSON.parse(line) as { error?: unknown; errorDetail?: { message?: unknown } }
        return value.error !== undefined || value.errorDetail !== undefined ? [String(value.errorDetail?.message ?? value.error)] : []
      } catch {
        return []
      }
    })[0]
    if (pulled.status !== 200 || failure !== undefined) throw { kind: "download", detail: `${reference.fromImage}: ${failure ?? pulled.status}` } satisfies ConnectorLaunchFailure
    return reference.name
  }

  const labels = (attempt: string, role: "connector" | "relay") => ({ [CONTAINER_LABELS.owner]: ownerLabel, [CONTAINER_LABELS.attempt]: attempt, [CONTAINER_LABELS.role]: role })
  const labelFilter = (label: string) => encodeURIComponent(JSON.stringify({ label: [label] }))
  async function removeLabelled(engine: Engine, label: string, ordered = true) {
    const listed = await engine("GET", `/containers/json?all=1&filters=${labelFilter(label)}`)
    if (listed.status !== 200) throw engineError("container list", listed)
    const containers = JSON.parse(listed.body.toString("utf8")) as { Id: string; Labels?: Record<string, string> }[]
    const rank = (item: { Labels?: Record<string, string> }) => (ordered && item.Labels?.[CONTAINER_LABELS.role] === "relay" ? 1 : 0)
    for (const container of [...containers].sort((a, b) => rank(a) - rank(b))) await engine("DELETE", `/containers/${container.Id}?force=1&v=1`)
    const networks = await engine("GET", `/networks?filters=${labelFilter(label)}`)
    if (networks.status !== 200) throw engineError("network list", networks)
    for (const network of JSON.parse(networks.body.toString("utf8")) as { Id: string }[]) await engine("DELETE", `/networks/${network.Id}`)
  }
  /** Force-removes one attempt's containers (connector first, then relay) and its network; once per attempt. */
  function releaseAttempt(path: string, attempt: string): Promise<void> {
    const existing = releases.get(attempt)
    if (existing) return existing
    const released = removeLabelled(engineAt(path), `${CONTAINER_LABELS.attempt}=${attempt}`).catch((error: unknown) => log(`container: release ${attempt} failed: ${error instanceof Error ? error.message : String(error)}`))
    releases.set(attempt, released)
    return released
  }

  /** The hijacked attach stream (`Upgrade: tcp`), paused until the proxy listens so no early output is lost. */
  function attach(path: string, id: string): Promise<Duplex> {
    return new Promise((resolve, reject) => {
      const stream = net.connect(path)
      let head = Buffer.alloc(0)
      const fail = (error: Error) => {
        stream.destroy()
        reject(error)
      }
      const onData = (chunk: Buffer) => {
        head = Buffer.concat([head, chunk])
        const end = head.indexOf("\r\n\r\n")
        if (end < 0) return void (head.length > 16_384 && fail(new Error("attach: oversized answer")))
        stream.off("data", onData)
        stream.pause()
        const status = /^HTTP\/1\.[01] (\d{3})/.exec(head.subarray(0, end).toString("latin1"))?.[1]
        if (status !== "101" && status !== "200") return fail(new Error(`attach: ${status ?? "no status"}`))
        const rest = head.subarray(end + 4)
        if (rest.length) stream.unshift(rest)
        resolve(stream)
      }
      stream.on("data", onData)
      stream.on("error", fail)
      stream.write(`POST ${DOCKER_API}/containers/${id}/attach?stream=1&stdin=1&stdout=1&stderr=1 HTTP/1.1\r\nHost: docker\r\nConnection: Upgrade\r\nUpgrade: tcp\r\nContent-Length: 0\r\n\r\n`)
    })
  }

  /** Proxies the attach stream as the channel's JSON-RPC lines; ends with the exit code and stderr tail, then releases. */
  function proxy(path: string, attempt: string, id: string, stream: Duplex, local: LocalChannelPort) {
    let pending = Buffer.alloc(0)
    let line = Buffer.alloc(0)
    let stderr = ""
    let finished = false
    const finish = async (exit?: number) => {
      if (finished) return
      finished = true
      stream.destroy()
      let exitCode = exit
      if (exitCode === undefined) {
        const waited = await engineAt(path)("POST", `/containers/${id}/wait`, undefined, 10_000).catch(() => undefined)
        try { exitCode = waited?.status === 200 ? Number((JSON.parse(waited.body.toString("utf8")) as { StatusCode?: unknown }).StatusCode) : undefined } catch { /* no code */ }
      }
      try { local.post({ end: { ...(Number.isInteger(exitCode) ? { exitCode } : {}), stderrTail: stderr } }) } catch { /* sidecar gone */ }
      local.close()
      await releaseAttempt(path, attempt)
    }
    stream.on("data", (chunk: Buffer) => {
      pending = Buffer.concat([pending, chunk])
      while (pending.length >= 8) {
        const size = pending.readUInt32BE(4)
        if (pending.length < 8 + size) break
        const kind = pending[0]
        const payload = pending.subarray(8, 8 + size)
        pending = pending.subarray(8 + size)
        if (kind === 2) {
          stderr = (stderr + payload.toString("utf8")).slice(-STDERR_TAIL)
          continue
        }
        if (kind !== 1) continue
        line = Buffer.concat([line, payload])
        for (let at = line.indexOf(10); at >= 0; at = line.indexOf(10)) {
          const text = line.subarray(0, at).toString("utf8").replace(/\r$/, "")
          line = line.subarray(at + 1)
          if (text.trim()) local.post({ message: text })
        }
        if (line.length > MAX_LINE_BYTES) return void finish(undefined)
      }
    })
    stream.on("end", () => void finish(undefined))
    stream.on("close", () => void finish(undefined))
    stream.on("error", () => void finish(undefined))
    local.onMessage((value) => {
      const data = value as { message?: unknown; close?: unknown } | undefined
      if (typeof data?.message === "string") stream.write(data.message + "\n")
      else if (data?.close === true) stream.end()
    })
    local.onClose(() => void releaseAttempt(path, attempt))
    stream.resume()
  }

  /**
   * One attempt's container, started to the fixed spec, its channel's remote end returned for the sidecar. A release that
   * arrives while it is being created (Codex round 1, 2) stops it at the next engine answer; the launch then removes everything
   * the attempt made — no cleanup runs while one of its creation requests is still in flight.
   */
  async function startContainer(identity: LaunchIdentity, start: ContainerStartV1, proxyEnvironment: Record<string, string>): Promise<{ started: ContainerStartedV1; port: unknown }> {
    const attempt = randomUUID()
    const launch = { released: false }
    attempts.set(identityKey(identity), attempt)
    launching.set(attempt, launch)
    const live = () => {
      if (launch.released) throw new Error("released while it was being created")
    }
    let path: string | undefined
    try {
      path = await readySocket()
      const engine = engineAt(path)
      const image = await ensureImage(engine, start.image)
      const proxyUrl = proxyEnvironment.HTTPS_PROXY ? new URL(proxyEnvironment.HTTPS_PROXY) : undefined
      const relayImage = proxyUrl ? await ensureImage(engine, RELAY_IMAGE) : undefined
      live()
      const network = `codepuppy-${attempt}`
      const created = await engine("POST", "/networks/create", { Name: network, Internal: true, Labels: labels(attempt, "connector") })
      if (created.status !== 201) throw engineError("network create", created)
      live()
      const relayProxy: string[] = []
      if (proxyUrl && relayImage) {
        const relay = await engine("POST", "/containers/create", {
          Image: relayImage,
          Cmd: ["nc", "-lk", "-p", String(RELAY_PORT), "-e", "nc", "host.docker.internal", proxyUrl.port],
          Labels: labels(attempt, "relay"),
          HostConfig: { Init: true, NetworkMode: "bridge" },
        })
        if (relay.status !== 201) throw engineError("relay create", relay)
        live()
        const relayId = (JSON.parse(relay.body.toString("utf8")) as { Id: string }).Id
        const joined = await engine("POST", `/networks/${network}/connect`, { Container: relayId, EndpointConfig: { Aliases: [RELAY_ALIAS] } })
        if (joined.status !== 200) throw engineError("relay connect", joined)
        live()
        const started = await engine("POST", `/containers/${relayId}/start`)
        if (started.status !== 204) throw engineError("relay start", started)
        live()
        const relayed = new URL(proxyUrl.href)
        relayed.hostname = RELAY_ALIAS
        relayed.port = String(RELAY_PORT)
        const value = relayed.href.replace(/\/$/, "")
        for (const key of PROXY_KEYS) relayProxy.push(`${key}=${value}`)
      }
      const connector = await engine("POST", "/containers/create", {
        Image: image,
        ...(start.args.length ? { Cmd: start.args } : {}),
        Env: [...Object.entries(start.environment).filter(([key]) => !PROXY_KEYS.has(key)).map(([key, value]) => `${key}=${value}`), ...relayProxy],
        AttachStdin: true, AttachStdout: true, AttachStderr: true, OpenStdin: true, StdinOnce: true, Tty: false,
        Labels: labels(attempt, "connector"),
        HostConfig: { Init: true, NetworkMode: network, AutoRemove: false },
      })
      if (connector.status !== 201) throw engineError("container create", connector)
      live()
      const id = (JSON.parse(connector.body.toString("utf8")) as { Id: string }).Id
      const stream = await attach(path, id)
      // Released while attach was unanswered (Codex round 2): never `/start` a cancelled connector.
      if (launch.released) {
        stream.destroy()
        live()
      }
      const begun = await engine("POST", `/containers/${id}/start`).catch((error: unknown) => {
        stream.destroy()
        throw error
      })
      if (begun.status !== 204 || launch.released) {
        stream.destroy()
        live()
        throw engineError("container start", begun)
      }
      launching.delete(attempt)
      const { local, remote } = deps.channel()
      proxy(path, attempt, id, stream, local)
      return { started: { key: `container:${start.image}` }, port: remote }
    } catch (error) {
      launching.delete(attempt)
      // Every creation request of this attempt has settled: this cleanup is final.
      if (path) await releaseAttempt(path, attempt)
      if (isConnectorLaunchFailure(error)) throw error
      throw { kind: "unknown", detail: error instanceof Error ? error.message : String(error) } satisfies ConnectorLaunchFailure
    }
  }

  /** The sidecar released this attempt (stop, failed start, quit of the engine). */
  function release(identity: LaunchIdentity) {
    const attempt = attempts.get(identityKey(identity))
    if (!attempt) return
    attempts.delete(identityKey(identity))
    const launch = launching.get(attempt)
    // Still being created: the launch stops at its next engine answer and removes what it made.
    if (launch) return void (launch.released = true)
    const path = socket()
    if (path) void releaseAttempt(path, attempt)
  }

  /** App quit: every container and network this main created, within the quit bound; leftovers are swept at next start. */
  async function releaseOwned() {
    const path = socket()
    if (!path) return
    await Promise.race([removeLabelled(engineAt(path), `${CONTAINER_LABELS.owner}=${ownerLabel}`).catch(() => {}), sleep(timing.quitMs)])
  }

  /**
   * C-7, once per run: resources whose owner main is gone (its pid ended, or the pid now names another process) are removed.
   * Runs when Docker first answers (at boot, on a search, or once main opened it); a sweep that could not run or did not finish
   * leaves it for the next answer. Returns whether a sweep has completed.
   */
  async function sweep(): Promise<boolean> {
    if (swept) return true
    const path = socket()
    if (!path || !(await ping(path))) return false
    return sweepAt(path)
  }
  function sweepAt(path: string): Promise<boolean> {
    const birth = deps.processBirth
    if (swept || !birth) return Promise.resolve(swept)
    sweeping ??= (async () => {
      const engine = engineAt(path)
      const stale = (owner: string | undefined) => {
        const [pid, born] = (owner ?? "").split(".")
        const number = Number(pid)
        if (!Number.isSafeInteger(number) || number <= 0) return true
        const live = birth(number)
        return live === undefined || live !== born
      }
      const listed = await engine("GET", `/containers/json?all=1&filters=${labelFilter(CONTAINER_LABELS.owner)}`)
      if (listed.status !== 200) throw engineError("container list", listed)
      for (const container of JSON.parse(listed.body.toString("utf8")) as { Id: string; Labels?: Record<string, string> }[])
        if (stale(container.Labels?.[CONTAINER_LABELS.owner])) await engine("DELETE", `/containers/${container.Id}?force=1&v=1`)
      const networks = await engine("GET", `/networks?filters=${labelFilter(CONTAINER_LABELS.owner)}`)
      if (networks.status !== 200) throw engineError("network list", networks)
      for (const network of JSON.parse(networks.body.toString("utf8")) as { Id: string; Labels?: Record<string, string> }[])
        if (stale(network.Labels?.[CONTAINER_LABELS.owner])) await engine("DELETE", `/networks/${network.Id}`)
      swept = true
      return true
    })()
      .catch((error: unknown) => {
        log(`container: leftover sweep failed: ${error instanceof Error ? error.message : String(error)}`)
        return false
      })
      .finally(() => { sweeping = undefined })
    return sweeping
  }

  /**
   * §4.2: the manifest digest of an image reference, read from its registry through a dedicated policy-proxy listener that
   * admits the registry's API host, and its token realm host once the registry names it. Never reads Docker credentials.
   */
  async function pinImage(reference: string): Promise<`sha256:${string}`> {
    const parsed = parseImageReference(reference)
    if (!parsed) throw pinError("image-not-found", "not an image reference")
    if (parsed.digest) return parsed.digest
    const host = parsed.registry === "docker.io" ? "registry-1.docker.io" : parsed.registry
    const admitted = new Set([`${host.replace(/:\d+$/, "")}:${Number(/:(\d+)$/.exec(host)?.[1] ?? 443)}`])
    const opened = await deps.openPinFetch((name, port) => admitted.has(`${name}:${port}`)).catch((error: unknown) => {
      throw pinError("registry-unreachable", error instanceof Error ? error.message : String(error))
    })
    try {
      const url = `https://${host}/v2/${parsed.repository}/manifests/${parsed.tag ?? "latest"}`
      let response = await opened.fetch(url, { headers: { Accept: MANIFEST_ACCEPT }, redirect: "error" })
      if (response.status === 401) {
        const challenge = /^Bearer\s+(.*)$/i.exec(response.headers.get("www-authenticate") ?? "")?.[1]
        const field = (name: string) => new RegExp(`${name}="([^"]*)"`, "i").exec(challenge ?? "")?.[1]
        const realm = field("realm")
        if (!realm || !URL.canParse(realm) || new URL(realm).protocol !== "https:") throw pinError("image-needs-login")
        const tokenUrl = new URL(realm)
        admitted.add(`${tokenUrl.hostname.replace(/^\[|\]$/g, "")}:${Number(tokenUrl.port || 443)}`)
        const service = field("service")
        const scope = field("scope") ?? `repository:${parsed.repository}:pull`
        if (service) tokenUrl.searchParams.set("service", service)
        tokenUrl.searchParams.set("scope", scope)
        const issued = await opened.fetch(tokenUrl.href, { redirect: "error" })
        if (issued.status === 401 || issued.status === 403) throw pinError("image-needs-login")
        if (!issued.ok) throw pinError("registry-unreachable", `token ${issued.status}`)
        const body = (await issued.json()) as { token?: unknown; access_token?: unknown }
        const token = typeof body.token === "string" ? body.token : typeof body.access_token === "string" ? body.access_token : undefined
        if (!token) throw pinError("image-needs-login")
        response = await opened.fetch(url, { headers: { Accept: MANIFEST_ACCEPT, Authorization: `Bearer ${token}` }, redirect: "error" })
      }
      if (response.status === 404) throw pinError("image-not-found")
      if (response.status === 401 || response.status === 403) throw pinError("image-needs-login")
      if (!response.ok) throw pinError("registry-unreachable", `manifest ${response.status}`)
      const digest = `sha256:${createHash("sha256").update(Buffer.from(await response.arrayBuffer())).digest("hex")}` as const
      const stated = response.headers.get("docker-content-digest")
      if (stated && stated !== digest) throw pinError("digest-mismatch")
      return digest
    } catch (error) {
      if (isPinError(error)) throw error
      throw pinError("registry-unreachable", error instanceof Error ? error.message : String(error))
    } finally {
      await opened.close().catch(() => {})
    }
  }

  return { dockerState: async () => (await dockerState()).state, startContainer, release, releaseOwned, sweep, pinImage, ownerLabel }
}
