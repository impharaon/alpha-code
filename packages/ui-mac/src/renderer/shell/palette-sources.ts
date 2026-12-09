// ⌘K 的五类来源由外壳在这里拼装(#1911 3A,AC-13):会话来自项目 store,文件来自引擎的文件查找,扩展来自安装账本,
// 设置来自设置分节表,快捷操作来自命令服务。命令面板本身(features/command-palette)不认识任何一类数据。
import type { CommandOption } from "../stores/commands"
import { PALETTE_COMMAND_ID } from "../stores/commands"
import type { CodePuppyProject, CodePuppySession } from "../sidebar/use-projects"
import { sessionDisplayTitle } from "../codepuppy-ui/session-title"
import { workspaceDisplayName } from "../codepuppy-ui/default-workspace"
import type { PaletteItem, PaletteSource } from "../features/command-palette"
import type { InstalledEntry } from "../features/extensions"
import { SETTINGS_SECTIONS, keybindToCombo, type SettingsSectionId } from "../features/settings"
import { shortcutKeys } from "../design-system"

const HUB_LABEL: Record<InstalledEntry["sections"][number], string> = { connectors: "连接器", skills: "技能", agents: "助手", packages: "扩展包" }

/** 行尾的时间:今天显示时分,昨天显示「昨天」,更早显示月-日。 */
export function relativeDay(timestamp: number, now = Date.now()): string {
  const date = new Date(timestamp)
  const today = new Date(now)
  const startOfToday = new Date(today.getFullYear(), today.getMonth(), today.getDate()).getTime()
  const pad = (value: number) => String(value).padStart(2, "0")
  if (timestamp >= startOfToday) return `${pad(date.getHours())}:${pad(date.getMinutes())}`
  if (timestamp >= startOfToday - 86_400_000) return "昨天"
  return `${pad(date.getMonth() + 1)}-${pad(date.getDate())}`
}

export type PaletteActions = {
  openSession: (session: CodePuppySession) => void
  openFile: (directory: string, relPath: string) => void
  openSettings: (section: SettingsSectionId) => void
  openExtension: (item: InstalledEntry) => void
}

export function sessionItems(projects: readonly CodePuppyProject[], open: PaletteActions["openSession"], now = Date.now()): PaletteItem[] {
  return projects
    .flatMap((project) => project.sessions.map((session) => ({ project, session })))
    .sort((a, b) => b.session.updated - a.session.updated)
    .map(({ project, session }) => ({
      id: `session:${session.id}`,
      group: "对话" as const,
      label: sessionDisplayTitle(session.title),
      // 与左栏同一个名字:默认工作区写「Code Puppy」。
      sub: workspaceDisplayName(project.worktree, project.name),
      end: relativeDay(session.updated, now),
      icon: "message" as const,
      // 打开后焦点交给这段会话的输入框(stores/composer-channel),面板关闭时不把焦点还回去(#1959)。
      claimsFocus: true as const,
      run: () => open(session),
    }))
}

export function settingsItems(open: PaletteActions["openSettings"]): PaletteItem[] {
  return SETTINGS_SECTIONS.flatMap((section) => [
    { id: `settings:${section.id}`, group: "设置" as const, label: section.label, sub: "设置", keywords: section.items, icon: section.icon, run: () => open(section.id) },
    ...section.items.map((item) => ({ id: `settings:${section.id}:${item}`, group: "设置" as const, label: item, sub: `设置 › ${section.label}`, icon: section.icon, run: () => open(section.id) })),
  ])
}

/** 已安装扩展(与定制中心左栏同一份投影):包以显示名成一条,行尾是它的第一页。 */
export function extensionItems(installed: readonly InstalledEntry[], open: PaletteActions["openExtension"]): PaletteItem[] {
  return installed.map((item) => {
    const section = item.sections[0] ?? "connectors"
    return {
      id: `extension:${item.key}`,
      group: "扩展" as const,
      label: item.name,
      sub: item.scope === "project" ? "本项目" : "已安装",
      end: HUB_LABEL[section],
      icon: section === "connectors" ? ("plug" as const) : section === "skills" ? ("zap" as const) : ("bot" as const),
      run: () => open(item),
    }
  })
}

/** 命令服务里可见的命令(面板自己除外),行尾给出快捷键。 */
export function commandItems(options: readonly CommandOption[], mac: boolean): PaletteItem[] {
  return options
    .filter((option) => !option.hidden && !option.disabled && option.id !== PALETTE_COMMAND_ID)
    .map((option) => {
      const combo = keybindToCombo(option.keybind)
      return {
        id: `command:${option.id}`,
        group: "快捷操作" as const,
        label: option.title,
        sub: option.description,
        end: combo ? shortcutKeys(combo, mac).join("") : undefined,
        icon: "command" as const,
        run: () => option.onSelect?.("palette"),
      }
    })
}

export function fileSource(directory: () => string | undefined, find: (directory: string, query: string, signal: AbortSignal) => Promise<readonly string[]>, open: PaletteActions["openFile"]): PaletteSource {
  return {
    group: "项目文件",
    search: async (query, signal) => {
      const dir = directory()
      if (!dir) return []
      const found = await find(dir, query, signal)
      return found.map((relPath) => {
        const parts = relPath.split("/")
        return {
          id: `file:${relPath}`,
          group: "项目文件" as const,
          label: parts.at(-1) ?? relPath,
          sub: parts.slice(0, -1).join("/") || undefined,
          end: "在右栏预览",
          icon: "file" as const,
          run: () => open(dir, relPath),
        }
      })
    },
  }
}
