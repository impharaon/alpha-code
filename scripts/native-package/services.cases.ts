// What the bill says of the services beside the engine: every package of npm and of Python in them with the words of its own licence, and
// the programs with the version their pin in the sources names. The one place that runs it is `scripts/native-architecture/gates.fast.test.ts`.
import { expect, test } from "bun:test"
import { execFileSync } from "node:child_process"
import { createHash } from "node:crypto"
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join } from "node:path"
import { COMPUTER_USE_DECLARATION_ID } from "../../packages/ext/host/shared/computer-use-service.ts"
import { VIDEO_DECLARATION_ID } from "../../packages/ext/host/shared/video-service.ts"
import { bundledServices, servicesOnSharedNode } from "../../packages/ext/scripts/bundled-runtimes.manifest.ts"
import { runtimeManifest } from "./build-candidate"
import { ENGINE_VERSION, manifestProblems } from "./builds"
import { ENGINE_FILES, SERVICE_PROGRAMS, WATCHER_MODULE } from "./candidate"
import { repository } from "./engine-runtime"
import { NODE_VERSION } from "./node-runtime"
import type { RepairedFile } from "./sbom"
import { serviceComponents, signPrograms } from "./services"

const read = (path: string) => readFileSync(join(repository, path), "utf8")
const file = (path: string, text: string) => ({ path, bytes: Buffer.from(text) })

test("the parts of the services are named with their licences, each once", () => {
  const python = (name: string, more: string) => file(`office-runtime/lib/python3.11/site-packages/${name}.dist-info/METADATA`, `Metadata-Version: 2.4\nName: ${name}\nVersion: 1.0\n${more}\n\nLicense-Expression: none of the head\n`)
  const made = serviceComponents([
    file("document-assets/node_modules/@some/one/package.json", `{"name":"@some/one","version":"1.0.0","license":"MIT"}`),
    file("connector-launchers/node/lib/node_modules/npm/node_modules/@some/one/package.json", `{"name":"@some/one","version":"1.0.0","license":"MIT"}`),
    file("document-assets/node_modules/both/package.json", `{"name":"both","version":"2.0.0","license":"(MIT OR GPL-3.0-or-later)"}`),
    file("document-assets/node_modules/both/esm/package.json", `{"type":"module"}`),
    file("document-assets/node_modules/before-spdx/package.json", `{"name":"before-spdx","version":"0.1.0","licenses":[{"type":"Apache 2.0"}]}`),
    file("document-assets/package.json", `{"name":"ours","version":"0.0.0"}`),
    python("says_it", "License-Expression: BSD-3-Clause"),
    python("classified", "License: see the file\nClassifier: Topic :: Office\nClassifier: License :: OSI Approved :: MIT License"),
    python("in-words", "License: BSD, see the file"),
    file("video-mcp/licenses.json", `{"licences":[{"name":"part","file":"part.txt","provenanceUrl":"https://example.org/part"},{"name":"part","file":"ffmpeg-LGPL2.1.txt","provenanceUrl":"https://example.org/ffmpeg"}]}`),
    // What became a part of a file, in the lists of who packed it.
    file(ENGINE_FILES.packed, `[{"name":"@some/one","version":"1.0.0","license":"MIT"},{"name":"in-the-engine","version":"4.0.0","license":"SEE LICENSE IN README.md"}]`),
    file(ENGINE_FILES.driverComponents, `[{"name":"in-the-driver","version":"5.0.0","license":"ISC"}]`),
    file(ENGINE_FILES.videoComponents, `[{"name":"silent","version":"6.0.0"}]`),
    file("document-assets/node_modules/both/components.json", `[{"name":"none of ours","version":"1.0.0"}]`),
    file(ENGINE_FILES.drawingComponents, `[{"name":"@some/one","version":"1.0.0","license":"MIT"},{"name":"drawer","version":"3.0.0","license":"(MPL-2.0 OR Apache-2.0)"}]`),
  ], read)
  const said = Object.fromEntries(made.filter((one) => !one["bom-ref"].startsWith("service:") || one.name === "part").map((one) => [one["bom-ref"], one.licenses]))
  expect(said).toEqual({
    "pkg:npm/%40some/one@1.0.0": [{ license: { id: "MIT" } }],
    "pkg:npm/both@2.0.0": [{ expression: "(MIT OR GPL-3.0-or-later)" }],
    "pkg:npm/before-spdx@0.1.0": [{ license: { name: "Apache 2.0" } }],
    "pkg:npm/drawer@3.0.0": [{ expression: "(MPL-2.0 OR Apache-2.0)" }],
    "pkg:npm/in-the-engine@4.0.0": [{ license: { name: "SEE LICENSE IN README.md" } }],
    "pkg:npm/in-the-driver@5.0.0": [{ license: { id: "ISC" } }],
    "pkg:npm/silent@6.0.0": [],
    "pkg:pypi/says-it@1.0": [{ license: { id: "BSD-3-Clause" } }],
    "pkg:pypi/classified@1.0": [{ license: { name: "MIT License" } }],
    "pkg:pypi/in-words@1.0": [{ license: { name: "BSD, see the file" } }],
    "service:video:part.txt": [{ license: { name: "video-mcp/licenses/part.txt", url: "https://example.org/part" } }],
    "service:video:ffmpeg-LGPL2.1.txt": [{ license: { name: "video-mcp/licenses/ffmpeg-LGPL2.1.txt", url: "https://example.org/ffmpeg" } }],
  })
  // Of the parts for video some are fetched when they are asked for, and the bill does not say that they are in the application.
  expect(made.filter((one) => one.scope).map((one) => one["bom-ref"])).toEqual(["service:video:ffmpeg-LGPL2.1.txt"])
  // The programs name no version themselves: another pin in the sources is another version in the bill.
  const programs = made.filter((one) => one.type === "application")
  expect(programs.map((one) => one.name)).toEqual(["uv", "cpython", "cua-driver", "ripgrep", "noto-cjk"])
  for (const { name, version, licenses } of programs) expect([name, Boolean(version), licenses?.length]).toEqual([name, true, 1])
  const later = serviceComponents([], (path) => read(path).replace(/CUA_DRIVER_VERSION = "[^"]+"/, `CUA_DRIVER_VERSION = "9.9.9"`))
  expect(later.find((one) => one.name === "cua-driver")?.version).toBe("9.9.9")
  expect(() => serviceComponents([], (path) => (path.endsWith("build-cua-runtime.ts") ? "" : read(path)))).toThrow("names no version of the driver")
})

test("both packages carry the same services, and the one with a Node of its own leaves out only the second", () => {
  expect(servicesOnSharedNode.builds).toBe(bundledServices.builds)
  const [all, shared] = [bundledServices, servicesOnSharedNode].map(({ resources }) => resources.map(({ runtimeFiles, ...service }) => ({ service, left: runtimeFiles.exclude })))
  expect(shared!.map(({ service }) => service)).toEqual(all!.map(({ service }) => service))
  const other = shared!.filter(({ left }, at) => !Bun.deepEquals(left, all![at]!.left))
  expect(other.map(({ service, left }) => [service.destination, left])).toEqual([["connector-launchers", ["node/bin/**"]], ["connector-launchers", ["node/bin/**"]]])
})

test.if(process.platform === "darwin" && process.arch === "arm64")("a package names the file watcher we built as it is once it is signed, and another one in its place is refused before and after", () => {
  const engine = mkdtempSync(join(tmpdir(), "signed-engine-"))
  const write = (path: string, text: string) => {
    mkdirSync(dirname(join(engine, path)), { recursive: true })
    writeFileSync(join(engine, path), text)
  }
  /** Puts a module in the place of the watcher and says what it is. */
  const place = (answer: number) => {
    const module = join(engine, WATCHER_MODULE)
    mkdirSync(dirname(module), { recursive: true })
    execFileSync("clang", ["-arch", "arm64", "-bundle", "-o", module, "-x", "c", "-"], { input: `int answer(void) { return ${answer}; }\n` })
    return createHash("sha256").update(readFileSync(module)).digest("hex")
  }
  const refused = (repaired: RepairedFile[]) =>
    manifestProblems(runtimeManifest(engine, { version: "0.4.0", buildId: "native267", sourceCommit: "0".repeat(40), node: NODE_VERSION, engine: ENGINE_VERSION, repaired }, read)).some((said) => said.includes("file watcher"))
  try {
    // What else is written down as it is signed.
    for (const list of ["connector-launchers", "video-mcp"]) write(`${list}/runtime.json`, `{"files":{}}`)
    for (const path of ["video-mcp/server.js", "video-mcp/speech-worker.js", SERVICE_PROGRAMS.computerDriver]) write(path, "")
    write(ENGINE_FILES.office, JSON.stringify({ formats: { [VIDEO_DECLARATION_ID]: {}, [COMPUTER_USE_DECLARATION_ID]: { codeSha256: {} } } }))
    const built = [{ path: WATCHER_MODULE, from: "@parcel/watcher@2.5.1", patch: "1".repeat(64), sha256: place(1) }]
    const signed = signPrograms(engine, built)
    expect(signed).not.toEqual(built)
    expect([refused(signed), refused(built)]).toEqual([false, true])
    place(2)
    expect(refused(signed)).toBe(true)
    expect(() => signPrograms(engine, built)).toThrow(`another file than the one we built: ${WATCHER_MODULE}`)
  } finally {
    rmSync(engine, { recursive: true, force: true })
  }
})
