// Build-output layout of the document assets and the Office runtime. No runtime imports: the bundled-runtime manifest and
// the build checkers read it (#1882); host/shared/document-resources.ts re-exports it for runtime callers.
import { join } from "node:path"
import { officeRuntimePython } from "../../../util/src/codepuppy-office-layout.ts"

export const DOCUMENT_ASSET_BUILD_DIR = join("native", "document-assets", "build")
export const OFFICE_RUNTIME_BUILD_DIR = join("native", "office-runtime", "build")

export function officePythonPath(runtimeRoot: string, platform: string) {
  if (platform !== "darwin" && platform !== "win32") throw new Error(`unsupported Office platform: ${platform}`)
  return join(runtimeRoot, ...officeRuntimePython(platform).split("/"))
}
