// 截图用的无头 Chromium:CHROMIUM_PATH,默认取本机 Playwright 缓存。钥匙串是假的,不会弹系统框。
import { existsSync, readdirSync } from "node:fs"
import { homedir } from "node:os"
import { resolve } from "node:path"
import { chromium } from "playwright-core"

function browserPath() {
  if (process.env.CHROMIUM_PATH) return process.env.CHROMIUM_PATH
  const cache = resolve(homedir(), "Library/Caches/ms-playwright")
  const newest = existsSync(cache) && readdirSync(cache).filter((name) => name.startsWith("chromium_headless_shell-")).sort().at(-1)
  const found = newest && ["chrome-headless-shell-mac-arm64", "chrome-headless-shell-mac-x64"].map((name) => resolve(cache, newest, name, "chrome-headless-shell")).find(existsSync)
  if (!found) throw new Error("no headless Chromium: set CHROMIUM_PATH")
  return found
}

export const launch = () => chromium.launch({ executablePath: browserPath(), args: ["--use-mock-keychain"] })
