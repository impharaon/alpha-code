import { BrowserWindow, session, shell, type Event } from "electron"
import { resolveEndpoints } from "./codepuppy-endpoints"
import { getAuthIdentityEpoch, getAuthState, getDesktopRefreshToken, refreshTokens } from "./codepuppy-auth"
import { mainCloudHttp } from "./main-cloud-http"
import { getLogger } from "./logging"

const WALLET_PARTITION = "persist:codepuppy-wallet"

let current: BrowserWindow | undefined
let clearing = Promise.resolve()

function refreshAccount() {
  for (const win of BrowserWindow.getAllWindows()) {
    if (win !== current && !win.webContents.isDestroyed()) win.webContents.send("account-refresh")
  }
}

async function loadWallet(win: BrowserWindow, url: string) {
  await clearing
  if (getAuthState().status === "logged-in" && ["/wallet", "/account"].includes(new URL(url).pathname)) {
    const expectedEpoch = getAuthIdentityEpoch()
    try {
      const web = new URL(resolveEndpoints().web)
      const exchange = () => {
        const token = getDesktopRefreshToken()
        if (!token) throw new Error("desktop session credential unavailable")
        return mainCloudHttp().send(
          { tokenDomain: "none", expectedEpoch },
          new URL("/api/auth/desktop-session", web).href,
          { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ refresh_token: token }), timeoutMs: 8000 },
        )
      }
      const first = await exchange()
      const res = first.status === 401 && getAuthIdentityEpoch() === expectedEpoch
        ? await (async () => {
            await first.body?.cancel()
            await refreshTokens()
            if (getAuthIdentityEpoch() !== expectedEpoch) throw new Error("desktop session identity changed")
            return exchange()
          })()
        : first
      if (!res.ok) throw new Error(`HTTP ${res.status}`)
      const cookie = (res.headers.getSetCookie?.() ?? [res.headers.get("set-cookie") ?? ""])
        .flatMap(header => header.split(/,(?=\s*alpha_session=)/))
        .map(header => /(?:^|;\s*)alpha_session=([^;]+)/.exec(header)?.[1]).find(Boolean)
      const body: unknown = await res.json()
      if (!cookie || !body || typeof body !== "object" || !("ok" in body) || body.ok !== true) throw new Error("invalid desktop session")
      const expirationDate = "expiresAt" in body ? (typeof body.expiresAt === "string" ? Date.parse(body.expiresAt) / 1000 : typeof body.expiresAt === "number" ? body.expiresAt / 1000 : undefined) : undefined
      if (getAuthState().status === "logged-in" && getAuthIdentityEpoch() === expectedEpoch && !win.isDestroyed()) {
        await session.fromPartition(WALLET_PARTITION).cookies.set({
          url: web.origin, name: "alpha_session", value: cookie, httpOnly: true, secure: web.protocol === "https:", sameSite: "lax", path: "/",
          ...(expirationDate && Number.isFinite(expirationDate) ? { expirationDate } : {}),
        })
      }
    } catch {
      getLogger().warn("wallet: desktop session exchange failed; opening web login")
    }
  }
  if (!win.isDestroyed()) await win.loadURL(url)
}

/** 登出、换账号、清数据:关掉钱包窗口并清掉它的 cookie / 存储，上一个账号的钱包登录不得留给下一个账号。 */
export function resetWalletSession(): void {
  const open = current
  current = undefined
  if (open && !open.isDestroyed()) open.destroy()
  clearing = session.fromPartition(WALLET_PARTITION).clearStorageData().catch(() => {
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

export async function openWalletWindow(url: string): Promise<void> {
  if (!walletNavigationAllowed(url)) return
  const existing = current
  if (existing && !existing.isDestroyed()) {
    await loadWallet(existing, url)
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
    refreshAccount()
  })
  win.webContents.on("did-finish-load", refreshAccount)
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
  await loadWallet(win, url)
}
