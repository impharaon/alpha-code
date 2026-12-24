// Custom-provider IPC (main process). Privileged ops the renderer can't do itself: persist a custom
// provider (key → alpha's encrypted keychain store, definition → the `#1391` truth file
// `<appData>/codepuppy-state/custom-providers/<env>.json`, never a config file; provider-lifecycle),
// probe connectivity with a 1-token chat (provider-test), and remove one. Keys flow
// through the main process only — no IPC channel ever returns a key value (REQ-226 AC3).

import { ipcMain, type IpcMainInvokeEvent } from "electron"
import type { ProviderInput, ProviderTestInput } from "../../../ext/host/shared/codepuppy-model-types"
import { getProviderKeyStatus } from "./codepuppy-provider-status"
import { getByokKey, removeByokKey } from "./codepuppy-byok-keys"
import { byokAdapter } from "../../../ext/host/main/byok-adapters"
import { readCustomProviderRecords } from "./custom-provider-records"
import { persistProviderAndRefresh, removeProviderAndRefresh, setProviderKeyAndRetireLegacyKey } from "./provider-lifecycle"
import { testProvider, testSavedProvider } from "./provider-test"

export function registerProviderIpcHandlers() {
  ipcMain.handle("providers-add", (_event: IpcMainInvokeEvent, input: ProviderInput) =>
    persistProviderAndRefresh(input),
  )
  ipcMain.handle("providers-test", (_event: IpcMainInvokeEvent, input: ProviderTestInput) => testProvider(input))
  // 设置页每行「测试」:只收 id 与模型名,地址与密钥都由 main 按 id 自己取(见 testSavedProvider)。
  ipcMain.handle("providers-test-saved", (_event: IpcMainInvokeEvent, id: string, model: string) =>
    testSavedProvider(String(id), typeof model === "string" ? model : "", {
      adapter: byokAdapter,
      custom: (target) => readCustomProviderRecords().find((record) => record.id === target),
      storedKey: getByokKey,
      env: (name) => process.env[name] || undefined,
    }),
  )
  // 设置页「自带密钥」列出用户自己接入的服务(名称、接口类型、地址、模型);不含任何密钥。
  ipcMain.handle("providers-list-custom", () =>
    readCustomProviderRecords().map(({ id, name, compat, baseURL, models }) => ({ id, name, compat, baseURL, models: [...models] })),
  )
  // Read-only key-state for the picker's "需 Key / 已配置 / 需重填" gating. No secrets cross the boundary —
  // only { configured, source, hint(last4) } per provider id.
  ipcMain.handle("providers-key-status", () => getProviderKeyStatus())
  // Store / drop a catalog BYOK provider's key in alpha's encrypted keychain (codepuppy-byok-keys).
  // Applies on the next sidecar (re)fork: keychain → keyEnv → {file:} ref in the injected BYOK node.
  // Re-entering a key also retires a pre-#1343 plaintext `options.apiKey` leaf for that id — only that leaf,
  // from whichever provider read path carries it (R1 finding 1 / R2 blocker).
  ipcMain.handle("providers-set-key", (_event: IpcMainInvokeEvent, id: string, key: string) =>
    setProviderKeyAndRetireLegacyKey(id, key),
  )
  ipcMain.handle("providers-remove-key", (_event: IpcMainInvokeEvent, id: string) => removeByokKey(id))
  // Remove a provider: its key from the keychain store FIRST, then its record from the truth file (REQ-226
  // baseline §2.1 步骤 8; `#1392`), then one respawn so the {file:} channel sweeps the key file. Env keys untouched.
  ipcMain.handle("providers-remove", (_event: IpcMainInvokeEvent, id: string) => removeProviderAndRefresh(id))
}
