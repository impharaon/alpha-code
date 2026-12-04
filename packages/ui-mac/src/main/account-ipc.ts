// alpha account IPC (main process). Mirrors ext-ipc.ts: thin handlers reading the account summary /
// transactions from the in-region account-server using the main-held JWT (codepuppy-account.ts). The
// renderer receives only the resolved data, never the token.

import { ipcMain, type IpcMainInvokeEvent } from "electron"
import { fetchAccountSummary, fetchDailyUsage, fetchTransactions } from "./codepuppy-account"

export function registerAccountIpcHandlers() {
  ipcMain.handle("account-summary", () => fetchAccountSummary())
  ipcMain.handle("account-transactions", (_event: IpcMainInvokeEvent, limit?: number) => fetchTransactions(limit))
  // §4.6 dailyUsage:只接受 7(契约只开放近 7 日)。
  ipcMain.handle("account-daily-usage", (_event: IpcMainInvokeEvent, days: unknown) => (days === 7 ? fetchDailyUsage(7) : { error: "invalid-request" }))
}
