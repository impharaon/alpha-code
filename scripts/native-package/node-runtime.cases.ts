// Where the Node of a candidate comes from: the archive its publisher signed for, or nothing. The one place that runs it is
// `scripts/native-architecture/gates.test.ts`. No archive is downloaded here.
import { afterAll, expect, test } from "bun:test"
import { createHash } from "node:crypto"
import { once } from "node:events"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { createServer, type AddressInfo } from "node:net"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { NATIVE_STORE_KEY, realEnv } from "../test-isolation/env"
import { homeVariables } from "../test-isolation/home"
import { NODE_ARCHIVES, NODE_VERSION, askNode, download, placeNode, type NodePlatform } from "./node-runtime"

const folder = realpathSync(mkdtempSync(join(tmpdir(), "pinned-node-")))
afterAll(() => rmSync(folder, { recursive: true, force: true }))

test("a Node is pinned for both platforms of a candidate, by one version of the long-term line and the digest of its archive", () => {
  expect(NODE_VERSION).toMatch(/^24\.\d+\.\d+$/)
  expect(Object.keys(NODE_ARCHIVES)).toEqual(["darwin-arm64", "win32-x64"])
  for (const { archive, sha256 } of Object.values(NODE_ARCHIVES)) {
    expect(archive).toStartWith(`node-v${NODE_VERSION}-`)
    expect(sha256).toMatch(/^[0-9a-f]{64}$/)
  }
})

test("an archive with other bytes is neither kept nor unpacked, wherever it comes from", async () => {
  for (const platform of Object.keys(NODE_ARCHIVES) as NodePlatform[]) {
    const [cache, out] = [join(folder, platform, "cache"), join(folder, platform, "out")]
    const { archive } = NODE_ARCHIVES[platform]
    const asked: string[] = []
    const fetched = async (url: string) => (asked.push(url), Buffer.from("another program"))
    await expect(placeNode(platform, out, { cache, fetched })).rejects.toThrow(`${archive} is not the file its publisher signed for`)
    // One that lies in the cache is asked for again, and does not pass because it was there.
    mkdirSync(cache, { recursive: true })
    writeFileSync(join(cache, archive), "a damaged archive")
    await expect(placeNode(platform, out, { cache, fetched })).rejects.toThrow(`${archive} is not the file its publisher signed for`)
    expect(asked).toEqual(Array(2).fill(`https://nodejs.org/dist/v${NODE_VERSION}/${archive}`))
    expect([existsSync(out), readdirSync(cache)]).toEqual([false, [archive]])
  }
})

test("a download that breaks is tried once more, and one that is refused is not", async () => {
  const says = (status: string, body: string, length = body.length) => `HTTP/1.1 ${status}\r\nConnection: close\r\nContent-Length: ${length}\r\n\r\n${body}`
  const [whole, broken, refused] = [says("200 OK", "the archive"), says("200 OK", "the arc", 11), says("404 Not Found", "")]
  /** What comes of a download from a server that gives these answers in turn and ends the connection after each, and how often it was asked. */
  const from = async (...answers: string[]) => {
    let asked = 0
    const server = createServer((socket) => void socket.once("data", () => socket.end(answers[asked++] ?? "")).on("error", () => {})).listen(0, "127.0.0.1")
    await once(server, "listening")
    const url = `http://127.0.0.1:${(server.address() as AddressInfo).port}/archive`
    const got = await download(url).then(String, (error: Error) => (error.message.startsWith(url) ? error.message.slice(url.length) : "broken"))
    server.close()
    return [got, asked]
  }
  expect(await from(whole)).toEqual(["the archive", 1])
  expect(await from(broken, whole)).toEqual(["the archive", 2])
  expect(await from(broken, broken, whole)).toEqual(["broken", 2])
  expect(await from(refused, whole)).toEqual([" answered 404", 1])
})

test.if(process.platform !== "win32")("a build below another home takes the archive from the store it is told of, and tests are told of the real one", () => {
  const { archive, program } = NODE_ARCHIVES["darwin-arm64"]
  const [store, out, inside] = [join(folder, "store"), join(folder, "from the store"), archive.replace(".tar.gz", "")]
  for (const name of [program, "LICENSE"]) {
    mkdirSync(dirname(join(folder, inside, name)), { recursive: true })
    writeFileSync(join(folder, inside, name), `the ${name} of the store`)
  }
  mkdirSync(store)
  expect(Bun.spawnSync(["tar", "-czf", join(store, archive), "-C", folder, inside]).exitCode).toBe(0)
  // The made-up archive has the digest that is pinned here, and nobody else is asked for one.
  const place = `import { NODE_ARCHIVES, placeNode } from ${JSON.stringify(join(import.meta.dir, "node-runtime.ts"))}
    Object.assign(NODE_ARCHIVES["darwin-arm64"], { sha256: ${JSON.stringify(createHash("sha256").update(readFileSync(join(store, archive))).digest("hex"))} })
    globalThis.fetch = async (url) => { throw new Error("asked for " + url) }
    await placeNode("darwin-arm64", ${JSON.stringify(out)})`
  const { exitCode, stderr } = Bun.spawnSync([process.execPath, "-e", place], { env: { ...process.env, ...homeVariables(join(folder, "another home")), [NATIVE_STORE_KEY]: store } })
  expect(exitCode, stderr.toString()).toBe(0)
  expect(readFileSync(join(out, program), "utf8")).toBe(`the ${program} of the store`)
  expect(process.env[NATIVE_STORE_KEY]).toBe(join(realEnv().HOME, ".cache/codepuppy-native/node"))
})

test.if(process.platform !== "win32")("a Node of another version, Electron under its name and a program that does not run are refused", () => {
  const program = (name: string, script: string) => {
    writeFileSync(join(folder, name), `#!/bin/sh\n${script}\n`, { mode: 0o755 })
    return { path: join(folder, name), version: NODE_VERSION }
  }
  const says = (versions: object) => `echo '${JSON.stringify([versions, ["fs"]])}'`
  expect([...askNode(program("own", says({ node: NODE_VERSION }))).modules]).toEqual(["fs"])
  expect(() => askNode(program("developer", says({ node: "22.22.3" })))).toThrow(`is Node 22.22.3, and not Node ${NODE_VERSION}`)
  expect(() => askNode(program("electron", says({ node: NODE_VERSION, electron: "42.3.3" })))).toThrow("is Electron 42.3.3")
  expect(() => askNode(program("broken", "exit 1"))).toThrow("does not run")
}, 30_000)
