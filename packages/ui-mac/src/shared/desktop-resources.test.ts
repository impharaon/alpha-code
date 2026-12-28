// #1882 R-04:资源来源的唯一解析。纯路径派生 —— 四种来源各自的根与 generated descriptor,以及它不读文件系统、不回退。
import { expect, test } from "bun:test"
import { join } from "node:path"
import { desktopResourcesRequired, GENERATED_RESOURCES_DIR, resolveDesktopResources, type DesktopResourceSource } from "./desktop-resources"

const mac = { platform: "darwin", arch: "arm64" } as const
const packageDir = "/nonexistent/ui-mac"

test("source-only reads tracked resources only: no Office declaration, no generated assets", () => {
  expect(resolveDesktopResources({ source: { kind: "source-only", packageDir }, target: mac })).toEqual({ resourcesRoot: join(packageDir, "../ext/resources") })
})

test("development-build, packaged and fixture all resolve the packaged layout under their own root", () => {
  const cases: [DesktopResourceSource, string][] = [
    [{ kind: "development-build", packageDir }, join(packageDir, GENERATED_RESOURCES_DIR)],
    [{ kind: "packaged", resourcesRoot: "/Applications/Code Puppy.app/Contents/Resources" }, "/Applications/Code Puppy.app/Contents/Resources"],
    [{ kind: "fixture", resourcesRoot: "/tmp/fixture-root" }, "/tmp/fixture-root"],
  ]
  for (const [source, root] of cases)
    expect(resolveDesktopResources({ source, target: mac })).toEqual({
      resourcesRoot: root,
      officeMcpManifest: join(root, "office-mcp", "tools.json"),
      generatedAssets: { documentAssets: join(root, "document-assets"), officeRuntime: join(root, "office-runtime"), connectorLaunchers: join(root, "connector-launchers") },
    })
})

test("development-build never points into native/*/build (no second discovery path)", () => {
  const resolved = resolveDesktopResources({ source: { kind: "development-build", packageDir }, target: { platform: "win32", arch: "x64" } })
  expect(JSON.stringify(resolved)).not.toContain("native")
})

test("only packaged and fixture make missing generated assets a failure", () => {
  expect((["source-only", "development-build"] as const).map((kind) => desktopResourcesRequired({ kind, packageDir }))).toEqual([false, false])
  expect((["packaged", "fixture"] as const).map((kind) => desktopResourcesRequired({ kind, resourcesRoot: "/r" }))).toEqual([true, true])
})

test("an unsupported target is refused rather than guessed", () => {
  expect(() => resolveDesktopResources({ source: { kind: "fixture", resourcesRoot: "/r" }, target: { platform: "linux", arch: "x64" } as never })).toThrow("no desktop resources")
})
