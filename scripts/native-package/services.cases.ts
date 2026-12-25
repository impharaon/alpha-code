// What the bill says of the services beside the engine: every package of npm and of Python in them with the words of its own licence, and
// the programs with the version their pin in the sources names. The one place that runs it is `scripts/native-architecture/gates.fast.test.ts`.
import { expect, test } from "bun:test"
import { readFileSync } from "node:fs"
import { join } from "node:path"
import { bundledServices, servicesOnSharedNode } from "../../packages/ext/scripts/bundled-runtimes.manifest.ts"
import { repository } from "./engine-runtime"
import { serviceComponents } from "./services"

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
    file("video-mcp/licenses.json", `{"licences":[{"name":"part","file":"part.txt","provenanceUrl":"https://example.org/part"}]}`),
  ], read)
  const said = Object.fromEntries(made.filter((one) => !one["bom-ref"].startsWith("service:") || one.name === "part").map((one) => [one["bom-ref"], one.licenses]))
  expect(said).toEqual({
    "pkg:npm/%40some/one@1.0.0": [{ license: { id: "MIT" } }],
    "pkg:npm/both@2.0.0": [{ expression: "(MIT OR GPL-3.0-or-later)" }],
    "pkg:npm/before-spdx@0.1.0": [{ license: { name: "Apache 2.0" } }],
    "pkg:pypi/says-it@1.0": [{ license: { id: "BSD-3-Clause" } }],
    "pkg:pypi/classified@1.0": [{ license: { name: "MIT License" } }],
    "pkg:pypi/in-words@1.0": [{ license: { name: "BSD, see the file" } }],
    "service:video:part.txt": [{ license: { name: "video-mcp/licenses/part.txt", url: "https://example.org/part" } }],
  })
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
