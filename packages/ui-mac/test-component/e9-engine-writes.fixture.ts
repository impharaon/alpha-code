// Test fixture (#1804 D19): server's engineWrites over a real E9 profile — the project folder is a workspace and holds a
// protected config location (`<project>/opencode`). Rendered by production renderProcessFenceProfile, parsed back by the
// production parser, judged by the production fenceAllowsWriteAt; nothing here restates a rule.
import { mkdtempSync, realpathSync } from "node:fs"
import { tmpdir } from "node:os"
import { join } from "node:path"
import type { EngineWrites } from "../src/main/document-chromium"
import { fenceAllowsWriteAt } from "../src/main/process-fence-plan"
import { fenceRealpath, processFenceRulesCover, processFenceWriteRules, renderProcessFenceProfile } from "../../ext/host/main/process-fence-profile"

export function e9EngineWrites(project: string): {
  writes: EngineWrites
  covers: (path: string, kind: "directory" | "file") => boolean
  protectedDir: string
  aux: string
} {
  const aux = realpathSync(mkdtempSync(join(tmpdir(), "e9-aux-")))
  const protectedDir = join(project, "opencode")
  const rules = processFenceWriteRules(
    renderProcessFenceProfile({
      workspaces: [project],
      codepuppyGlobalRoot: join(aux, "state", "env", "dev"),
      userDataPath: join(aux, "userData"),
      stateHome: join(aux, "userData"),
      roots: { home: join(aux, "home"), dataHome: join(aux, "data"), cacheHome: join(aux, "cache"), configHome: join(aux, "config") },
      egressProxyPort: 4443,
      configFence: [{ kind: "subpath", path: protectedDir }],
      homebrewFence: [],
      credentialStores: [],
    }),
  )
  const covers = (path: string, kind: "directory" | "file") => processFenceRulesCover(rules, path, kind)
  return { writes: (path, kind) => fenceAllowsWriteAt(covers, path, kind, (p) => fenceRealpath(p)), covers, protectedDir, aux }
}
