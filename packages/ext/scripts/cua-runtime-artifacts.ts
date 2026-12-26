// The computer driver both packages carry (DESIGN-computer-use §4.2 / §6): what its folder may hold, how it is signed, and the digest of
// it in the first-party declaration. `build-cua-runtime.ts` fetches it.
import { createHash } from "node:crypto"
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs"
import { join, resolve } from "node:path"
import { videoBinaryTarget, type LauncherPlatform } from "../host/shared/binary-target.ts"
import { COMPUTER_USE_DECLARATION_ID, CUA_DRIVER_RESOURCE_DIR, cuaDriverExecutable, cuaDriverResourcePath, cuaDriverRuntimeFiles } from "../host/shared/computer-use-service.ts"

export type CuaTarget = LauncherPlatform
export const platformOf = (target: CuaTarget) => (target === "win32-x64" ? "win32" : "darwin")
export const sha256 = (file: string) => createHash("sha256").update(readFileSync(file)).digest("hex")

/** 扩展(AGPL 的 cua-perception)一律不许出现在随包运行时里,任何名字带它的成员或文件都拒。 */
export const PERCEPTION = /perception/i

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
