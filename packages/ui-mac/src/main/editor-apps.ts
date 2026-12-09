// 「打开文件用」(#2000):本机装了哪些编辑器(按 bundle id 认),以及按设置把代码 / 文本文件交给它打开。
// 只在 macOS 上有编辑器可选;别的平台、没设、设的编辑器已经卸了或打开失败 ⇒ 系统默认程序打开(shell.openPath)。
import { execFile } from "node:child_process"
import { existsSync } from "node:fs"
import { homedir } from "node:os"
import { join } from "node:path"
import { EDITOR_APPS, isEditorBundleId, type InstalledEditor } from "../shared/editor-apps"

type Run = (command: string, args: string[]) => Promise<string>

const run: Run = (command, args) =>
  new Promise((resolve, reject) => execFile(command, args, { timeout: 5_000 }, (error, stdout) => (error ? reject(error) : resolve(String(stdout)))))

export type EditorAppsDeps = {
  platform?: NodeJS.Platform
  run?: Run
  exists?: (path: string) => boolean
  home?: string
  /** 应用图标(data URL);取不到 ⇒ undefined。 */
  icon?: (appPath: string) => Promise<string | undefined>
}

async function bundleIdOf(appPath: string, exec: Run): Promise<string | undefined> {
  try {
    return (await exec("/usr/bin/plutil", ["-extract", "CFBundleIdentifier", "raw", "-o", "-", join(appPath, "Contents", "Info.plist")])).trim()
  } catch {
    return undefined
  }
}

/** 本机装了的编辑器,按 `EDITOR_APPS` 的顺序;先问 Spotlight,问不到再看默认安装位置,都以 .app 自己写的 bundle id 为准。 */
export async function installedEditors(deps: EditorAppsDeps = {}): Promise<InstalledEditor[]> {
  if ((deps.platform ?? process.platform) !== "darwin") return []
  const exec = deps.run ?? run
  const exists = deps.exists ?? existsSync
  const home = deps.home ?? homedir()
  const found = await Promise.all(
    EDITOR_APPS.map(async (app): Promise<InstalledEditor | undefined> => {
      const spotlight = await exec("/usr/bin/mdfind", [`kMDItemCFBundleIdentifier == "${app.bundleId}"`]).catch(() => "")
      const candidates = [
        ...spotlight.split("\n").map((line) => line.trim()).filter((line) => line.endsWith(".app")),
        ...[`/Applications/${app.appName}.app`, join(home, "Applications", `${app.appName}.app`)].filter((path) => exists(path)),
      ]
      for (const path of candidates) {
        if ((await bundleIdOf(path, exec)) !== app.bundleId) continue
        const icon = await deps.icon?.(path).catch(() => undefined)
        return { bundleId: app.bundleId, name: app.name, ...(icon ? { icon } : {}) }
      }
      return undefined
    }),
  )
  return found.filter((editor): editor is InstalledEditor => !!editor)
}

/**
 * 按「打开文件用」打开一个代码 / 文本文件(调用方已过路径守卫)。设了编辑器 ⇒ `open -b <bundle id>`;没设、不是 macOS、
 * 或者打不开(编辑器卸了) ⇒ 系统默认程序。
 */
export async function openTextFile(
  file: string,
  deps: { editor: () => string | undefined; openPath: (file: string) => Promise<string>; platform?: NodeJS.Platform; run?: Run },
): Promise<void> {
  const editor = deps.editor()
  if ((deps.platform ?? process.platform) === "darwin" && isEditorBundleId(editor)) {
    try {
      await (deps.run ?? run)("/usr/bin/open", ["-b", editor, file])
      return
    } catch {
      /* 编辑器不在了:落到系统默认。 */
    }
  }
  await deps.openPath(file)
}
