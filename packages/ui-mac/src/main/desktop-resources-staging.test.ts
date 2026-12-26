// #1882 R-04:组装边界。临时 packageDir + 手写清单:development 缺件即缺席,package 缺件即失败且不发布半棵树;
// 运行时过滤与 asarUnpack 资源不进组装树;源字节不被移动。
import { afterEach, expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { BundledResource, BundledRuntimeManifest } from "../../../ext/scripts/bundled-runtimes.manifest"
import { DesktopResourcesError, materializeDesktopResources } from "../../scripts/desktop-resources"

const roots: string[] = []
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true })
})
const mac = { platform: "darwin", arch: "arm64" } as const
const resource = (value: Partial<BundledResource> & Pick<BundledResource, "id" | "source" | "destination">): BundledResource => ({
  tier: "L1", targets: ["darwin-arm64"], build: [], placement: "extraResources", nodeModulesSubpaths: [], requiredFiles: [],
  runtimeFiles: { exclude: [] }, checks: [], ...value,
})
const manifest: BundledRuntimeManifest = {
  builds: [],
  resources: [
    resource({ id: "office-mcp", source: "resources/office-mcp", destination: "office-mcp", requiredFiles: ["server.py"] }),
    resource({ id: "office-mcp-tools", source: "out/generated-inputs/office-mcp/tools.json", destination: "office-mcp/tools.json" }),
    resource({ id: "runtime", source: "native/runtime/build", destination: "office-runtime", runtimeFiles: { exclude: ["**/tests/**"] } }),
    resource({ id: "engine-assets", source: "out/main/chunks/assets", destination: "out/main/chunks/assets", placement: "asarUnpack" }),
  ],
}

function packageDir() {
  const dir = mkdtempSync(join(tmpdir(), "desktop-resources-")); roots.push(dir)
  mkdirSync(join(dir, "resources", "office-mcp"), { recursive: true })
  writeFileSync(join(dir, "resources", "office-mcp", "server.py"), "print()\n")
  return dir
}

test("development: present sources are staged in the packaged layout; a not-yet-built heavy resource is absent, not an error", async () => {
  const dir = packageDir()
  const assembly = await materializeDesktopResources({ manifest, target: mac, packageDir: dir, readiness: "development" })
  expect(assembly.staged).toEqual(["office-mcp"])
  expect(assembly.absent.map((item) => item.id)).toEqual(["office-mcp-tools", "runtime"])
  expect(readFileSync(join(assembly.resourcesRoot, "office-mcp", "server.py"), "utf8")).toBe("print()\n")
  expect(existsSync(join(assembly.resourcesRoot, "office-mcp", "tools.json"))).toBe(false)
})

test("package: every declared resource must exist; a failure publishes nothing and leaves the previous tree", async () => {
  const dir = packageDir()
  await materializeDesktopResources({ manifest, target: mac, packageDir: dir, readiness: "development" })
  const error = await materializeDesktopResources({ manifest, target: mac, packageDir: dir, readiness: "package" }).catch((caught) => caught)
  expect(error).toBeInstanceOf(DesktopResourcesError)
  expect((error as Error).message).toContain("office-mcp-tools: source missing")
  expect(existsSync(join(dir, "out", "generated-resources.staging"))).toBe(false)
  expect(existsSync(join(dir, "out", "generated-resources", "office-mcp", "server.py"))).toBe(true)

  mkdirSync(join(dir, "out", "generated-inputs", "office-mcp"), { recursive: true })
  writeFileSync(join(dir, "out", "generated-inputs", "office-mcp", "tools.json"), "{\"formats\":{}}")
  mkdirSync(join(dir, "native", "runtime", "build", "tests"), { recursive: true })
  writeFileSync(join(dir, "native", "runtime", "build", "python"), "bin")
  writeFileSync(join(dir, "native", "runtime", "build", "tests", "t.py"), "test")
  const assembly = await materializeDesktopResources({ manifest, target: mac, packageDir: dir, readiness: "package" })
  expect(assembly.staged).toEqual(["office-mcp", "office-mcp-tools", "runtime"])
  expect(readFileSync(join(assembly.resourcesRoot, "office-mcp", "tools.json"), "utf8")).toBe("{\"formats\":{}}")
  expect(existsSync(join(assembly.resourcesRoot, "office-runtime", "python"))).toBe(true)
  // Runtime filter applies; the source keeps its bytes (copied, never moved); asarUnpack resources stay out of Resources.
  expect(existsSync(join(assembly.resourcesRoot, "office-runtime", "tests"))).toBe(false)
  expect(existsSync(join(dir, "native", "runtime", "build", "tests", "t.py"))).toBe(true)
  expect(existsSync(join(assembly.resourcesRoot, "out"))).toBe(false)
})

test("a required file the runtime filter excludes is refused in either readiness (it could never ship)", async () => {
  const dir = packageDir()
  const conflicting: BundledRuntimeManifest = { builds: [], resources: [resource({ id: "office-mcp", source: "resources/office-mcp", destination: "office-mcp", requiredFiles: ["server.py"], runtimeFiles: { exclude: ["**/*.py"] } })] }
  for (const readiness of ["development", "package"] as const) {
    const error = await materializeDesktopResources({ manifest: conflicting, target: mac, packageDir: dir, readiness }).catch((caught) => caught)
    expect((error as Error).message).toContain("runtime-filter-required-file: office-mcp requires server.py")
  }
})

test("the staged video inventory and its declaration digests describe the filtered staged bytes, not the source build", async () => {
  const { createHash } = await import("node:crypto")
  const dir = packageDir()
  const runtime = join(dir, "native", "video", "build")
  mkdirSync(join(runtime, "lib"), { recursive: true })
  writeFileSync(join(runtime, "lib", "a.node"), "native")
  writeFileSync(join(runtime, "lib", "index.ts"), "source only")
  const digest = (text: string) => createHash("sha256").update(text).digest("hex")
  writeFileSync(join(runtime, "runtime.json"), JSON.stringify({ files: { "lib/a.node": digest("native"), "lib/index.ts": digest("source only") } }))
  mkdirSync(join(dir, "out", "generated-inputs", "office-mcp"), { recursive: true })
  writeFileSync(join(dir, "out", "generated-inputs", "office-mcp", "tools.json"), JSON.stringify({ formats: { video: { codeSha256: { "video-mcp/lib/index.ts": "stale" } } } }))
  mkdirSync(join(dir, "dist-video"), { recursive: true })
  writeFileSync(join(dir, "dist-video", "server.js"), "s")
  writeFileSync(join(dir, "dist-video", "speech-worker.js"), "w")
  const videoManifest: BundledRuntimeManifest = { builds: [], resources: [
    ...manifest.resources.slice(0, 2),
    resource({ id: "video-mcp", source: "dist-video", destination: "video-mcp" }),
    resource({ id: "video-runtime", source: "native/video/build", destination: "video-mcp", runtimeFiles: { exclude: ["**/*.ts"] }, checks: [{ stage: "afterPack", check: "video-runtime" }] }),
  ] }
  const assembly = await materializeDesktopResources({ manifest: videoManifest, target: mac, packageDir: dir, readiness: "development" })
  const staged = join(assembly.resourcesRoot, "video-mcp")
  expect(existsSync(join(staged, "lib", "index.ts"))).toBe(false)
  expect(Object.keys(JSON.parse(readFileSync(join(staged, "runtime.json"), "utf8")).files)).toEqual(["lib/a.node"])
  const declared = JSON.parse(readFileSync(join(assembly.resourcesRoot, "office-mcp", "tools.json"), "utf8")).formats.video.codeSha256
  expect(declared["video-mcp/lib/index.ts"]).toBeUndefined()
  expect(declared["video-mcp/runtime.json"]).toBe(digest(readFileSync(join(staged, "runtime.json"), "utf8")))
  // The source build keeps its full inventory.
  expect(Object.keys(JSON.parse(readFileSync(join(runtime, "runtime.json"), "utf8")).files)).toHaveLength(2)
})
