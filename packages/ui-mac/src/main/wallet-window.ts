// 应用内钱包窗口。充值页是门户网站，不是桌面里的支付 SDK：这个窗口没有 preload，
// 因此页面碰不到应用桥。桌面持有的登录凭证不会写进这个窗口的 cookie，用户往往要在页面里再登录一次。
// 付款结果也不会回调进应用；关闭窗口后回到主窗口时，账户面板按已有的「打开过充值页」规则重取余额。
import { BrowserWindow, shell, type Event } from "electron"
import { resolveEndpoints } from "./codepuppy-endpoints"

let current: BrowserWindow | undefined

/** 只在 S13 配置的网站同源内导航；HTTP 仅供配置为回环地址的开发网站使用。 */
function walletNavigationAllowed(url: string): boolean {
  try {
    const allowed = new URL(resolveEndpoints().web)
    const target = new URL(url)
    const loopback = allowed.hostname === "localhost" || allowed.hostname === "127.0.0.1"
    return (
      target.origin === allowed.origin &&
      (target.protocol === "https:" || (target.protocol === "http:" && loopback))
    )
  } catch {
    return false
  }
}

function externalize(url: string): void {
  try {
    const protocol = new URL(url).protocol
    if (protocol === "https:" || protocol === "http:") void shell.openExternal(url)
  } catch {
    /* ignore unparseable */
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
      partition: "persist:codepuppy-wallet",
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
  // 同源弹窗折回钱包页；第三方支付站点交给系统浏览器。
  win.webContents.setWindowOpenHandler(({ url: next }) => {
    if (walletNavigationAllowed(next)) {
      void win.loadURL(next)
      return { action: "deny" }
    }
    externalize(next)
    return { action: "deny" }
  })
  const navigate = (event: Event, next: string) => {
    if (walletNavigationAllowed(next)) return
    event.preventDefault()
    externalize(next)
  }
  win.webContents.on("will-navigate", navigate)
  win.webContents.on("will-redirect", navigate)
  void win.loadURL(url)
}
