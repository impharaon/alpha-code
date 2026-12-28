import type { PinnedFiles } from "../../../util/src/codepuppy-pinned-files"

/** Same acceptance rules as domestic-cloud-connectivity §4.11.1's relay parser. */
export function parsePinnedFiles(value: unknown): PinnedFiles {
  const record = (input: unknown): input is Record<string, unknown> => !!input && typeof input === "object" && !Array.isArray(input)
  const require = (ok: unknown, detail: string) => { if (!ok) throw new Error(`invalid pinned files: ${detail}`) }
  require(record(value) && value.schemaVersion === 1 && Array.isArray(value.files), "schema")
  const manifest = value as PinnedFiles
  const ids = new Set<string>()
  const paths = new Set<string>()
  for (const file of manifest.files) {
    require(record(file) && (["id", "family", "target", "version", "originUrl", "sha256", "provenanceUrl"] as const).every((key) => typeof file[key] === "string" && file[key]), "file fields")
    require(["python", "libreoffice", "speech-model", "ocr-model", "ffmpeg"].includes(file.family) && ["darwin-arm64", "win32-x64", "any"].includes(file.target), "family/target")
    require(file.id.startsWith(`${file.family}/${file.target}/`) && !ids.has(file.id), "id")
    require(!/^(latest|main|master|head)$/i.test(file.version) && !/[~^*<>=]/.test(file.version), "version")
    require(/^[0-9a-f]{64}$/.test(file.sha256) && Number.isSafeInteger(file.bytes) && file.bytes > 0, "file identity")
    const match = /^https:\/\/github\.com\/([^/]+)\/([^/]+)\/releases\/download\/([^/]+)\/([^/]+)$/.exec(file.originUrl)
    require(match && !/[?#]/.test(file.originUrl), "origin")
    const segments = match!.slice(1).map((segment) => {
      const decoded = decodeURIComponent(segment)
      const twice = decodeURIComponent(decoded.replace(/%(?![0-9a-f]{2})/gi, "%25"))
      require([decoded, twice].every((part) => part && part !== "." && part !== ".." && !/[/\\\x00-\x1f\x7f]/.test(part)), "asset segment")
      require(encodeURIComponent(decoded).replace(/[!'()*]/g, (char) => `%${char.charCodeAt(0).toString(16).toUpperCase()}`) === segment, "origin encoding")
      return decoded
    })
    const path = JSON.stringify(segments)
    require(!paths.has(path), "conflicting asset path")
    ids.add(file.id)
    paths.add(path)
  }
  return manifest
}
