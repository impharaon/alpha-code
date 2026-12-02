// 应用内钱包窗口。充值页是门户网站，不是桌面里的支付 SDK：这个窗口没有 preload，
// 因此页面碰不到应用桥。桌面持有的登录凭证不会写进这个窗口的 cookie，用户往往要在页面里再登录一次。
// 付款结果也不会回调进应用；关闭窗口后回到主窗口时，账户面板按已有的「打开过充值页」规则重取余额。
import { BrowserWindow, session, shell, type Event } from "electron"
import { resolveEndpoints } from "./codepuppy-endpoints"

const WALLET_PARTITION = "persist:codepuppy-wallet"

let current: BrowserWindow | undefined

/** 登出、换账号、清数据:关掉钱包窗口并清掉它的 cookie / 存储，上一个账号的钱包登录不得留给下一个账号。 */
export function resetWalletSession(): void {
  const open = current
  current = undefined
  if (open && !open.isDestroyed()) open.destroy()
  void session.fromPartition(WALLET_PARTITION).clearStorageData().catch(() => {
    /* 分区清理失败不挡住登出本身 */
  })
}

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
      partition: WALLET_PARTITION,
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
