// #1882 R-04:组装边界。临时 packageDir + 手写清单:development 缺件即缺席,package 缺件即失败且不发布半棵树;
// 运行时过滤与 asarUnpack 资源不进组装树;源字节不被移动。
import { afterEach, expect, test } from "bun:test"
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { BundledResource, BundledRuntimeManifest } from "./bundled-runtimes.manifest"
import { DesktopResourcesError, materializeDesktopResources } from "./desktop-resources"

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
