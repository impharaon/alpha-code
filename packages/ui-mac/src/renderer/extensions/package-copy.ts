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

/**
 * #1994 §4.3.1:扩展状态投影的状态词(直接写产品中文,不进 i18n 表 —— 计划 §改动 package-copy 行)。
 * 只有这一个包自己的操作在跑时才出现「正在…」;别的包的重载、探测不让它转圈。
 */
export const EXTENSION_STATE_COPY = {
  installing: "正在安装",
  applying: "正在生效",
  needs_config: "待配置",
  needs_auth: "待授权",
  authorized_disconnected: "已授权 · 工具未连接",
  connecting: "正在连接工具",
  startup_isolated: "启动异常（已隔离）",
  error: "授权失败",
} as const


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
  selected: (items: number, components: number) => `已选 ${items} 项 · ${components} 个组件`,
} as const

/** #1994 §4.3.3:安装后的前置步骤(样张 #hub-stage-api-key / #hub-stage-oauth / #hub-stage-status)。 */
export const EXTENSION_STAGE_COPY = {
  account: "账户",
  key: "密钥",
  tools: "工具连接",
  authorized: "已授权",
  unauthorized: "未授权",
  expired: "授权已过期",
  keySaved: "已填写",
  keyMissing: "未填写",
  connected: (count: number) => `已连接 · ${count} 个工具可用`,
  connecting: "正在连接",
  notConnected: "未连接",
  isolated: "已隔离",
  afterAuth: "授权后自动连接",
  afterKey: "填写后自动连接",
  notApplicable: "不需要",
  authorize: "去授权",
  switchAccount: "切换账户",
  fillKey: "填写密钥",
  reconnect: "重连",
  testConnection: "测试连接",
  resetAuth: "重置授权配置并重试",
  retry: "重试",
  copyDiagnostic: "复制诊断码",
  keyTitle: (name: string) => `配置 ${name} 密钥`,
  keyLabel: "API 密钥",
  showKey: "显示密钥",
  hideKey: "隐藏密钥",
  keyRejected: (detail?: string) => `密钥无效：服务方拒绝了此密钥${detail ? `（${detail}）` : ""}`,
  getKey: (name: string) => `去 ${name} 获取密钥`,
  saveAndEnable: "保存并启用",
  saveFailed: "没有保存成功，请重试。",
  oauthTitle: (name: string) => `连接 ${name} 账户`,
  oauthIntro: (host?: string) => (host ? `将在浏览器打开 ${host}` : "将在浏览器中完成授权"),
  oauthWaiting: "等待浏览器完成授权",
  reopenBrowser: "重新打开浏览器",
  pasteToggle: "已完成授权但未跳回？粘贴返回地址",
  pastePlaceholder: "粘贴浏览器地址栏里的返回地址",
  submit: "提交",
  cancel: "取消",
  authFailedTitle: (name: string) => `${name} 授权没有完成`,
  copied: "诊断码已复制",
} as const

/** 授权失败的短原因(引擎原文进诊断码,不进标题)。 */
export const CONNECTOR_AUTH_FAILURE_COPY: Record<string, string> = {
  invalid_client: "服务方不认这个连接器的授权客户端",
  unrecognized_client_id: "服务方未识别此连接器的授权客户端",
  access_denied: "授权被拒绝",
  expired: "授权已过期，请重新授权",
  cancelled: "授权已取消",
  transport: "连接授权服务失败，请检查网络后重试",
}

/** #1994 §4.3.3(样张 #hub-in-chat):后台问题入口里扩展包的那一条;恢复(已启用)即自动消失。 */
export const EXTENSION_PROBLEM_COPY = {
  needs_auth: (name: string) => `${name} 需要授权`,
  needs_config: (name: string) => `${name} 缺少密钥`,
  authorized_disconnected: (name: string) => `${name} 工具未连接`,
  startup_isolated: (name: string) => `${name} 启动异常，已暂停`,
  auth_failed: (name: string) => `${name} 授权失败`,
  failed: (name: string) => `${name} 未能启用`,
  authorize: "去授权",
  fillKey: "填写密钥",
  reconnect: "重连",
  retry: "重试",
  view: "查看",
} as const

/** #1994:时间线安装卡在调用没有已核验来源时的来源行(不写「位置未知」,也不冒称本机内置)。 */
export const HUB_SUBJECT_UNVERIFIED = "来源待核实"
