// What a process that watches a folder goes through when files change at the wrong moment: with the module the engine gets, and with the
// ready-made one of the package. The two orders that end it are brought about (`test-fixtures/parcel-watcher/orders.c`), so nothing here
// waits for luck. Should the ready-made module hold one day, the repair can go.
import { afterAll, beforeAll, describe, expect, test } from "bun:test"
import { execFileSync } from "node:child_process"
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { placeNode } from "../../../scripts/native-package/node-runtime"
import { buildParcelWatcher } from "./build-parcel-watcher"

const FIXTURES = join(import.meta.dirname, "../test-fixtures/parcel-watcher")
/** Every piece of memory gets a page of its own, which goes with it: whoever reads what was freed is found out at once. */
const GUARD = "/usr/lib/libgmalloc.dylib"
const LIMIT = 90_000

describe.if(process.platform === "darwin")("the file watcher of the engine", () => {
  const folder = realpathSync(mkdtempSync(join(tmpdir(), "file-watcher-")))
  const wrapper = realpathSync(createRequire(join(import.meta.dirname, "../../core/package.json")).resolve("@parcel/watcher/wrapper.js"))
  const readyMade = createRequire(wrapper).resolve("@parcel/watcher-darwin-arm64")
  const [ours, orders] = [join(folder, "watcher.node"), join(folder, "orders.dylib")]
  let node = ""

  beforeAll(async () => {
    execFileSync("clang", ["-dynamiclib", "-O1", "-Wall", "-Werror", "-framework", "CoreServices", "-o", orders, join(FIXTURES, "orders.c")])
    // The one the engine runs on.
    const [placed] = await Promise.all([placeNode("darwin-arm64", folder), buildParcelWatcher(ours)])
    node = placed.path
    // The system looks through a program it has not seen yet before it starts it, for seconds on a busy machine.
    execFileSync(node, ["--version"])
  }, LIMIT)
  afterAll(() => rmSync(folder, { recursive: true, force: true }))

  /** How a process ends that watches a folder with `module` in `order`. */
  async function ends(order: string, module: string) {
    const watched = mkdtempSync(join(folder, `${order}-`))
    const child = Bun.spawn([node, join(FIXTURES, "watch.cjs"), module, wrapper, watched], {
      env: { ORDER: order, HELD: `${watched}.held`, DYLD_INSERT_LIBRARIES: [...(order === "close" ? [GUARD] : []), orders].join(":") },
      stdout: "pipe",
      stderr: "pipe",
      timeout: LIMIT / 2,
    })
    const [out, error, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    const said = out.match(/^orders: (.*)$/m)?.[1]
    if (said === undefined) throw new Error(`the process ended with ${code} and did not say how:\n${out}${error}`)
    return `${code}: ${said}`
  }

  test("a file that changes while the watch of its folder begins ends the process with the ready-made module, and not with ours", async () => {
    expect(await ends("open", readyMade)).toBe("70: a fault in the callback of the module")
    expect(await ends("open", ours)).toBe("0: every watch has ended")
  }, LIMIT)

  test("a watch that ends while the system has a change to tell ends the process with the ready-made module, and not with ours", async () => {
    expect(await ends("close", readyMade)).toBe("70: a fault of the system with a stream that is gone")
    expect(await ends("close", ours)).toBe("0: every watch has ended")
  }, LIMIT)

  test("when the only watched folder is deleted its watch still ends, and the next one hears again", async () => {
    for (const module of [readyMade, ours]) expect(await ends("gone", module)).toBe("0: every watch has ended")
  }, LIMIT)

  test("without a compiler, for another release or for other lines there is no module, and not the one from before either", async () => {
    /** The package with one place in one of its files written in another way. */
    const other = (file: string, written: string, otherwise: string) => {
      const sources = mkdtempSync(join(folder, "sources-"))
      cpSync(dirname(wrapper), sources, { recursive: true })
      const parts = readFileSync(join(sources, file), "utf8").split(written)
      expect(parts, `${written} in ${file}`).toHaveLength(2)
      writeFileSync(join(sources, file), parts.join(otherwise))
      return { sources }
    }
    const refused: [string, Parameters<typeof buildParcelWatcher>[1], RegExp][] = [
      ["no compiler", { compiler: join(folder, "no-compiler") }, /there is no .*no-compiler: .*xcode-select --install/],
      ["another release", other("package.json", `"version": "2.5.1"`, `"version": "2.6.0"`), /@parcel\/watcher 2\.6\.0 is installed, and parcel-watcher\.patch repairs 2\.5\.1/],
      // Beside the lines that are repaired: a tool that is left to guess takes them for the same.
      ["other lines", other("src/macos/FSEventsBackend.cc", "notifyStarted();", "notifyStarted( );"), /patch ended with 1:/],
    ]
    const out = join(folder, "refused/watcher.node")
    mkdirSync(dirname(out))
    for (const [name, from, why] of refused) {
      writeFileSync(out, "the module from before")
      await expect(buildParcelWatcher(out, from), name).rejects.toThrow(why)
      expect(existsSync(out), name).toBe(false)
    }
  }, LIMIT)
})
