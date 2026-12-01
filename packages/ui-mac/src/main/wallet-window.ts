// 应用内钱包窗口。充值页是门户网站，不是桌面里的支付 SDK：这个窗口没有 preload，
// 因此页面碰不到应用桥。桌面持有的登录凭证不会写进这个窗口的 cookie，用户往往要在页面里再登录一次。
// 付款结果也不会回调进应用；关闭窗口后回到主窗口时，账户面板按已有的「打开过充值页」规则重取余额。
import { BrowserWindow } from "electron"

let current: BrowserWindow | undefined

/** 只放行 http(s)。付款跳到第三方收银台时仍留在这个窗口里，不把应用桥带过去。 */
export function walletNavigationAllowed(url: string): boolean {
  try {
    const protocol = new URL(url).protocol
    return protocol === "https:" || protocol === "http:"
  } catch {
    return false
  }
}

export function openWalletWindow(url: string): void {
  if (!walletNavigationAllowed(url)) return
  const existing = current
  if (existing && !existing.isDestroyed()) {
    void existing.loadURL(url)
    if (existing.isMinimized()) existing.restore()
    existing.show()
    existing.focus()
    return
  }
  const win = new BrowserWindow({
    width: 440,
    height: 760,
    minWidth: 380,
    minHeight: 560,
    title: "Code Puppy",
    autoHideMenuBar: true,
    backgroundColor: "#ffffff",
    webPreferences: {
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      // 与主窗口同一条禁令：这个窗口不许再嵌 webview。
      webviewTag: false,
    },
  })
  current = win
  win.on("closed", () => {
    if (current === win) current = undefined
  })
  // 新窗口一律折回这一页：付款站点的弹窗没有应用桥，也不另开一个带 preload 的窗口。
  win.webContents.setWindowOpenHandler(({ url: next }) => {
    if (walletNavigationAllowed(next)) void win.loadURL(next)
    return { action: "deny" }
  })
  win.webContents.on("will-navigate", (event, next) => {
    if (walletNavigationAllowed(next)) return
    event.preventDefault()
  })
  void win.loadURL(url)
}
