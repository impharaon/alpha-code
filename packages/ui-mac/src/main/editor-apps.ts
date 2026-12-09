// 「打开文件用」(#2000):本机装了哪些编辑器(按 bundle id 认),以及按设置把代码 / 文本文件交给它打开。
// 只在 macOS 上有编辑器可选;别的平台、没设、设的编辑器已经卸了或打开失败 ⇒ 系统默认程序打开(shell.openPath)。
import { EDITOR_APPS, isEditorBundleId, type InstalledEditor } from "../shared/editor-apps"
import { createAppBundles, run, type Run } from "./app-bundles"

export type EditorAppsDeps = {
  platform?: NodeJS.Platform
  run?: Run
  exists?: (path: string) => boolean
  home?: string
  /** 应用图标(data URL);取不到 ⇒ undefined。 */
  icon?: (appPath: string) => Promise<string | undefined>
}

/** 本机装了的编辑器,按 `EDITOR_APPS` 的顺序;先问 Spotlight,问不到再看默认安装位置,都以 .app 自己写的 bundle id 为准。 */
export async function installedEditors(deps: EditorAppsDeps = {}): Promise<InstalledEditor[]> {
  if ((deps.platform ?? process.platform) !== "darwin") return []
  const bundles = createAppBundles({ run: deps.run ?? run, ...(deps.exists ? { exists: deps.exists } : {}), ...(deps.home ? { home: deps.home } : {}) })
  const found = await Promise.all(
    EDITOR_APPS.map(async (app): Promise<InstalledEditor | undefined> => {
      const [path] = await bundles.installedApps(app.bundleId, [app.appName])
      if (!path) return undefined
      const icon = await deps.icon?.(path).catch(() => undefined)
      return { bundleId: app.bundleId, name: app.name, ...(icon ? { icon } : {}) }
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
