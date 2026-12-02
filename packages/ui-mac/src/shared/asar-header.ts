// Pure asar header parser (pickle: [u32 payloadSize][u32 stringSize][JSON]). Node builtins only, so both the
// release SBOM (src/main/release-sbom.ts) and the build checkers (scripts/target-arch.ts) consume one parser (#1882).

type AsarEntry = { offset: number; size: number; unpacked: boolean }

/** 解析 asar header,返回 filePath → 条目(offset 相对内容区起点)。 */
export function parseAsarHeader(buf: Buffer): { entries: Map<string, AsarEntry>; contentOffset: number } {
  if (buf.length < 16) throw new Error("asar: file too small")
  if (buf.readUInt32LE(0) !== 4) throw new Error("asar: bad size pickle")
  const headerSize = buf.readUInt32LE(4)
  if (buf.length < 8 + headerSize) throw new Error("asar: truncated header")
  const stringSize = buf.readUInt32LE(12)
  if (stringSize + 8 > headerSize) throw new Error("asar: bad header pickle")
  const json = buf.subarray(16, 16 + stringSize).toString("utf8")
  const root = JSON.parse(json) as unknown

  const entries = new Map<string, AsarEntry>()
  const walk = (node: unknown, prefix: string) => {
    if (!node || typeof node !== "object") return
    const files = (node as { files?: Record<string, unknown> }).files
    if (!files) return
    for (const [name, child] of Object.entries(files)) {
      const p = prefix ? `${prefix}/${name}` : name
      const c = child as { files?: unknown; size?: number; offset?: string; unpacked?: boolean; link?: string }
      if (c.files) walk(c, p)
      else if (c.link === undefined && typeof c.size === "number")
        entries.set(p, {
          offset: c.offset !== undefined ? Number(c.offset) : -1,
          size: c.size,
          unpacked: c.unpacked === true,
        })
    }
  }
  walk(root, "")
  return { entries, contentOffset: 8 + headerSize }
}
