import { createHash } from "node:crypto"
import { chmodSync, copyFileSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs"
import path from "node:path"
import { fileURLToPath } from "node:url"

/**
 * The packaged `Resources/cua-driver/` tree for pack-stage fixtures: a captured target header as the executable (never run),
 * the two license file names, and the first-party declaration digest that matches it (what afterPack/afterSign compare).
 */
export function writeCuaRuntimeFixture(resources: string, target: "darwin-arm64" | "win32-x64") {
  const directory = path.join(resources, "cua-driver")
  mkdirSync(directory, { recursive: true })
  const executable = target === "win32-x64" ? "cua-driver.exe" : "cua-driver"
  copyFileSync(path.join(fileURLToPath(new URL(".", import.meta.url)), "..", "video", "native-headers", `${target}.bin`), path.join(directory, executable))
  chmodSync(path.join(directory, executable), 0o755)
  for (const name of ["LICENSE", "THIRD_PARTY_NOTICES.md"]) writeFileSync(path.join(directory, name), `${name} fixture\n`)
  const declaration = path.join(resources, "office-mcp", "tools.json")
  mkdirSync(path.dirname(declaration), { recursive: true })
  const text = existsSync(declaration) ? readFileSync(declaration, "utf8") : ""
  const manifest = text.trim() ? JSON.parse(text) : { formats: {} }
  manifest.formats["codepuppy-computer-use"] = { codeSha256: { [`cua-driver/${executable}`]: createHash("sha256").update(readFileSync(path.join(directory, executable))).digest("hex") } }
  writeFileSync(declaration, JSON.stringify(manifest))
  return directory
}
