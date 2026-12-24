#!/usr/bin/env bun
// build-cua-runtime — DESIGN-computer-use §4.2 / §6:桌面操控随包的原生运行时 `cua-driver`(MIT 核心,零 cua-perception)。
//
// 版本、归档与许可文件的 sha256 只钉在下面这一张表(上游 tag cua-driver-rs-v0.73.7,commit fb3fb6b9)。归档布局读自上游
// .github/workflows/cd-rust-cua-driver.yml @ fb3fb6b9:darwin-arm64.tar.gz 是 universal 二进制 + CuaDriver.app + 许可文件,
// 顶层目录 cua-driver-rs-0.73.7-darwin-arm64/;windows-x86_64-binary.zip 平铺、不带许可文件。所以:
//   · 只解出 `cua-driver[.exe]` 这一个成员(CuaDriver.app 不随包 —— 隐私授权归属必须留在宿主,D-01;UIAccess 工作进程
//     cua-driver-uia.exe 在按用户安装的位置拿不到 UIAccess,也不随包);
//   · 两份许可文件按 sha256 钉住 tag commit 的原文件,两个平台用同一份。
// 产物落 native/cua-driver/build/<mac-arm64|win-x64>/,只含可执行文件与两份许可;electron-builder 装成 <Resources>/cua-driver/,
// 随应用一起签名(electron-builder.config.ts 的 cuaDriverSigningOptions),打包各阶段由 checkCuaRuntime 核对。
//
// 步骤:下载(统一构建缓存 build-download.ts;命中仍校验)→ sha256 不符即拒 → 列成员、只解出那一个 → 目标平台片核对 →
// 暂存树只许预期文件 → 换上。任何一步失败都删掉半成品再抛。各平台只在本平台构建(Windows 包在 windows-latest 上打)。
import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"

import { downloadBuildAsset, type BuildDownloadPin } from "./build-download"
import { CUA_DRIVER_BUILD_DIR } from "./bundled-runtimes.manifest"
import { videoBinaryTarget, type LauncherPlatform } from "../src/shared/binary-target"
import { COMPUTER_USE_DECLARATION_ID, CUA_DRIVER_LICENSE_FILES, CUA_DRIVER_RESOURCE_DIR, cuaDriverExecutable, cuaDriverResourcePath, cuaDriverRuntimeFiles } from "../../ext/host/shared/computer-use-service"

const packageDir = resolve(dirname(fileURLToPath(import.meta.url)), "..")

export type CuaTarget = LauncherPlatform
export const CUA_DRIVER_VERSION = "0.73.7"
const RELEASE = `https://github.com/trycua/cua/releases/download/cua-driver-rs-v${CUA_DRIVER_VERSION}`
const SOURCE = "https://raw.githubusercontent.com/trycua/cua/fb3fb6b9a05ac64c9a3775e226814aab2718a0c9"

export type CuaDriverPin = { archive: BuildDownloadPin; member: string }
export const CUA_DRIVER_PINS: Record<CuaTarget, CuaDriverPin> = {
  "darwin-arm64": {
    archive: { url: `${RELEASE}/cua-driver-rs-${CUA_DRIVER_VERSION}-darwin-arm64.tar.gz`, sha256: "6606a4c3fc9915f704f72d930ec4282851ebf0478a9ae786371d180e96e3f417", bytes: 72058283 },
    member: `cua-driver-rs-${CUA_DRIVER_VERSION}-darwin-arm64/cua-driver`,
  },
  "win32-x64": {
    archive: { url: `${RELEASE}/cua-driver-rs-${CUA_DRIVER_VERSION}-windows-x86_64-binary.zip`, sha256: "6c631eabe1504c613d16567a2df245c441a7f37f11ca7818416e5085f9b2d8c3", bytes: 33202254 },
    member: "cua-driver.exe",
  },
}
export const CUA_DRIVER_LICENSE_PINS: Record<(typeof CUA_DRIVER_LICENSE_FILES)[number], BuildDownloadPin> = {
  LICENSE: { url: `${SOURCE}/LICENSE.md`, sha256: "c0779290c1d4783169aa3dbfb55feb505e563ef8a004bbf55298ceffcfbda8d9", bytes: 1069 },
  "THIRD_PARTY_NOTICES.md": { url: `${SOURCE}/libs/cua-driver/rust/THIRD_PARTY_NOTICES.md`, sha256: "5860ee54b73d3d84f8af8a3c3fc996739755297d91e259314416378548ee8f6d", bytes: 9965 },
}

const platformOf = (target: CuaTarget) => (target === "win32-x64" ? "win32" : "darwin")
export const cuaDriverBuildDir = (target: CuaTarget, root = packageDir) => join(root, CUA_DRIVER_BUILD_DIR, target === "darwin-arm64" ? "mac-arm64" : "win-x64")

/** 扩展(AGPL 的 cua-perception)一律不许出现在随包运行时里,任何名字带它的成员或文件都拒。 */
const PERCEPTION = /perception/i

/**
 * 校验归档与许可文件的 sha256,只解出 pin 的那一个成员,核对目标平台,把可执行文件与许可文件原子换到 dir。
 * 任一不符 ⇒ 抛,dir 不出现。
 */
export function installCuaDriver(input: {
  target: CuaTarget
  archive: string
  pin: CuaDriverPin
  licenses: Record<string, string>
  licensePins?: Record<string, BuildDownloadPin>
  dir: string
}): void {
  const executable = cuaDriverExecutable(platformOf(input.target))
  const got = sha256(input.archive)
  if (got !== input.pin.archive.sha256) throw new Error(`${input.pin.archive.url}: sha256 ${got} != pinned ${input.pin.archive.sha256}`)
  for (const name of CUA_DRIVER_LICENSE_FILES) {
    const file = input.licenses[name]
    const expected = (input.licensePins ?? CUA_DRIVER_LICENSE_PINS)[name]
    if (!file || !expected) throw new Error(`cua-driver: license ${name} missing`)
    if (sha256(file) !== expected.sha256) throw new Error(`${expected.url}: sha256 ${sha256(file)} != pinned ${expected.sha256}`)
  }
  if (PERCEPTION.test(input.pin.member)) throw new Error(`cua-driver: refusing extension member ${input.pin.member}`)
  const members = tarRun(["-tf", input.archive]).split(/\r?\n/).map((line) => line.replace(/^\.\//, "")).filter(Boolean)
  if (!members.includes(input.pin.member)) throw new Error(`${input.pin.archive.url}: archive has no ${input.pin.member}`)
  const scratch = mkdtempSync(join(tmpdir(), "codepuppy-cua-driver-"))
  const staging = `${input.dir}.staging`
  try {
    tarRun(["-xf", input.archive, "-C", scratch, input.pin.member])
    const extracted = join(scratch, ...input.pin.member.split("/"))
    if (!existsSync(extracted) || !statSync(extracted).isFile()) throw new Error(`${input.pin.archive.url}: ${input.pin.member} is not a file`)
    const target = videoBinaryTarget(readFileSync(extracted))
    if (target !== input.target) throw new Error(`${input.pin.member} is ${target ?? "not a recognised executable"}, not ${input.target}`)
    rmSync(staging, { recursive: true, force: true })
    mkdirSync(staging, { recursive: true })
    copyFileSync(extracted, join(staging, executable))
    chmodSync(join(staging, executable), 0o755)
    for (const name of CUA_DRIVER_LICENSE_FILES) copyFileSync(input.licenses[name]!, join(staging, name))
    const files = readdirSync(staging).sort()
    if (files.join("\n") !== cuaDriverRuntimeFiles(platformOf(input.target)).join("\n")) throw new Error(`cua-driver staging holds ${files.join(", ")}`)
    rmSync(input.dir, { recursive: true, force: true })
    mkdirSync(dirname(input.dir), { recursive: true })
    renameSync(staging, input.dir)
  } finally {
    rmSync(scratch, { recursive: true, force: true })
    rmSync(staging, { recursive: true, force: true })
  }
}

/**
 * 打包各阶段的核对(bundled-runtimes.ts 按 `cua-runtime` 分派):目录里只有可执行文件与两份许可(许可字节在安装时已按钉住值核过)、
 * 可执行文件是目标平台的(mac 上还要可执行位)。`declaration` 给出时(afterPack / afterSign),第一方声明里该可执行文件的
 * 摘要必须等于磁盘上的字节 —— 签名改了字节而没封口(finalizeCuaSignatures)就红。
 */
export function checkCuaRuntime(root: string, target: CuaTarget, declaration?: string): string[] {
  const problems: string[] = []
  const platform = platformOf(target)
  const executable = cuaDriverExecutable(platform)
  if (!existsSync(root)) return [`cua-driver: missing ${root}`]
  const files = readdirSync(root).sort()
  if (files.join("\n") !== cuaDriverRuntimeFiles(platform).join("\n")) problems.push(`cua-driver: ${root} holds ${files.join(", ")}`)
  for (const file of files) if (PERCEPTION.test(file)) problems.push(`cua-driver: extension file ${file} must not ship`)
  const binary = join(root, executable)
  if (existsSync(binary)) {
    if (videoBinaryTarget(readFileSync(binary)) !== target) problems.push(`cua-driver: ${executable} is not a ${target} executable`)
    if (platform === "darwin" && (statSync(binary).mode & 0o111) === 0) problems.push(`cua-driver: ${executable} is not executable`)
    if (declaration) {
      const declared = readDeclaredDigest(declaration, platform)
      if (declared !== sha256(binary)) problems.push(`cua-driver: declaration digest ${declared ?? "missing"} != ${executable} bytes`)
    }
  }
  return problems
}

/** 第一方声明(office-mcp/tools.json)里 `cua-driver/cua-driver[.exe]` 的摘要;缺则 undefined。 */
function readDeclaredDigest(declaration: string, platform: "darwin" | "win32"): string | undefined {
  try {
    const manifest = JSON.parse(readFileSync(declaration, "utf8")) as { formats?: Record<string, { codeSha256?: Record<string, string> }> }
    return manifest.formats?.[COMPUTER_USE_DECLARATION_ID]?.codeSha256?.[cuaDriverResourcePath(platform)]
  } catch {
    return undefined
  }
}

/**
 * electron-builder mac `sign` 的 optionsForFile:只对 `Contents/Resources/cua-driver/cua-driver` 换上它自己的 entitlements(Apple Events)
 * 与 Hardened Runtime;宿主 entitlements.plist 不动(DESIGN-computer-use §6)。别的文件 ⇒ undefined。
 */
export function cuaDriverSigningOptions(file: string, app: string, entitlements: string) {
  if (resolve(file) !== resolve(app, "Contents", "Resources", CUA_DRIVER_RESOURCE_DIR, cuaDriverExecutable("darwin"))) return
  return { entitlements, hardenedRuntime: true }
}

/**
 * 签名改了随包可执行文件的字节:在外层封口前(mac 在 sign 回调里轮到 .app 时,Windows 在 afterSign)把第一方声明里它的摘要
 * 换成签名后的字节,checkCuaRuntime 与引擎的 declaredFirstPartyBinding 都按这一份核对。声明里没有桌面操控条目 ⇒ 抛(不悄悄跳过)。
 */
export function finalizeCuaSignatures(resources: string, platform: "darwin" | "win32" = process.platform === "win32" ? "win32" : "darwin") {
  const declarationPath = join(resources, "office-mcp", "tools.json")
  const declaration = JSON.parse(readFileSync(declarationPath, "utf8")) as { formats?: Record<string, { codeSha256?: Record<string, string> }> }
  const entry = declaration.formats?.[COMPUTER_USE_DECLARATION_ID]
  if (!entry?.codeSha256) throw new Error(`${declarationPath} has no ${COMPUTER_USE_DECLARATION_ID} declaration`)
  const key = cuaDriverResourcePath(platform)
  entry.codeSha256[key] = sha256(join(resources, ...key.split("/")))
  writeFileSync(declarationPath, `${JSON.stringify(declaration, null, 2)}\n`)
}

/**
 * 戳记(放在构建目录旁边,不进包):装进去时归档的钉住值,与当时三个文件(可执行文件 + 两份许可)的 sha256。
 * 可执行文件的摘要来自刚按钉住值校验过的归档,许可的摘要就是钉住值。
 */
type CuaRuntimeStamp = { archive: string; files: Record<string, string> }

export function writeCuaRuntimeStamp(dir: string, target: CuaTarget, stamp: string, pin: CuaDriverPin = CUA_DRIVER_PINS[target]) {
  const files = Object.fromEntries(cuaDriverRuntimeFiles(platformOf(target)).map((name) => [name, sha256(join(dir, name))]))
  writeFileSync(stamp, `${JSON.stringify({ archive: pin.archive.sha256, files } satisfies CuaRuntimeStamp)}\n`)
}

/**
 * 每次构建都核对一遍:归档钉住值没变,两份许可的字节等于钉住值,可执行文件的字节等于装进去时记下的摘要,目录形状也对。
 * 任一不符(换了钉住值、被改过、被替换、戳记读不出)⇒ false,调用方从按 sha256 校验过的缓存归档重新解出。
 */
export function cuaRuntimeReusable(
  dir: string,
  target: CuaTarget,
  stamp: string,
  pin: CuaDriverPin = CUA_DRIVER_PINS[target],
  licensePins: Record<string, BuildDownloadPin> = CUA_DRIVER_LICENSE_PINS,
): boolean {
  let recorded: Partial<CuaRuntimeStamp> | undefined
  try { recorded = JSON.parse(readFileSync(stamp, "utf8")) } catch { return false }
  if (recorded?.archive !== pin.archive.sha256 || checkCuaRuntime(dir, target).length > 0) return false
  for (const name of cuaDriverRuntimeFiles(platformOf(target))) {
    const expected = licensePins[name]?.sha256 ?? recorded.files?.[name]
    if (!expected || recorded.files?.[name] !== expected || sha256(join(dir, name)) !== expected) return false
  }
  return true
}

export async function buildCuaRuntime(options: { target?: CuaTarget; root?: string } = {}): Promise<{ dir: string; reused: boolean }> {
  const target = options.target ?? hostTarget()
  if (!target) throw new Error(`the bundled cua-driver builds on darwin-arm64 or win32-x64 hosts, not ${process.platform}-${process.arch}`)
  const pin = CUA_DRIVER_PINS[target]
  const dir = cuaDriverBuildDir(target, options.root)
  const stamp = `${dir}.stamp`
  const reused = cuaRuntimeReusable(dir, target, stamp, pin)
  if (!reused) {
    const archive = (await downloadBuildAsset({ component: "cua-driver", pin: pin.archive })).path
    const licenses: Record<string, string> = {}
    for (const name of CUA_DRIVER_LICENSE_FILES)
      licenses[name] = (await downloadBuildAsset({ component: "cua-driver-license", pin: CUA_DRIVER_LICENSE_PINS[name] })).path
    installCuaDriver({ target, archive, pin, licenses, dir })
    writeCuaRuntimeStamp(dir, target, stamp, pin)
  }
  const problems = checkCuaRuntime(dir, target)
  if (problems.length) throw new Error(problems.join("\n"))
  console.log(`[codepuppy:cua-driver] ${target}: cua-driver ${CUA_DRIVER_VERSION} (sha256 ${pin.archive.sha256.slice(0, 12)}…)${reused ? " [reused]" : ""} at ${dir}`)
  return { dir, reused }
}

/** 本机能构建的目标:mac(universal 二进制含 arm64 片)与 Windows x64;其余主机不出包。 */
function hostTarget(): CuaTarget | undefined {
  if (process.platform === "darwin") return "darwin-arm64"
  if (process.platform === "win32" && process.arch === "x64") return "win32-x64"
  return undefined
}

/** Windows 用系统自带的 bsdtar(%SystemRoot%\System32\tar.exe,能读 zip);PATH 上的 Git GNU tar 读不了 zip。 */
function tarRun(args: string[]) {
  const tar = process.platform === "win32" ? join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe") : "tar"
  const result = spawnSync(tar, args, { encoding: "utf8", stdio: "pipe", maxBuffer: 64 * 1024 * 1024 })
  if (result.status !== 0) throw new Error(`${tar} ${args.join(" ")} exited ${result.status ?? result.signal}:\n${result.stderr || result.error?.message || ""}`)
  return result.stdout
}

function sha256(file: string) {
  return createHash("sha256").update(readFileSync(file)).digest("hex")
}

if (import.meta.main) {
  if (!hostTarget()) console.log(`[codepuppy:cua-driver] skipped on ${process.platform}-${process.arch} — the bundled cua-driver ships in darwin-arm64 and win32-x64 packages only`)
  else await buildCuaRuntime()
}
