// 设置的分组、分节与可搜索条目(#1911 3A,AC-02 / AC-04 / AC-13)。
//
// 左栏分组、设置页标题与 ⌘K 的「设置」结果共用这一张表,不各写一份。账户与用量 / 模型与服务商 / 记忆与存储 /
// 运行环境四节的内容由 3C 经 `registerSettingsSlot` 挂进来;本表只登记它们的位置与名字。
import { createSignal, type JSX } from "solid-js"
import type { IconName } from "../../design-system"

export type SettingsSectionId =
  | "general"
  | "appearance"
  | "notifications"
  | "shortcuts"
  | "account"
  | "models"
  | "run-permissions"
  | "tool-permissions"
  | "network"
  | "memory"
  | "runtimes"
  | "diagnostics"

export type SettingsSection = {
  id: SettingsSectionId
  label: string
  icon: IconName
  /** 这一节里能被搜到的设置项(⌘K 直达这一节)。 */
  items: readonly string[]
}

export type SettingsGroup = { label: string; sections: readonly SettingsSection[] }

export const SETTINGS_GROUPS: readonly SettingsGroup[] = [
  {
    label: "个人与界面",
    sections: [
      { id: "general", label: "常规", icon: "sliders", items: ["回答进行中继续发送", "更新后显示版本说明", "显示自定义助手"] },
      { id: "appearance", label: "外观", icon: "sun", items: ["浅色与深色", "字号"] },
      { id: "notifications", label: "通知", icon: "bell", items: ["助手完成时通知", "需要批准时通知", "出错时通知"] },
      { id: "shortcuts", label: "快捷键", icon: "keyboard", items: ["新建对话快捷键", "搜索与命令快捷键", "打开项目快捷键", "打开设置快捷键"] },
    ],
  },
  {
    label: "账户与模型",
    sections: [
      { id: "account", label: "账户与用量", icon: "gauge", items: ["额度", "用量趋势", "账单"] },
      { id: "models", label: "模型与服务商", icon: "cpu", items: ["模型能力", "自己的密钥", "测试连接"] },
    ],
  },
  {
    label: "权限与安全",
    sections: [
      { id: "run-permissions", label: "运行权限", icon: "shield", items: ["自动批准权限"] },
      { id: "tool-permissions", label: "工具权限", icon: "wrench", items: ["工具启用与询问", "云端工具按次计费"] },
      { id: "network", label: "联网批准", icon: "globe", items: ["已记住的网站", "联网记录"] },
    ],
  },
  {
    label: "系统与数据",
    sections: [
      { id: "memory", label: "记忆与存储", icon: "database", items: ["本机记忆", "扩展存储清理"] },
      { id: "runtimes", label: "运行环境", icon: "package", items: ["本机组件", "WSL"] },
      { id: "diagnostics", label: "诊断与恢复", icon: "activity", items: ["导出诊断日志", "重启本地引擎", "未恢复问题"] },
    ],
  },
]

export const SETTINGS_SECTIONS: readonly SettingsSection[] = SETTINGS_GROUPS.flatMap((group) => group.sections)

export function settingsSection(id: SettingsSectionId): SettingsSection {
  return SETTINGS_SECTIONS.find((section) => section.id === id)!
}

/** 由 3C 填内容的四节。 */
export type SettingsSlotId = "account" | "models" | "memory" | "runtimes"

export type SettingsSlotContext = { directory: string | undefined }

const [slots, setSlots] = createSignal<ReadonlyMap<SettingsSlotId, (context: SettingsSlotContext) => JSX.Element>>(new Map())

/** 给一节挂内容;返回注销函数。同一节后挂者覆盖先挂者。 */
export function registerSettingsSlot(id: SettingsSlotId, render: (context: SettingsSlotContext) => JSX.Element): () => void {
  setSlots((current) => new Map(current).set(id, render))
  return () =>
    setSlots((current) => {
      if (current.get(id) !== render) return current
      const next = new Map(current)
      next.delete(id)
      return next
    })
}

export function settingsSlot(id: SettingsSlotId) {
  return slots().get(id)
}
