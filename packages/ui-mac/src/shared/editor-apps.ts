// 「打开文件用」(#2000 样张 #shell-settings 常规 › 界面):在 App 里打开代码 / 文本文件时交给哪个编辑器。
// 设置里存编辑器的 bundle id(空串 = 系统默认);main 按 bundle id 找本机装了哪些、按它打开。Office / PDF / 图片 / 影音不受影响。

export type EditorApp = { bundleId: string; name: string; /** 默认安装位置里的 .app 名(Spotlight 关着时按它找)。 */ appName: string }

export const EDITOR_APPS: readonly EditorApp[] = [
  { bundleId: "com.microsoft.VSCode", name: "Visual Studio Code", appName: "Visual Studio Code" },
  { bundleId: "com.todesktop.230313mzl4w4u92", name: "Cursor", appName: "Cursor" },
  { bundleId: "dev.zed.Zed", name: "Zed", appName: "Zed" },
  { bundleId: "com.sublimetext.4", name: "Sublime Text", appName: "Sublime Text" },
  { bundleId: "com.apple.dt.Xcode", name: "Xcode", appName: "Xcode" },
  { bundleId: "com.jetbrains.intellij", name: "IntelliJ IDEA", appName: "IntelliJ IDEA" },
  { bundleId: "com.jetbrains.WebStorm", name: "WebStorm", appName: "WebStorm" },
  { bundleId: "com.jetbrains.pycharm", name: "PyCharm", appName: "PyCharm" },
]

export const isEditorBundleId = (value: unknown): value is string => typeof value === "string" && EDITOR_APPS.some((app) => app.bundleId === value)

/** 本机装了的编辑器;`icon` 是它自己的应用图标(data URL),取不到就没有。 */
export type InstalledEditor = { bundleId: string; name: string; icon?: string }
