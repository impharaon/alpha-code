import { join } from "node:path"
import { app, ipcMain } from "electron"
import { createExtensionStorageAdapter, createSettingsAdapter } from "./settings-adapters"
import { engineStoragePaths } from "./engine-paths"
import { storageUsage } from "./storage-usage"
import { layoutPaths } from "../../../ext/host/main/user-data-layout"

import { RENDERER_SETTINGS_STORE } from "./store-keys"

const written = new Set<() => void>()
/** 设置写进去(值真的变了)之后通知;返回退订。记忆带入开关靠它重渲带入的那份文件。 */
export function onSettingsWritten(listener: () => void): () => void {
  written.add(listener)
  return () => written.delete(listener)
}

/** main 里读当前设置(读不到 / 损坏 ⇒ undefined,调用方按默认处理)。 */
export function readSettingsValue() {
  try {
    const result = createSettingsAdapter(join(app.getPath("userData"), RENDERER_SETTINGS_STORE)).read()
    return result.ok ? result.value : undefined
  } catch {
    return undefined
  }
}

export function registerSettingsIpcHandlers() {
  const settings = createSettingsAdapter(join(app.getPath("userData"), RENDERER_SETTINGS_STORE))
  const storage = createExtensionStorageAdapter(app.getPath("userData"))
  ipcMain.handle("settings-read", () => settings.read())
  ipcMain.handle("settings-validate", (_event, value: unknown) => settings.validate(value))
  ipcMain.handle("settings-write", (_event, input: unknown) => {
    const result = settings.write(input)
    if (result.ok && result.changed) for (const listener of written) listener()
    return result
  })
  ipcMain.handle("extension-storage-snapshot", () => storage.snapshot())
  ipcMain.handle("extension-storage-inspect", () => storage.inspect())
  ipcMain.handle("extension-storage-collect", () => storage.collect())
  ipcMain.handle("storage-usage", () => {
    const layout = layoutPaths(app.getPath("userData"))
    const engine = engineStoragePaths()
    return storageUsage({
      sessions: [engine.dataHome],
      extensions: [layout.packages, layout.runtime, layout.runtimes, layout.connectors],
      cache: [layout.cache, engine.cacheHome],
      backups: [layout.backups],
    })
  })
}
