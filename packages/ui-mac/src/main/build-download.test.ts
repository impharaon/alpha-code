// Unit layer: retry policy, fingerprint and the video key. Integration layer (local HTTP server + temp cache root only):
// download cache and artifact materialization. No real network, no native build.
import { afterAll, afterEach, beforeEach, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { chmod, mkdir, mkdtemp, readFile, readdir, stat, writeFile } from "node:fs/promises"
import { homedir, tmpdir } from "node:os"
import { join, resolve } from "node:path"
import {
  BUILD_RETRY_DELAYS_MS,
  BuildCacheError,
  BuildDownloadHttpError,
  buildArtifactFingerprint,
  buildCacheRoot,
  downloadBuildAsset,
  isTransientBuildDownloadError,
  materializeBuildArtifact,
  retryBuildAcquisition,
  type BuildArtifactInput,
} from "../../../ext/scripts/build-download"
import { videoRuntimeArtifact } from "../../../ext/scripts/build-video-runtime"

const body = Buffer.from("pinned build input bytes")
const sha256 = createHash("sha256").update(body).digest("hex")
const sri = `sha512-${createHash("sha512").update(body).digest("base64")}`
let requests = 0
let respond: () => Response = () => new Response(body)
const server = Bun.serve({ port: 0, fetch: () => (requests++, respond()) })
afterAll(() => server.stop(true))
const url = (path = "/asset.tgz") => `http://127.0.0.1:${server.port}${path}`

let previousRoot: string | undefined
beforeEach(async () => {
  previousRoot = process.env.CODEPUPPY_BUILD_CACHE_DIR
  process.env.CODEPUPPY_BUILD_CACHE_DIR = await mkdtemp(join(tmpdir(), "build-cache-"))
  requests = 0
  respond = () => new Response(body)
})
afterEach(() => {
  if (previousRoot === undefined) delete process.env.CODEPUPPY_BUILD_CACHE_DIR
  else process.env.CODEPUPPY_BUILD_CACHE_DIR = previousRoot
})
const caught = async (promise: Promise<unknown>) => promise.then(() => { throw new Error("expected a rejection") }, (error: unknown) => error as BuildCacheError)

test("the cache root defaults to ~/Library/Caches/codepuppy and only CODEPUPPY_BUILD_CACHE_DIR moves it", () => {
  expect(buildCacheRoot({})).toBe(join(homedir(), "Library", "Caches", "codepuppy"))
  expect(buildCacheRoot({ CODEPUPPY_BUILD_CACHE_DIR: "/tmp/elsewhere" })).toBe("/tmp/elsewhere")
})

test("a download lands at downloads/sha256/<sha256> through an atomic rename, then hits the cache with a recheck", async () => {
  const first = await downloadBuildAsset({ component: "test", pin: { url: url(), sha256, bytes: body.length, integrity: sri } })
  expect(first).toEqual({ path: join(buildCacheRoot(), "downloads", "sha256", sha256), sha256, bytes: body.length, source: "network" })
  expect(await readdir(join(buildCacheRoot(), "downloads", "sha256"))).toEqual([sha256])
  // URL suffix is not identity: another URL for the same bytes is the same object.
  const second = await downloadBuildAsset({ component: "test", pin: { url: url("/other.zip"), sha256 } })
  expect(second.source).toBe("cache")
  expect(requests).toBe(1)
})

test("a corrupt cached object is evicted and fetched again", async () => {
  await downloadBuildAsset({ component: "test", pin: { url: url(), sha256 } })
  await writeFile(join(buildCacheRoot(), "downloads", "sha256", sha256), "tampered")
  const again = await downloadBuildAsset({ component: "test", pin: { url: url(), sha256, bytes: body.length } })
  expect(again.source).toBe("network")
  expect(await readFile(again.path)).toEqual(body)
  expect(requests).toBe(2)
})

test("integrity failures publish nothing and are not retried; bytes and SRI are checked as well as sha256", async () => {
  respond = () => new Response("other bytes")
  const wrong = await caught(downloadBuildAsset({ component: "test", pin: { url: url(), sha256 } }))
  expect(wrong.code).toBe("build-download-integrity")
  respond = () => new Response(body)
  expect((await caught(downloadBuildAsset({ component: "test", pin: { url: url(), sha256, bytes: body.length + 1 } }))).code).toBe("build-download-integrity")
  expect((await caught(downloadBuildAsset({ component: "test", pin: { url: url(), sha256, integrity: `sha512-${"A".repeat(86)}==` } }))).code).toBe("build-download-integrity")
  expect(requests).toBe(3)
  expect(await readdir(join(buildCacheRoot(), "downloads", "sha256"))).toEqual([])
})

test("a permanent 4xx is not retried and the error carries no query string", async () => {
  respond = () => new Response("gone", { status: 404 })
  const error = await caught(downloadBuildAsset({ component: "launcher", pin: { url: url("/asset.tgz?token=secret"), sha256 } }))
  expect(error.code).toBe("build-download-network")
  expect(error.component).toBe("launcher")
  expect(error.attempt).toBe(1)
  expect(error.message).toContain("HTTP 404")
  expect(error.message).not.toContain("secret")
  expect(requests).toBe(1)
})

test("an invalid pin is refused before any request", async () => {
  for (const pin of [{ url: url(), sha256: "ABC" }, { url: "relative/path", sha256 }, { url: url(), sha256, bytes: -1 }, { url: url(), sha256, integrity: "md5-x" }])
    expect((await caught(downloadBuildAsset({ component: "test", pin }))).code).toBe("build-download-invalid-pin")
  expect(requests).toBe(0)
})

test("only transport failures, timeouts and HTTP 408/429/5xx are transient", () => {
  for (const status of [408, 429, 500, 503]) expect(isTransientBuildDownloadError(new BuildDownloadHttpError(status, url()))).toBe(true)
  for (const status of [400, 401, 403, 404]) expect(isTransientBuildDownloadError(new BuildDownloadHttpError(status, url()))).toBe(false)
  expect(isTransientBuildDownloadError(new TypeError("fetch failed"))).toBe(true)
  expect(isTransientBuildDownloadError(Object.assign(new Error("timed out"), { name: "TimeoutError" }))).toBe(true)
  expect(isTransientBuildDownloadError(Object.assign(new Error("reset"), { code: "ECONNRESET" }))).toBe(true)
  expect(isTransientBuildDownloadError(Object.assign(new Error("aborted"), { name: "AbortError" }))).toBe(false)
  expect(isTransientBuildDownloadError(new BuildCacheError("build-download-integrity", "t", "x"))).toBe(false)
  expect(isTransientBuildDownloadError(new Error("compile error"))).toBe(false)
})

test("retries back off 3, 6, 12, 24 s for transient failures and stop at once for permanent ones", async () => {
  expect(BUILD_RETRY_DELAYS_MS).toEqual([3_000, 6_000, 12_000, 24_000])
  const waits: number[] = []
  const wait = async (ms: number) => void waits.push(ms)
  let calls = 0
  const recovered = await retryBuildAcquisition({ component: "t", wait, isTransient: () => true, acquire: async () => (++calls < 3 ? Promise.reject(new TypeError("reset")) : "ok") })
  expect([recovered, calls, waits]).toEqual(["ok", 3, [3_000, 6_000]])

  waits.length = 0
  calls = 0
  await expect(retryBuildAcquisition({ component: "t", wait, isTransient: () => true, acquire: async () => (calls++, Promise.reject(new TypeError("down"))) })).rejects.toThrow("down")
  expect([calls, waits]).toEqual([5, [3_000, 6_000, 12_000, 24_000]])

  calls = 0
  await expect(retryBuildAcquisition({ component: "t", wait, isTransient: () => false, acquire: async () => (calls++, Promise.reject(new Error("syntax error"))) })).rejects.toThrow("syntax error")
  expect(calls).toBe(1)

  const controller = new AbortController()
  const aborted = await caught(retryBuildAcquisition({ component: "t", signal: controller.signal, wait, isTransient: () => true, acquire: async () => (controller.abort(), Promise.reject(new TypeError("x"))) }))
  expect(aborted.code).toBe("build-download-aborted")
})

const artifact = (options: readonly string[] = ["-O2"]): BuildArtifactInput => ({
  component: "video-runtime",
  target: { platform: "darwin", arch: "arm64" },
  inputs: [{ name: "b", sha256: "b".repeat(64) }, { name: "a", sha256: "a".repeat(64) }],
  toolchain: [{ name: "cmake", identity: "sha256:1" }],
  options,
})

test("the fingerprint ignores input order, keeps option order and rejects inputs without identity", () => {
  const base = artifact()
  expect(buildArtifactFingerprint({ ...base, inputs: [...base.inputs].reverse() })).toBe(buildArtifactFingerprint(base))
  expect(buildArtifactFingerprint(artifact(["-a", "-b"]))).not.toBe(buildArtifactFingerprint(artifact(["-b", "-a"])))
  expect(buildArtifactFingerprint({ ...base, target: { platform: "win32", arch: "x64" } })).not.toBe(buildArtifactFingerprint(base))
  expect(() => buildArtifactFingerprint({ ...base, inputs: [...base.inputs, { name: "a", sha256: "c".repeat(64) }] })).toThrow("build-artifact-input")
  expect(() => buildArtifactFingerprint({ ...base, toolchain: [{ name: "clang", identity: "" }] })).toThrow("build-artifact-input")
})

test("an artifact is built once, then materialized from the cache as a separate verified copy", async () => {
  const destination = join(await mkdtemp(join(tmpdir(), "artifact-out-")), "runtime")
  let builds = 0
  const verified: string[] = []
  const input = {
    artifact: artifact(),
    destination,
    verify: async (directory: string) => void verified.push(directory),
    build: async (staging: string) => {
      builds++
      await mkdir(join(staging, "bin"), { recursive: true })
      await writeFile(join(staging, "bin", "tool"), "#!/bin/sh\n")
      await chmod(join(staging, "bin", "tool"), 0o755)
    },
  }
  expect((await materializeBuildArtifact(input)).source).toBe("built")
  const hit = await materializeBuildArtifact(input)
  expect(hit).toEqual({ directory: destination, fingerprint: buildArtifactFingerprint(artifact()), source: "cache" })
  expect(builds).toBe(1)
  expect(verified.length).toBe(3) // the built tree, its copy, the cache-hit copy
  expect((await stat(join(destination, "bin", "tool"))).mode & 0o111).not.toBe(0)
  // A copy, never a hard link: changing the output (e.g. signing) does not reach the cache.
  const cached = join(buildCacheRoot(), "build", "video-runtime", hit.fingerprint, "tree", "bin", "tool")
  expect((await stat(cached)).ino).not.toBe((await stat(join(destination, "bin", "tool"))).ino)
  await writeFile(join(destination, "bin", "tool"), "signed")
  expect(await readFile(cached, "utf8")).toBe("#!/bin/sh\n")

  // A corrupt cache object is a miss: removed and rebuilt.
  await writeFile(cached, "tampered")
  expect((await materializeBuildArtifact(input)).source).toBe("built")
  expect(builds).toBe(2)

  // A corrupt tree.json (not JSON at all) is the same miss: evicted and rebuilt, never a crash.
  const record = join(buildCacheRoot(), "build", "video-runtime", hit.fingerprint, "tree.json")
  await chmod(record, 0o644)
  await writeFile(record, "{not json")
  expect((await materializeBuildArtifact(input)).source).toBe("built")
  expect(builds).toBe(3)
})

test("build or verification failure publishes neither the cache nor the output", async () => {
  const destination = join(await mkdtemp(join(tmpdir(), "artifact-out-")), "runtime")
  const build = async (staging: string) => writeFile(join(staging, "x"), "x")
  const failedBuild = await caught(materializeBuildArtifact({ artifact: artifact(), destination, verify: async () => {}, build: async () => { throw new Error("cmake exited 1") } }))
  expect(failedBuild.code).toBe("build-artifact-build")
  expect(failedBuild.message).toContain("cmake exited 1")
  const failedVerify = await caught(materializeBuildArtifact({ artifact: artifact(), destination, build, verify: async () => { throw new Error("wrong slice") } }))
  expect(failedVerify.code).toBe("build-artifact-integrity")
  await expect(stat(destination)).rejects.toThrow()
  expect(await readdir(join(buildCacheRoot(), "build", "video-runtime"))).toEqual([])
})

test("the video runtime key ignores workspace versions and unrelated bun.lock entries, and follows the video npm tuples", async () => {
  const bunLock = await readFile(resolve(import.meta.dir, "../../../../bun.lock"), "utf8")
  const key = async (text: string) => buildArtifactFingerprint(await videoRuntimeArtifact("darwin-arm64", text))
  const base = await key(bunLock)
  const bumped = bunLock.replace(/("version": ")[^"]+(")/g, "$19.9.9$2")
  expect(bumped).not.toBe(bunLock)
  const unrelated = bunLock.replace(/("effect": \["effect@[^"]+", "[^"]*", \{[^\n]*?"sha512-)/, "$1ZZ")
  expect(unrelated).not.toBe(bunLock)
  expect(await key(bumped)).toBe(base)
  expect(await key(unrelated)).toBe(base)
  const whisper = bunLock.replace(/("@fugood\/whisper\.node": \["@fugood\/whisper\.node@[^"]+", "[^"]*", \{[^\n]*?"sha512-)/, "$1ZZ")
  expect(whisper).not.toBe(bunLock)
  expect(await key(whisper)).not.toBe(base)
  const native = bunLock.replace(/("sherpa-onnx-darwin-arm64": \["sherpa-onnx-darwin-arm64@[^"]+", "[^"]*", \{[^\n]*?"sha512-)/, "$1ZZ")
  expect(await key(native)).not.toBe(base)
  // Another target's native package is not an input of this target.
  const otherTarget = bunLock.replace(/("sherpa-onnx-win-x64": \["sherpa-onnx-win-x64@[^"]+", "[^"]*", \{[^\n]*?"sha512-)/, "$1ZZ")
  expect(await key(otherTarget)).toBe(base)
})
