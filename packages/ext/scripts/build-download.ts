// #1882 R-03(DESIGN desktop-build-and-delivery-tiers §4.3,补 4-①):构建期下载与完整产物缓存的唯一属主。
// Node/Bun 共用,只用 Node 内建;运行期代码不 import 本文件。缓存根只在这里读 CODEPUPPY_BUILD_CACHE_DIR。
//   downloads/sha256/<sha256>         已核验的下载对象(身份 = 摘要,URL/后缀不参与)
//   build/<component>/<fingerprint>/  未签名的完整产物树 + 树记录
import { createHash, randomUUID } from "node:crypto"
import { createReadStream, createWriteStream, constants } from "node:fs"
import { chmod, cp, lstat, mkdir, readFile, readdir, readlink, rename, rm, stat, writeFile } from "node:fs/promises"
import { homedir } from "node:os"
import { dirname, join, relative, sep } from "node:path"
import { Readable } from "node:stream"
import { pipeline } from "node:stream/promises"
import type { DesktopTarget } from "../host/shared/desktop-target.ts"

export interface BuildDownloadPin {
  url: string
  /** 64 位小写 hex,来自受版本控制的可信 pin。 */
  sha256: string
  /** pin 原有时必检;无已知值不伪造。 */
  bytes?: number
  /** npm 原有 SRI 额外校验,不替代 sha256。 */
  integrity?: string
}
export interface BuildDownloadRequest {
  component: string
  pin: BuildDownloadPin
  signal?: AbortSignal
}
export interface BuildDownloadResult {
  path: string
  sha256: string
  bytes: number
  source: "cache" | "network"
}
export type BuildCacheErrorCode =
  | "build-download-invalid-pin"
  | "build-download-integrity"
  | "build-download-network"
  | "build-download-aborted"
  | "build-artifact-input"
  | "build-artifact-build"
  | "build-artifact-integrity"

export class BuildCacheError extends Error {
  constructor(
    readonly code: BuildCacheErrorCode,
    readonly component: string,
    message: string,
    readonly attempt?: number,
    options?: { cause?: unknown },
  ) {
    super(`${code}: ${component}${attempt ? ` (attempt ${attempt})` : ""}: ${message}`, options)
  }
}

/** 首次 + 4 次重试;BR-03 决定的指数退避(原 Office curl 是固定 3 秒)。 */
export const BUILD_RETRY_DELAYS_MS = [3_000, 6_000, 12_000, 24_000] as const
/** 单次网络获取预算,覆盖 body 读取(沿用原 curl --max-time 600)。 */
const BUILD_DOWNLOAD_TIMEOUT_MS = 600_000

export function buildCacheRoot(env: NodeJS.ProcessEnv = process.env) {
  return env.CODEPUPPY_BUILD_CACHE_DIR || join(homedir(), "Library", "Caches", "codepuppy")
}

/** 包管理器(npm/uv/pip)自己的 cache-dir 归入同一缓存根。 */
export function packageManagerCacheDir(manager: "npm" | "uv" | "pip") {
  return join(buildCacheRoot(), "package-managers", manager)
}

/** 日志与错误只带 origin + path,不带查询串或凭据。 */
export function redactUrl(url: string) {
  try {
    const parsed = new URL(url)
    return `${parsed.protocol}//${parsed.host}${parsed.pathname}`
  } catch {
    return "<invalid url>"
  }
}

/** A non-2xx response; the URL in the message is redacted. */
export class BuildDownloadHttpError extends Error {
  constructor(readonly status: number, url: string) {
    super(`HTTP ${status} from ${redactUrl(url)}`)
  }
}

/** 仅传输中断、超时、HTTP 408/429/5xx 可重试;永久 4xx、pin/摘要错误与调用方取消不重试。 */
export function isTransientBuildDownloadError(error: unknown): boolean {
  if (error instanceof BuildCacheError) return false
  if (error instanceof BuildDownloadHttpError) return error.status === 408 || error.status === 429 || error.status >= 500
  if (!(error instanceof Error)) return false
  if (error.name === "TimeoutError") return true
  if (error.name === "AbortError") return false
  const code = (error as NodeJS.ErrnoException).code ?? ((error as { cause?: NodeJS.ErrnoException }).cause?.code)
  if (code && /^(ECONNRESET|ECONNREFUSED|ETIMEDOUT|EPIPE|ENOTFOUND|EAI_AGAIN|ENETUNREACH|EHOSTUNREACH|UND_ERR_.*|ConnectionRefused|ConnectionClosed)$/.test(code)) return true
  // fetch 在连接/读流失败时抛 TypeError(undici "fetch failed"、Bun 的网络错误)。
  return error instanceof TypeError
}

const delay = (ms: number, signal?: AbortSignal) =>
  new Promise<void>((resolve, reject) => {
    if (signal?.aborted) return reject(signal.reason)
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort)
      resolve()
    }, ms)
    const onAbort = () => {
      clearTimeout(timer)
      reject(signal!.reason)
    }
    signal?.addEventListener("abort", onAbort, { once: true })
  })

export async function retryBuildAcquisition<T>(input: {
  component: string
  signal?: AbortSignal
  acquire: () => Promise<T>
  isTransient: (error: unknown) => boolean
  /** 只给测试替换等待;生产用 BUILD_RETRY_DELAYS_MS 的真实等待。 */
  wait?: (ms: number, signal?: AbortSignal) => Promise<void>
}): Promise<T> {
  const wait = input.wait ?? delay
  for (let attempt = 1; ; attempt++) {
    if (input.signal?.aborted) throw new BuildCacheError("build-download-aborted", input.component, "aborted", attempt)
    try {
      return await input.acquire()
    } catch (error) {
      if (error instanceof BuildCacheError) throw error
      if (input.signal?.aborted) throw new BuildCacheError("build-download-aborted", input.component, "aborted", attempt, { cause: error })
      if (!input.isTransient(error) || attempt > BUILD_RETRY_DELAYS_MS.length) throw error
      const ms = BUILD_RETRY_DELAYS_MS[attempt - 1]!
      console.warn(`[build-download] ${input.component}: attempt ${attempt} failed (${error instanceof Error ? error.message : String(error)}); retrying in ${ms / 1000}s`)
      try {
        await wait(ms, input.signal)
      } catch (cause) {
        throw new BuildCacheError("build-download-aborted", input.component, "aborted", attempt, { cause })
      }
    }
  }
}

function assertPin(component: string, pin: BuildDownloadPin) {
  const invalid = (detail: string) => new BuildCacheError("build-download-invalid-pin", component, detail)
  if (!/^[0-9a-f]{64}$/.test(pin.sha256)) throw invalid("sha256 must be 64 lowercase hex characters")
  if (pin.bytes !== undefined && (!Number.isSafeInteger(pin.bytes) || pin.bytes < 0)) throw invalid("bytes must be a non-negative integer")
  if (pin.integrity !== undefined && !/^sha(256|384|512)-[A-Za-z0-9+/]+={0,2}$/.test(pin.integrity)) throw invalid("integrity must be an SRI string")
  let url: URL
  try {
    url = new URL(pin.url)
  } catch {
    throw invalid("url is not absolute")
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") throw invalid(`unsupported url scheme ${url.protocol}`)
}

async function fileFacts(file: string, sri?: string) {
  const sha256 = createHash("sha256")
  const algorithm = sri?.slice(0, sri.indexOf("-"))
  const extra = algorithm ? createHash(algorithm) : undefined
  let bytes = 0
  for await (const block of createReadStream(file) as AsyncIterable<Buffer>) {
    sha256.update(block)
    extra?.update(block)
    bytes += block.length
  }
  return { sha256: sha256.digest("hex"), bytes, integrity: extra ? `${algorithm}-${extra.digest("base64")}` : undefined }
}

function pinMismatch(pin: BuildDownloadPin, facts: Awaited<ReturnType<typeof fileFacts>>) {
  if (facts.sha256 !== pin.sha256) return `sha256 ${facts.sha256} != pinned ${pin.sha256}`
  if (pin.bytes !== undefined && facts.bytes !== pin.bytes) return `bytes ${facts.bytes} != pinned ${pin.bytes}`
  if (pin.integrity !== undefined && facts.integrity !== pin.integrity) return "integrity differs from the pinned SRI"
  return undefined
}

export async function downloadBuildAsset(input: BuildDownloadRequest): Promise<BuildDownloadResult> {
  const { component, pin } = input
  assertPin(component, pin)
  const directory = join(buildCacheRoot(), "downloads", "sha256")
  const file = join(directory, pin.sha256)
  const cached = await stat(file).then((entry) => entry.isFile(), () => false)
  if (cached) {
    const facts = await fileFacts(file, pin.integrity)
    if (!pinMismatch(pin, facts)) return { path: file, sha256: facts.sha256, bytes: facts.bytes, source: "cache" }
    console.warn(`[build-download] ${component}: cached ${pin.sha256.slice(0, 12)}… is corrupt; fetching again`)
    await rm(file, { force: true })
  }
  await mkdir(directory, { recursive: true })
  let attempt = 0
  try {
    return await retryBuildAcquisition({
      component,
      signal: input.signal,
      isTransient: isTransientBuildDownloadError,
      acquire: async () => {
        attempt++
        const pending = join(directory, `.${pin.sha256}.${randomUUID()}.part`)
        try {
          const signals = [AbortSignal.timeout(BUILD_DOWNLOAD_TIMEOUT_MS), ...(input.signal ? [input.signal] : [])]
          const response = await fetch(pin.url, { signal: AbortSignal.any(signals) })
          if (!response.ok || !response.body) throw new BuildDownloadHttpError(response.status, pin.url)
          await pipeline(Readable.fromWeb(response.body as never), createWriteStream(pending, { flags: "wx" }))
          const facts = await fileFacts(pending, pin.integrity)
          const mismatch = pinMismatch(pin, facts)
          if (mismatch) throw new BuildCacheError("build-download-integrity", component, `${redactUrl(pin.url)}: ${mismatch}`, attempt)
          // 同一摘要的并发写者只能发布同一份已核验内容。
          await rename(pending, file)
          return { path: file, sha256: facts.sha256, bytes: facts.bytes, source: "network" as const }
        } finally {
          await rm(pending, { force: true })
        }
      },
    })
  } catch (error) {
    if (error instanceof BuildCacheError) throw error
    if (input.signal?.aborted) throw new BuildCacheError("build-download-aborted", component, "aborted", attempt, { cause: error })
    const detail = error instanceof Error ? error.message.replaceAll(pin.url, redactUrl(pin.url)) : String(error)
    throw new BuildCacheError("build-download-network", component, `${redactUrl(pin.url)}: ${detail}`, attempt, { cause: error })
  }
}

// ---------------------------------------------------------------- 完整产物缓存(补 4-①)

export interface BuildArtifactInput {
  component: "video-runtime" | "connector-launchers"
  target: DesktopTarget
  /** 相对逻辑名;序列化前排序、去重。 */
  inputs: readonly { name: string; sha256: string }[]
  /** 工具二进制 / SDK 的内容身份。 */
  toolchain: readonly { name: string; identity: string }[]
  /** 编译 / 链接 flags,顺序有意义。 */
  options: readonly string[]
}
export interface BuildArtifactResult {
  directory: string
  fingerprint: string
  source: "cache" | "built"
}

export function buildArtifactFingerprint(artifact: BuildArtifactInput): string {
  const fail = (detail: string) => new BuildCacheError("build-artifact-input", artifact.component, detail)
  const inputs = new Map<string, string>()
  for (const entry of artifact.inputs) {
    if (!entry.name || !/^[0-9a-f]{64}$/.test(entry.sha256)) throw fail(`input ${entry.name || "<unnamed>"} has no sha256 identity`)
    const known = inputs.get(entry.name)
    if (known && known !== entry.sha256) throw fail(`input ${entry.name} has two identities`)
    inputs.set(entry.name, entry.sha256)
  }
  for (const tool of artifact.toolchain) if (!tool.name || !tool.identity) throw fail(`toolchain ${tool.name || "<unnamed>"} has no identity`)
  const canonical = JSON.stringify({
    component: artifact.component,
    target: `${artifact.target.platform}-${artifact.target.arch}`,
    inputs: [...inputs].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)),
    toolchain: [...artifact.toolchain].map((tool) => [tool.name, tool.identity]).sort(([a], [b]) => (a! < b! ? -1 : a! > b! ? 1 : 0)),
    options: artifact.options,
  })
  return createHash("sha256").update(canonical).digest("hex")
}

/** 树记录:每个文件的摘要与执行位,树内软链的目标。 */
type TreeRecord = Record<string, { sha256: string; executable: boolean } | { link: string }>

async function recordTree(root: string): Promise<TreeRecord> {
  const record: TreeRecord = {}
  const walk = async (directory: string) => {
    for (const entry of await readdir(directory, { withFileTypes: true })) {
      const file = join(directory, entry.name)
      const name = relative(root, file).split(sep).join("/")
      if (entry.isSymbolicLink()) record[name] = { link: await readlink(file) }
      else if (entry.isDirectory()) await walk(file)
      else if (entry.isFile()) {
        const facts = await fileFacts(file)
        record[name] = { sha256: facts.sha256, executable: ((await stat(file)).mode & 0o111) !== 0 }
      } else throw new Error(`unsupported file type in build artifact: ${name}`)
    }
  }
  await walk(root)
  return Object.fromEntries(Object.entries(record).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
}

async function cachedTreeIntact(entry: string) {
  const expected = await readFile(join(entry, "tree.json"), "utf8").then((text) => JSON.parse(text) as TreeRecord).catch(() => undefined)
  if (!expected) return false
  const actual = await recordTree(join(entry, "tree")).catch(() => undefined)
  return actual !== undefined && JSON.stringify(actual) === JSON.stringify(expected)
}

/** 复制(可 reflink)到 destination 旁的 staging,核验后原子替换;不做可写硬链,签名不污染缓存。 */
async function materialize(tree: string, destination: string, component: string, verify: (directory: string) => Promise<void>) {
  await mkdir(dirname(destination), { recursive: true })
  const staging = `${destination}.${randomUUID()}.materialize`
  try {
    await cp(tree, staging, { recursive: true, verbatimSymlinks: true, mode: constants.COPYFILE_FICLONE })
    try {
      await verify(staging)
    } catch (cause) {
      throw new BuildCacheError("build-artifact-integrity", component, cause instanceof Error ? cause.message : String(cause), undefined, { cause })
    }
    await rm(destination, { recursive: true, force: true })
    await rename(staging, destination)
  } finally {
    await rm(staging, { recursive: true, force: true })
  }
}

export async function materializeBuildArtifact(input: {
  artifact: BuildArtifactInput
  destination: string
  build: (stagingDirectory: string) => Promise<void>
  verify: (directory: string) => Promise<void>
}): Promise<BuildArtifactResult> {
  const { component } = input.artifact
  const fingerprint = buildArtifactFingerprint(input.artifact)
  const parent = join(buildCacheRoot(), "build", component)
  const entry = join(parent, fingerprint)
  const done = (source: BuildArtifactResult["source"]) => ({ directory: input.destination, fingerprint, source })

  if (await lstat(entry).then(() => true, () => false)) {
    if (await cachedTreeIntact(entry)) {
      try {
        await materialize(join(entry, "tree"), input.destination, component, input.verify)
        console.log(`[build-cache] ${component}: ${fingerprint.slice(0, 12)}… reused (no rebuild, no download)`)
        return done("cache")
      } catch (error) {
        if (!(error instanceof BuildCacheError) || error.code !== "build-artifact-integrity") throw error
      }
    }
    console.warn(`[build-cache] ${component}: cached ${fingerprint.slice(0, 12)}… is corrupt; rebuilding`)
    await rm(entry, { recursive: true, force: true })
  }

  await mkdir(parent, { recursive: true })
  const work = join(parent, `.${fingerprint}.${randomUUID()}.tmp`)
  try {
    const tree = join(work, "tree")
    await mkdir(tree, { recursive: true })
    try {
      await input.build(tree)
    } catch (cause) {
      throw new BuildCacheError("build-artifact-build", component, cause instanceof Error ? cause.message : String(cause), undefined, { cause })
    }
    try {
      await input.verify(tree)
    } catch (cause) {
      throw new BuildCacheError("build-artifact-integrity", component, cause instanceof Error ? cause.message : String(cause), undefined, { cause })
    }
    await writeFile(join(work, "tree.json"), `${JSON.stringify(await recordTree(tree), null, 2)}\n`)
    // 缓存对象只读:签名与过滤发生在物化出的副本上。
    await chmod(join(work, "tree.json"), 0o444)
    try {
      await rename(work, entry)
    } catch (error) {
      // 并发同 key 的胜出者:须完整核验才复用,不合并两个半成品。
      if (!(await cachedTreeIntact(entry))) throw error
    }
    await materialize(join(entry, "tree"), input.destination, component, input.verify)
    return done("built")
  } finally {
    await rm(work, { recursive: true, force: true })
  }
}

/** 文件字节的 sha256(缓存键的输入 / 工具身份)。 */
export async function buildInputDigest(file: string) {
  return (await fileFacts(file)).sha256
}
