// Slice 2c(#1910,ADR-056 决定 2「PlatformProvider」):renderer 的桌面宿主能力面(services 层,零 stores/features/shell 依赖)。
//
// 取代冻结包 `@opencode-ai/app` 的 `Platform`(为 web/桌面两种宿主写的大接口)。Code Puppy 只有桌面宿主,
// 这里只列 renderer 真正经宿主做的事;每一项由 2d 的外壳用 preload `window.api` 绑定,本模块不碰 `window.api`,
// 便于在测试里换成替身。
import { DESKTOP_NATIVE_LOCALES, type DesktopNativeLocale } from "../../shared/desktop-menu-contract"
import type { UpdaterState } from "../../shared/updater-types"
import type { WslServersPlatform } from "../../shared/wsl-types"

export type DesktopOS = "macos" | "windows" | "linux"

/** 宿主持久化(preload 的分桶 key-value,异步)。 */
export type PlatformStorage = {
  getItem(key: string): Promise<string | null | undefined>
  setItem(key: string, value: string): Promise<void>
  removeItem(key: string): Promise<void>
}

export type Platform = {
  os: DesktopOS
  version: string
  /** 用系统浏览器打开外部链接。 */
  openLink(url: string): void
  restart(): Promise<void>
  /** 系统通知;点击回调可缺省。 */
  notify(title: string, description?: string, onClick?: () => void): Promise<void>
  /** 取一只命名存储桶(缺省 `default.dat`)。同名多次取得同一份。 */
  storage(name?: string): PlatformStorage
  /** 发往引擎源的请求(main 在请求头里补授权,renderer 不持有口令)。 */
  fetch: typeof fetch
  checkUpdate(): Promise<UpdaterState>
  installUpdate(): Promise<void>
  /** 当前页面缩放倍数(响应式读)。 */
  webviewZoom(): number
  /** 仅 Windows 有;其余平台缺席。 */
  wslServers?: WslServersPlatform
}

/** 附件选择器接受的扩展名(承接冻结包 `constants/file-picker.ts` 由 MIME 与扩展名合成的同一份结果,已排序)。 */
export const ACCEPTED_FILE_EXTENSIONS: readonly string[] = [
  "c", "cc", "cjs", "conf", "cpp", "css", "csv", "cts", "env", "gif", "go", "gql", "graphql", "h", "hh", "hpp", "htm",
  "html", "ini", "java", "jpg", "js", "json", "jsonld", "jsx", "log", "markdown", "md", "mdx", "mjs", "mts", "pdf", "png",
  "py", "rb", "rs", "sass", "scss", "sh", "sql", "text", "toml", "ts", "tsx", "txt", "webp", "xml", "yaml", "yml", "zsh",
]

/** 界面语种归一:不在原生语种清单里的一律回落英文。 */
export function normalizeLocale(value: string): DesktopNativeLocale {
  return (DESKTOP_NATIVE_LOCALES as readonly string[]).includes(value) ? (value as DesktopNativeLocale) : "en"
}
