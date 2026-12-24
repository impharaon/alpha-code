import fs from "node:fs"
import path from "node:path"
import os from "node:os"
import { execFile } from "node:child_process"
import { isExtensionName } from "../shared/extension-name"
import type { InstallTarget } from "../preload/types"
import { validGitUrl } from "./ext-import-validate"
import { resourcesRoot } from "./runtime-resources"
export { resourcesRoot } from "./runtime-resources"
import { createPluginSources, pluginSourceIdentity } from "./plugin-sources"
import { convertPluginTree } from "@codepuppy/kernel"
import { installCapturedPlugin } from "./install-from-source"
import { desktopUserDataPath } from "../../../ext/host/main/user-data-path"

const oneLine = (value: string) => value.split("\n")[0]!.trim()
function isExtensionAssetKey(
  value: string,
  directory: "skills" | "agents" | "plugins",
  extension = "",
): boolean {
  const prefix = `${directory}/`
  if (!value.startsWith(prefix) || !value.endsWith(extension)) return false
  return isExtensionName(value.slice(prefix.length, extension ? -extension.length : undefined))
}

/**
 * Read a bundled builtin skill's SKILL.md for the detail page (REQ-019 T3). Read-only, key
 * validated against the resources/skills tree, size-capped. Fails honestly when the asset isn't
 * bundled in this build (same wording as install).
 */
export function readBuiltinSkill(builtinAssetKey: string): { ok: true; content: string } | { ok: false; reason: string } {
  const isAgent = isExtensionAssetKey(builtinAssetKey, "agents", ".md")
  if (!isAgent && !isExtensionAssetKey(builtinAssetKey, "skills"))
    return { ok: false, reason: "invalid asset key" }
  const file = isAgent
    ? path.join(resourcesRoot(), builtinAssetKey)
    : path.join(resourcesRoot(), builtinAssetKey, "SKILL.md")
  try {
    if (!fs.existsSync(file)) return { ok: false, reason: "技能内容未随此版本打包" }
    if (fs.statSync(file).size > 256 * 1024) return { ok: false, reason: "SKILL.md 过大,略过预览" }
    return { ok: true, content: fs.readFileSync(file, "utf8") }
  } catch (error) {
    return { ok: false, reason: error instanceof Error ? error.message : "failed to read skill" }
  }
}


export async function cloneSkillGitToTmp(
  url: string,
): Promise<{ ok: true; srcDir: string; cleanup: () => void } | { ok: false; reason: string }> {
  if (!validGitUrl(url)) return { ok: false, reason: "仅支持 https Git 地址" }
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "codepuppy-import-git-"))
  const cleanup = () => {
    try {
      fs.rmSync(tmp, { recursive: true, force: true })
    } catch {
      /* best-effort */
    }
  }
  try {
    const gitEnv: NodeJS.ProcessEnv = { ...process.env, GIT_TERMINAL_PROMPT: "0", GIT_CONFIG_GLOBAL: os.devNull, GIT_CONFIG_SYSTEM: os.devNull }
    delete gitEnv.GIT_CONFIG_PARAMETERS
    const count = Number.parseInt(gitEnv.GIT_CONFIG_COUNT ?? "", 10)
    if (Number.isFinite(count)) for (let i = 0; i < count; i++) {
      delete gitEnv[`GIT_CONFIG_KEY_${i}`]
      delete gitEnv[`GIT_CONFIG_VALUE_${i}`]
    }
    delete gitEnv.GIT_CONFIG_COUNT
    await new Promise<void>((resolve, reject) => {
      execFile(
        "git",
        ["-c", "http.followRedirects=false", "clone", "--depth", "1", "--single-branch", "--no-tags", url, tmp],
        { timeout: 60_000, env: gitEnv },
        (err, _stdout, stderr) => (err ? reject(new Error(oneLine(String(stderr || err.message)).slice(0, 200))) : resolve()),
      )
    })
    return { ok: true, srcDir: tmp, cleanup }
  } catch (error) {
    cleanup()
    return { ok: false, reason: error instanceof Error ? error.message : "克隆失败" }
  }
}

/** Foreign skill imports use the same package writer in either scope. */
export async function importSkillFolder(directory: string, target: InstallTarget = { scope: "global" }, _origin?: string) {
  try {
    const sources = createPluginSources({ catalog: async () => [] })
    const capture = await sources.captureFolder(directory)
    const converted = await convertPluginTree(capture, pluginSourceIdentity(capture.source))
    const result = await installCapturedPlugin(desktopUserDataPath(), { ...converted, capture }, target.scope === "global" ? "global" : { project: target.projectDir })
    return result.ok ? { ok: true as const, name: result.displayName } : { ok: false as const, reason: result.detail }
  } catch (cause) { return { ok: false as const, reason: cause instanceof Error ? cause.message : "Skill source could not be installed" } }
}
