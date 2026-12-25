// What the services both packages carry are checked with: the programs of a folder, and whether each runs on the machine the
// package is for. Read from the files themselves, without `file` or `lipo`, so the checks run anywhere.
import fs from "node:fs"
import path from "node:path"
import { machOArchs } from "../host/shared/binary-target.ts"
import { officePythonPath } from "../host/shared/document-build-paths.ts"

export const TARGET_ARCH_ENV = "CODEPUPPY_TARGET_ARCH"

export type TargetArch = "arm64" | "x64"
export const SUPPORTED_ARCHS: readonly TargetArch[] = ["arm64", "x64"]

/** 目标架构:显式 env 优先;缺省 = 宿主架构。非法值直接抛(不静默回落 —— 回落就是本票要修的缺陷)。 */
export function resolveTargetArch(env: Record<string, string | undefined> = process.env, hostArch: string = process.arch): TargetArch {
  const raw = env[TARGET_ARCH_ENV]?.trim()
  const arch = raw ? raw : hostArch
  if (!(SUPPORTED_ARCHS as readonly string[]).includes(arch)) {
    throw new Error(
      raw
        ? `${TARGET_ARCH_ENV}=${raw} 不受支持(只接受 ${SUPPORTED_ARCHS.join(" | ")})`
        : `宿主架构 ${hostArch} 不受支持;请显式设置 ${TARGET_ARCH_ENV}=${SUPPORTED_ARCHS.join("|")}`,
    )
  }
  return arch as TargetArch
}

/** Every file below `dir`. A link is left out: what it leads to is there itself. */
export function filesOf(dir: string, out: string[] = []): string[] {
  for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, e.name)
    if (e.isDirectory()) filesOf(p, out)
    else if (e.isFile()) out.push(p)
  }
  return out
}

/** The first bytes of `file`, where its kind and its processors stand. */
export function readHead(file: string): Uint8Array {
  const fd = fs.openSync(file, "r")
  try {
    const buf = Buffer.alloc(4096)
    const n = fs.readSync(fd, buf, 0, buf.length, 0)
    return buf.subarray(0, n)
  } finally {
    fs.closeSync(fd)
  }
}

/**
 * #1564 AC5:随包 Office 运行时在、`bin/python3` 在,且目录里**每一个** Mach-O(解释器、libpython、
 * 各库的 `.so`)都含目标架构片。返回问题清单(空 = 通过)。符号链接不跟(`bin/python3` → `python3.11` 只判一次)。
 */
export function checkOfficeRuntime(dir: string, arch: TargetArch, platform: string = process.platform): string[] {
  if (!fs.existsSync(officePythonPath(dir, platform)))
    return [`${path.join(dir, "bin", "python3")} 不存在(先跑 \`${TARGET_ARCH_ENV}=${arch} bun ./scripts/build-office-runtime.ts\`)`]
  const problems: string[] = []
  if (platform === "win32") {
    const native = filesOf(dir).filter((file) => /\.(exe|dll|pyd)$/i.test(file))
    return native.flatMap((file) => {
      const bytes = fs.readFileSync(file)
      const offset = bytes.length >= 64 ? bytes.readUInt32LE(60) : 0
      return offset > 0 && offset + 6 <= bytes.length && bytes.toString("ascii", offset, offset + 4) === "PE\0\0" && bytes.readUInt16LE(offset + 4) === 0x8664 ? [] : [`${file}: expected win32-x64 PE binary`]
    })
  }
  let machO = 0
  for (const file of filesOf(dir)) {
    const archs = machOArchs(readHead(file))
    if (archs === null) continue
    machO++
    if (!archs.includes(arch)) problems.push(`office-runtime/${path.relative(dir, file)} 只含 [${archs.join(", ")}],缺 ${arch}`)
  }
  if (machO === 0) problems.push(`${dir} 里没有任何 Mach-O 文件`)
  return problems
}

/**
 * §4.8:打好的包里随包 ripgrep(`<Resources>/ripgrep/rg`)是必需的可执行文件 —— 在、带执行位、含目标架构片。
 * 缺了它应用照样能跑(引擎退回自己的下载路径),所以打包时就拦,而不是等国内用户第一次搜索失败。返回问题清单(空 = 通过)。
 */
export function checkBundledRipgrep(resourcesDir: string, arch: TargetArch): string[] {
  const file = path.join(resourcesDir, "ripgrep", "rg")
  if (!fs.existsSync(file)) return ["ripgrep/rg 不存在(搜索工具随包的 ripgrep)"]
  if ((fs.statSync(file).mode & 0o111) === 0) return ["ripgrep/rg 没有执行位"]
  const archs = machOArchs(readHead(file))
  if (archs === null) return ["ripgrep/rg 不是 Mach-O 文件"]
  if (!archs.includes(arch)) return [`ripgrep/rg 只含 [${archs.join(", ")}],缺 ${arch}`]
  return []
}
