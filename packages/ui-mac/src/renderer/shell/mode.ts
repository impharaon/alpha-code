// 外壳当前模式(对话 / 定制中心 / 自动化 / 设置)的唯一写入口(#1911 3A,AC-02 / AC-03)。
//
// 读:`stores/native-view` 的 `desktopMode()` —— 原生视图放置也读它,所以「切到设置时右栏预览让位」与外壳显示哪个
// 模式是同一个事实。写:这里把三个既有开合信号(设置 / 定制中心 / 自动化)一次写成互斥的一组,不另起第四个状态。
import { createSignal } from "solid-js"
import type { DesktopMode } from "../../shared/native-view"
import { desktopMode } from "../stores/native-view"
import { setSettingsOpen } from "../codepuppy-ui/settings-state"
import { bindHubEntry, setExtHubOpen } from "../extensions/ext-hub-state"
import { setAutomationOpen } from "../automations/automation-state"
import type { SettingsSectionId } from "../features/settings"

export const shellMode = desktopMode

/** 进设置之前在哪个模式(设置左栏的「←」回到这里)。 */
let beforeSettings: Exclude<DesktopMode, "settings"> = "chat"

export function setShellMode(mode: DesktopMode): void {
  const now = desktopMode()
  if (mode === "settings" && now !== "settings") beforeSettings = now
  setSettingsOpen(mode === "settings")
  setExtHubOpen(mode === "extensions")
  setAutomationOpen(mode === "automations")
}

// #1908:任何入口(左栏、⌘K、时间线卡片、「查看」)打开定制中心都经这里切到定制中心模式 —— 设置与自动化同时关掉,
// 外壳显示的就是定制中心。ext-hub-state 不能 import 外壳(环),由外壳在装载时登记。
bindHubEntry(() => setShellMode("extensions"))

/** 设置页停在哪一节(切走再回来还在这里)。 */
const [section, setSection] = createSignal<SettingsSectionId>("general")

export const settingsSectionNow = section

export function openSettingsSection(id: SettingsSectionId): void {
  setSection(id)
  setShellMode("settings")
}

/** 离开设置:回到进来之前的模式。 */
export function leaveSettings(): void {
  setShellMode(beforeSettings)
}
