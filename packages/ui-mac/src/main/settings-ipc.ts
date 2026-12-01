import { join } from "node:path"
import { app, ipcMain } from "electron"
import { createExtensionStorageAdapter, createSettingsAdapter } from "./settings-adapters"

import { RENDERER_SETTINGS_STORE } from "./store-keys"

export function registerSettingsIpcHandlers() {
  const settings = createSettingsAdapter(join(app.getPath("userData"), RENDERER_SETTINGS_STORE))
  const storage = createExtensionStorageAdapter(app.getPath("userData"))
  ipcMain.handle("settings-read", () => settings.read())
  ipcMain.handle("settings-validate", (_event, value: unknown) => settings.validate(value))
  ipcMain.handle("settings-write", (_event, input: unknown) => settings.write(input))
  ipcMain.handle("extension-storage-snapshot", () => storage.snapshot())
  ipcMain.handle("extension-storage-inspect", () => storage.inspect())
  ipcMain.handle("extension-storage-collect", () => storage.collect())
}
