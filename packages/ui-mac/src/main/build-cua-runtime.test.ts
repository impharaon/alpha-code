// DESIGN-computer-use §4.2 / §6:随包 cua-driver 的获取与核对(scripts/build-cua-runtime.ts)。
//
// 归档形状取自上游发布流水线 .github/workflows/cd-rust-cua-driver.yml @ fb3fb6b9:darwin 归档有顶层目录、带 CuaDriver.app 与
// SDK 库;windows `-binary.zip` 平铺、带 UIAccess 工作进程与 SDK 库、不带许可文件。字节是本测试现做的小归档(可执行文件只带
// 目标平台的文件头)—— 真实发行包在构建时按钉住的 sha256 校验,一次性下载核对记在 plan.md 证明表。
import { afterEach, describe, expect, test } from "bun:test"
import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import fs from "node:fs"
import os from "node:os"
import path from "node:path"

import {
  CUA_DRIVER_PINS,
  cuaRuntimeReusable,
  installCuaDriver,
  writeCuaRuntimeStamp,
  type CuaDriverPin,
} from "../../../ext/scripts/build-cua-runtime"
import { checkCuaRuntime, cuaDriverSigningOptions, finalizeCuaSignatures, type CuaTarget } from "../../../ext/scripts/cua-runtime-artifacts"

const dirs: string[] = []
afterEach(() => dirs.splice(0).forEach((dir) => fs.rmSync(dir, { recursive: true, force: true })))
const tmp = () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "build-cua-runtime-"))
  dirs.push(dir)
  return dir
}
const sha256 = (file: string) => createHash("sha256").update(fs.readFileSync(file)).digest("hex")

/** 只带文件头的目标平台可执行文件:Mach-O arm64 瘦文件 / PE x64。 */
function executable(target: CuaTarget) {
  const bytes = new Uint8Array(4096)
  if (target === "darwin-arm64") bytes.set([0xcf, 0xfa, 0xed, 0xfe, 0x0c, 0x00, 0x00, 0x01])
  else {
    bytes.set([0x4d, 0x5a])
    new DataView(bytes.buffer).setUint32(60, 64, true)
    bytes.set([0x50, 0x45, 0x00, 0x00, 0x64, 0x86], 64)
  }
  return bytes
}

function licenses() {
  const root = tmp()
  const files = { LICENSE: path.join(root, "LICENSE.md"), "THIRD_PARTY_NOTICES.md": path.join(root, "THIRD_PARTY_NOTICES.md") }
  fs.writeFileSync(files.LICENSE, "MIT License\n")
  fs.writeFileSync(files["THIRD_PARTY_NOTICES.md"], "# Third-party notices\n")
  const pins = Object.fromEntries(Object.entries(files).map(([name, file]) => [name, { url: `https://example.test/${name}`, sha256: sha256(file) }]))
  return { files, pins }
}

/** 上游两种布局的小归档;`binary` 可换成另一平台的字节、`member` 可改名,用来造坏样本。 */
function archive(target: CuaTarget, options: { binary?: Uint8Array; member?: string } = {}) {
  const root = tmp()
  const stage = path.join(root, "stage")
  if (target === "darwin-arm64") {
    const top = path.join(stage, "cua-driver-rs-0.73.7-darwin-arm64")
    fs.mkdirSync(path.join(top, "CuaDriver.app", "Contents", "MacOS"), { recursive: true })
    fs.writeFileSync(path.join(top, options.member ?? "cua-driver"), options.binary ?? executable(target), { mode: 0o755 })
    fs.writeFileSync(path.join(top, "cua-cursor-theme"), executable(target), { mode: 0o755 })
    fs.writeFileSync(path.join(top, "libcua_driver_sdk.dylib"), "dylib")
    fs.writeFileSync(path.join(top, "CuaDriver.app", "Contents", "MacOS", "cua-driver"), executable(target))
    fs.writeFileSync(path.join(top, "LICENSE"), "MIT License\n")
    const file = path.join(root, "cua.tar.gz")
    const tar = spawnSync("tar", ["-czf", file, "-C", stage, path.basename(top)])
    expect(tar.status, tar.stderr?.toString()).toBe(0)
    return { file, member: `cua-driver-rs-0.73.7-darwin-arm64/${options.member ?? "cua-driver"}` }
  }
  fs.mkdirSync(stage)
  fs.writeFileSync(path.join(stage, options.member ?? "cua-driver.exe"), options.binary ?? executable(target))
  for (const name of ["cua-driver-uia.exe", "cua-cursor-theme.exe", "cua_driver_sdk.dll"]) fs.writeFileSync(path.join(stage, name), executable(target))
  const file = path.join(root, "cua.zip")
  const zip = spawnSync("zip", ["-q", file, ...fs.readdirSync(stage)], { cwd: stage })
  expect(zip.status, zip.stderr?.toString()).toBe(0)
  return { file, member: options.member ?? "cua-driver.exe" }
}

const pinFor = (file: string, member: string): CuaDriverPin => ({ archive: { url: "https://example.test/cua", sha256: sha256(file) }, member })

describe("installCuaDriver", () => {
  test("darwin:只解出 cua-driver(带执行位)与两份许可,CuaDriver.app、SDK 库与主题编译器都不进包", () => {
    const { file, member } = archive("darwin-arm64")
    const { files, pins } = licenses()
    const dir = path.join(tmp(), "mac-arm64")
    installCuaDriver({ target: "darwin-arm64", archive: file, pin: pinFor(file, member), licenses: files, licensePins: pins, dir })
    expect(fs.readdirSync(dir).sort()).toEqual(["LICENSE", "THIRD_PARTY_NOTICES.md", "cua-driver"])
    expect(fs.statSync(path.join(dir, "cua-driver")).mode & 0o111).not.toBe(0)
    expect(fs.readFileSync(path.join(dir, "LICENSE"), "utf8")).toBe("MIT License\n")
  })

  test("win32:平铺 zip 里只取 cua-driver.exe,UIAccess 工作进程与 dll 不进包,许可来自钉住的单独文件", () => {
    const { file, member } = archive("win32-x64")
    const { files, pins } = licenses()
    const dir = path.join(tmp(), "win-x64")
    installCuaDriver({ target: "win32-x64", archive: file, pin: pinFor(file, member), licenses: files, licensePins: pins, dir })
    expect(fs.readdirSync(dir).sort()).toEqual(["LICENSE", "THIRD_PARTY_NOTICES.md", "cua-driver.exe"])
  })

  test("归档或许可 sha256 不符、成员缺失、成员不是目标平台、成员名带 perception ⇒ 抛错,目标目录不出现", () => {
    const { file, member } = archive("darwin-arm64")
    const { files, pins } = licenses()
    const dir = path.join(tmp(), "mac-arm64")
    const install = (overrides: Partial<Parameters<typeof installCuaDriver>[0]>) => () =>
      installCuaDriver({ target: "darwin-arm64", archive: file, pin: pinFor(file, member), licenses: files, licensePins: pins, dir, ...overrides })
    expect(install({ pin: { ...pinFor(file, member), archive: { url: "https://example.test/cua", sha256: "0".repeat(64) } } })).toThrow(/sha256/)
    expect(install({ licensePins: { ...pins, LICENSE: { url: "https://example.test/LICENSE", sha256: "0".repeat(64) } } })).toThrow(/sha256/)
    expect(install({ pin: pinFor(file, "cua-driver-rs-0.73.7-darwin-arm64/missing") })).toThrow(/has no/)
    expect(install({ pin: pinFor(file, "cua-driver-rs-0.73.7-darwin-arm64/cua-perception") })).toThrow(/extension member/)
    const wrong = archive("darwin-arm64", { binary: executable("win32-x64") })
    expect(install({ archive: wrong.file, pin: pinFor(wrong.file, wrong.member) })).toThrow(/not darwin-arm64/)
    expect(fs.existsSync(dir)).toBe(false)
  })

  test("钉住表:两个目标各一个归档成员,windows 取平铺的 cua-driver.exe", () => {
    expect(CUA_DRIVER_PINS["darwin-arm64"].member).toBe("cua-driver-rs-0.73.7-darwin-arm64/cua-driver")
    expect(CUA_DRIVER_PINS["win32-x64"].member).toBe("cua-driver.exe")
    expect(CUA_DRIVER_PINS["win32-x64"].archive.url.endsWith("-windows-x86_64-binary.zip")).toBe(true)
  })
})

describe("checkCuaRuntime", () => {
  function runtime(target: CuaTarget) {
    const { file, member } = archive(target)
    const { files, pins } = licenses()
    const dir = path.join(tmp(), "runtime")
    installCuaDriver({ target, archive: file, pin: pinFor(file, member), licenses: files, licensePins: pins, dir })
    return dir
  }

  test("只有可执行文件与两份许可、平台与执行位正确 ⇒ 无问题;多一个扩展文件、少一份许可、平台不符、无执行位都点名", () => {
    const dir = runtime("darwin-arm64")
    expect(checkCuaRuntime(dir, "darwin-arm64")).toEqual([])
    fs.renameSync(path.join(dir, "LICENSE"), path.join(dir, "LICENSE.bak"))
    expect(checkCuaRuntime(dir, "darwin-arm64").some((line) => line.includes("holds"))).toBe(true)
    fs.renameSync(path.join(dir, "LICENSE.bak"), path.join(dir, "LICENSE"))
    expect(checkCuaRuntime(dir, "win32-x64").some((line) => line.includes("holds"))).toBe(true)
    fs.chmodSync(path.join(dir, "cua-driver"), 0o644)
    expect(checkCuaRuntime(dir, "darwin-arm64")).toContain("cua-driver: cua-driver is not executable")
    fs.chmodSync(path.join(dir, "cua-driver"), 0o755)
    fs.writeFileSync(path.join(dir, "cua-perception.dylib"), "agpl")
    const problems = checkCuaRuntime(dir, "darwin-arm64")
    expect(problems).toContain("cua-driver: extension file cua-perception.dylib must not ship")
    expect(problems.some((line) => line.includes("holds"))).toBe(true)
  })

  test("声明摘要:等于磁盘字节才过;签名改了字节而没封口 ⇒ 点名", () => {
    const dir = runtime("darwin-arm64")
    const declaration = path.join(tmp(), "tools.json")
    const write = (digest: string) =>
      fs.writeFileSync(declaration, JSON.stringify({ formats: { "codepuppy-computer-use": { codeSha256: { "cua-driver/cua-driver": digest } } } }))
    write(sha256(path.join(dir, "cua-driver")))
    expect(checkCuaRuntime(dir, "darwin-arm64", declaration)).toEqual([])
    fs.appendFileSync(path.join(dir, "cua-driver"), "signature")
    expect(checkCuaRuntime(dir, "darwin-arm64", declaration).some((line) => line.includes("declaration digest"))).toBe(true)
    fs.writeFileSync(declaration, "{}")
    expect(checkCuaRuntime(dir, "darwin-arm64", declaration).some((line) => line.includes("declaration digest missing"))).toBe(true)
  })
})

describe("cache reuse (cuaRuntimeReusable)", () => {
  for (const target of ["darwin-arm64", "win32-x64"] as const) {
    test(`${target}: an untouched build dir is reused; tampered bytes, a swapped license, an old text stamp or a new archive pin re-extract`, () => {
      const { file, member } = archive(target)
      const { files, pins } = licenses()
      const pin = pinFor(file, member)
      const root = tmp()
      const dir = path.join(root, "build")
      const stamp = `${dir}.stamp`
      const binary = path.join(dir, target === "win32-x64" ? "cua-driver.exe" : "cua-driver")
      const fresh = () => {
        fs.rmSync(dir, { recursive: true, force: true })
        installCuaDriver({ target, archive: file, pin, licenses: files, licensePins: pins, dir })
        writeCuaRuntimeStamp(dir, target, stamp, pin)
      }
      const reusable = () => cuaRuntimeReusable(dir, target, stamp, pin, pins)

      fresh()
      expect(reusable()).toBe(true)

      // Same size, same file header, one byte changed past the header: the shape check alone would pass.
      const bytes = fs.readFileSync(binary)
      bytes[bytes.length - 1] ^= 0xff
      fs.writeFileSync(binary, bytes)
      expect(checkCuaRuntime(dir, target)).toEqual([])
      expect(reusable()).toBe(false)

      fresh()
      fs.appendFileSync(path.join(dir, "LICENSE"), "\nedited\n")
      expect(reusable()).toBe(false)

      fresh()
      fs.appendFileSync(path.join(dir, "THIRD_PARTY_NOTICES.md"), "\nedited\n")
      expect(reusable()).toBe(false)

      // The stamp an older build wrote: archive and license pins as text lines, no binary digest.
      fresh()
      fs.writeFileSync(stamp, [pin.archive.sha256, pins.LICENSE.sha256, pins["THIRD_PARTY_NOTICES.md"].sha256].join("\n"))
      expect(reusable()).toBe(false)

      fresh()
      expect(cuaRuntimeReusable(dir, target, stamp, { ...pin, archive: { ...pin.archive, sha256: "0".repeat(64) } }, pins)).toBe(false)
    })
  }
})

describe("signing (DESIGN-computer-use §6)", () => {
  test("only Resources/cua-driver/cua-driver gets the cua entitlements and hardened runtime; the file grants Apple Events and nothing else", () => {
    const app = "/dist/mac-arm64/Code Puppy.app"
    const entitlements = path.join(import.meta.dir, "../../../ext/resources/cua-driver-entitlements.plist")
    expect(cuaDriverSigningOptions(`${app}/Contents/Resources/cua-driver/cua-driver`, app, entitlements)).toEqual({ entitlements, hardenedRuntime: true })
    for (const other of [`${app}/Contents/Resources/connector-launchers/node/bin/node`, `${app}/Contents/Resources/cua-driver/LICENSE`, `${app}/Contents/MacOS/Code Puppy`])
      expect(cuaDriverSigningOptions(other, app, entitlements)).toBeUndefined()
    const keys = [...fs.readFileSync(entitlements, "utf8").matchAll(/<key>([^<]+)<\/key>/g)].map((match) => match[1])
    expect(keys).toEqual(["com.apple.security.automation.apple-events"])
  })

  test("finalize: the declaration digest follows the signed bytes; without a computer-use declaration it fails", () => {
    const resources = tmp()
    fs.mkdirSync(path.join(resources, "cua-driver"))
    fs.mkdirSync(path.join(resources, "office-mcp"))
    const binary = path.join(resources, "cua-driver", "cua-driver")
    fs.writeFileSync(binary, executable("darwin-arm64"))
    const declaration = path.join(resources, "office-mcp", "tools.json")
    fs.writeFileSync(declaration, JSON.stringify({ formats: { word: { codeSha256: { "office-mcp/server.py": "a".repeat(64) } }, "codepuppy-computer-use": { codeSha256: { "cua-mcp/server.js": "b".repeat(64), "cua-driver/cua-driver": sha256(binary) } } } }))
    fs.appendFileSync(binary, "signature")
    finalizeCuaSignatures(resources, "darwin")
    const after = JSON.parse(fs.readFileSync(declaration, "utf8"))
    expect(after.formats["codepuppy-computer-use"].codeSha256).toEqual({ "cua-mcp/server.js": "b".repeat(64), "cua-driver/cua-driver": sha256(binary) })
    expect(after.formats.word).toEqual({ codeSha256: { "office-mcp/server.py": "a".repeat(64) } })
    fs.writeFileSync(declaration, JSON.stringify({ formats: {} }))
    expect(() => finalizeCuaSignatures(resources, "darwin")).toThrow(/no codepuppy-computer-use declaration/)
  })
})
