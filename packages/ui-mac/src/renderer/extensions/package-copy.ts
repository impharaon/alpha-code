import type { PackagePresentation } from "@codepuppy/kernel"
import { currentLocale, type Locale } from "../i18n"

type PackageText = { displayName: string; description: string; locales?: PackagePresentation["locales"] }
export type PackageCopy = { displayName: string; description: string }

/**
 * `#1889`: a package's own copy for the interface language — its presentation `locales` entry for zh / en — else its
 * top-level name and description. The renderer never substitutes copy of its own for a package.
 */
export function packageCopy(text: PackageText, locale?: Locale): PackageCopy
export function packageCopy(text: PackageText | undefined, locale?: Locale): PackageCopy | undefined
export function packageCopy(text: PackageText | undefined, locale: Locale = currentLocale()): PackageCopy | undefined {
  if (!text) return undefined
  const own = locale === "zh" || locale === "en" ? text.locales?.[locale] : undefined
  return { displayName: own?.displayName ?? text.displayName, description: own?.description ?? text.description }
}

/** #1994 §4.3.4:「从本机其他工具导入」抽屉(样张 #hub-import)。打开时一项都不勾。 */
export const EXTERNAL_IMPORT_COPY = {
  menu: "从本机其他工具导入",
  title: "从本机其他工具导入",
  all: "全部",
  claude: "Claude Code",
  codex: "Codex",
  name: "名称",
  source: "来自",
  components: "组件",
  selectAll: "全选",
  pick: "选择",
  installed: "已安装",
  empty: "没有在本机其他工具里找到可导入的扩展",
  loadFailed: "暂时读不到本机其他工具的扩展，请稍后再试。",
  importFailed: "导入没有完成，请重试。",
  consentRequired: "所选项里有需要运行代码的插件，请在定制中心单独安装并确认。这次一项都没有导入。",
  cancel: "取消",
  submit: "导入所选",
  pickFirst: "先勾选要导入的项",
  selected: (items: number, components: number) => `已选 ${items} 项 · ${components} 个组件`,
} as const

/** #1994 §4.3.3:安装后的前置步骤(样张 #hub-stage-api-key / #hub-stage-oauth / #hub-stage-status)。 */
export const EXTENSION_STAGE_COPY = {
  account: "账户",
  key: "密钥",
  tools: "工具连接",
  authorized: "已登录",
  unauthorized: "需要登录",
  expired: "登录已过期",
  authFailed: "登录失败",
  keySaved: "已填写",
  keyMissing: "未填写",
  connected: (count: number) => `已连接 · ${count} 个工具可用`,
  connecting: "正在连接",
  notConnected: "未连接",
  isolated: "已隔离",
  afterAuth: "登录后自动连接",
  afterKey: "填写后自动连接",
  notApplicable: "不需要",
  authorize: "登录",
  switchAccount: "切换账户",
  fillKey: "填写密钥",
  reconnect: "重连",
  testConnection: "测试连接",
  resetAuth: "重置登录配置并重试",
  retry: "重试",
  copyDiagnostic: "复制诊断码",
  keyTitle: (name: string) => `配置 ${name} 密钥`,
  keyLabel: "API 密钥",
  showKey: "显示密钥",
  hideKey: "隐藏密钥",
  keyRejected: (detail?: string) => `密钥无效：服务方拒绝了此密钥${detail ? `（${detail}）` : ""}`,
  getKey: (name: string) => `去 ${name} 获取密钥`,
  saveAndEnable: "保存并启用",
  save: "保存",
  saveFailed: "没有保存成功，请重试。",
  saveInvalid: "填写的内容格式不对，请检查后重试。",
  saveGone: "找不到这个扩展了，它可能已被移除。",
  saveBusy: "它正在处理另一项操作，请稍后重试。",
  oauthTitle: (name: string) => `连接 ${name} 账户`,
  oauthIntro: (host?: string) => (host ? `将在浏览器打开 ${host}` : "将在浏览器中完成登录"),
  oauthWaiting: "等待浏览器完成登录",
  reopenBrowser: "重新打开浏览器",
  pasteToggle: "浏览器已完成登录但没跳回？",
  pastePlaceholder: "粘贴浏览器地址栏里的地址",
  submit: "提交",
  cancel: "取消",
  authFailedTitle: (name: string) => `${name} 登录没有完成`,
  copied: "诊断码已复制",
} as const

/** 授权失败的短原因(引擎原文进诊断码,不进标题)。 */
export const CONNECTOR_AUTH_FAILURE_COPY: Record<string, string> = {
  invalid_client: "服务方不认这个连接器的授权客户端",
  unrecognized_client_id: "服务方未识别此连接器的授权客户端",
  access_denied: "登录被拒绝",
  expired: "登录已过期，请重新登录",
  cancelled: "登录已取消",
  transport: "连不上登录服务，请检查网络后重试",
  needs_auth: "登录没有生效，连接器仍要求登录",
}

/** #1994:时间线安装卡在调用没有已核验来源时的来源行(不写「位置未知」,也不冒称本机内置)。 */
export const HUB_SUBJECT_UNVERIFIED = "来源待核实"
