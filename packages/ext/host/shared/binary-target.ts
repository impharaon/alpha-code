type TargetArch = "arm64" | "x64"
export type LauncherPlatform = "darwin-arm64" | "win32-x64"

const CPU_TYPE: Record<number, TargetArch> = { 0x01000007: "x64", 0x0100000c: "arm64" }

/** 返回 Mach-O 文件包含的架构片;不是 Mach-O 返回 null。未知 cpu 记为 `cpu:0x…`。 */
export function machOArchs(bytes: Uint8Array): string[] | null {
  if (bytes.length < 8) return null
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const name = (cpu: number) => CPU_TYPE[cpu] ?? `cpu:0x${cpu.toString(16)}`
  const be = view.getUint32(0, false)
  // 64 位瘦文件(小端 0xfeedfacf)/ 32 位瘦文件(0xfeedface)
  if (be === 0xcffaedfe || be === 0xcefaedfe) return [name(view.getUint32(4, true))]
  // fat(大端 0xcafebabe,条目 20 字节)/ fat64(0xcafebabf,条目 32 字节)
  if (be === 0xcafebabe || be === 0xcafebabf) {
    const n = view.getUint32(4, false)
    const stride = be === 0xcafebabe ? 20 : 32
    if (n === 0 || n > 16 || bytes.length < 8 + n * stride) return null
    const out: string[] = []
    for (let i = 0; i < n; i++) out.push(name(view.getUint32(8 + i * stride, false)))
    return out
  }
  return null
}


export function videoBinaryTarget(data: Uint8Array): LauncherPlatform | undefined {
  if (machOArchs(data)?.includes("arm64")) return "darwin-arm64"
  if (data.length < 64) return undefined
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength)
  const pe = view.getUint32(60, true)
  if (
    data[0] === 0x4d &&
    data[1] === 0x5a &&
    pe <= data.length - 6 &&
    view.getUint32(pe, true) === 0x00004550 &&
    view.getUint16(pe + 4, true) === 0x8664
  )
    return "win32-x64"
  return undefined
}

