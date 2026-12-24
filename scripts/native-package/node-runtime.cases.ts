// Where the Node of a candidate comes from: the archive its publisher signed for, or nothing. The one place that runs it is
// `packages/ui-mac/src/main/native-architecture.fast.test.ts`. No archive is downloaded here.
import { afterAll, expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readdirSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import { NODE_ARCHIVES, NODE_VERSION, askNode, placeNode, type NodePlatform } from "./node-runtime"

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
