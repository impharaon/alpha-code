// MCP 2026 design §4.6 / BR-06. Raw MCP icons stop here; the renderer only ever sees SafeIcon.
// Only inline raster bytes pass: no URL is fetched (http(s), file:, ...), so an icon can never cause
// network egress or carry a credential. Active formats (SVG) are dropped rather than inserted.
// Anything that fails validation drops that one icon only; the tool/resource stays usable.

export type SafeIconMime = "image/png" | "image/jpeg" | "image/webp" | "image/gif"
export type SafeIcon = { src: string; mimeType: SafeIconMime; sizes?: string[]; theme?: "light" | "dark" }

const SIGNATURES: Record<SafeIconMime, (bytes: Uint8Array) => boolean> = {
  "image/png": (b) => starts(b, [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
  "image/jpeg": (b) => starts(b, [0xff, 0xd8, 0xff]),
  "image/gif": (b) => ascii(b, 0, "GIF87a") || ascii(b, 0, "GIF89a"),
  "image/webp": (b) => ascii(b, 0, "RIFF") && ascii(b, 8, "WEBP"),
}
const DATA_URI = /^data:(image\/(?:png|jpeg|webp|gif));base64,([A-Za-z0-9+/]*={0,2})$/
const SIZE = /^(?:any|[1-9]\d{0,4}x[1-9]\d{0,4})$/

export function resolveMcpIcons(input: { serverKey: string; icons: unknown }): SafeIcon[] {
  if (!Array.isArray(input.icons)) return []
  const out: SafeIcon[] = []
  for (const icon of input.icons) {
    const safe = resolveIcon(icon)
    if (safe) out.push(safe)
  }
  return out
}

function resolveIcon(icon: unknown): SafeIcon | undefined {
  if (!icon || typeof icon !== "object") return undefined
  const { src, mimeType, sizes, theme } = icon as Record<string, unknown>
  if (typeof src !== "string") return undefined
  const match = DATA_URI.exec(src)
  if (!match) return undefined
  const mime = match[1] as SafeIconMime
  // A declared mimeType that disagrees with the payload is not trusted either way.
  if (mimeType !== undefined && mimeType !== mime) return undefined
  const bytes = decode(match[2]!)
  if (!bytes || !SIGNATURES[mime](bytes)) return undefined
  const safe: SafeIcon = { src, mimeType: mime }
  if (Array.isArray(sizes)) {
    const valid = sizes.filter((size): size is string => typeof size === "string" && SIZE.test(size))
    if (valid.length) safe.sizes = valid
  }
  if (theme === "light" || theme === "dark") safe.theme = theme
  return safe
}

function decode(base64: string): Uint8Array | undefined {
  if (base64.length === 0 || base64.length % 4 !== 0) return undefined
  try {
    const binary = atob(base64)
    return Uint8Array.from(binary, (char) => char.charCodeAt(0))
  } catch {
    return undefined
  }
}

function starts(bytes: Uint8Array, prefix: number[]) {
  return bytes.length >= prefix.length && prefix.every((value, index) => bytes[index] === value)
}

function ascii(bytes: Uint8Array, offset: number, text: string) {
  return bytes.length >= offset + text.length && [...text].every((char, index) => bytes[offset + index] === char.charCodeAt(0))
}
