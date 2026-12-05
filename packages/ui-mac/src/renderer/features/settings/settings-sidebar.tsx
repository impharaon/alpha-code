// 设置模式的上下文左栏:顶部可见搜索条,下面按四组列出分节(已批样张 #shell-settings)。
import { For } from "solid-js"
import { ContextualSidebar, SidebarBody, SidebarHeader, SidebarItem, SidebarSearchTrigger, SidebarSection } from "../../design-system"
import { SETTINGS_GROUPS, type SettingsSectionId } from "./sections"

export function SettingsSidebar(props: { section: SettingsSectionId; onSelect: (section: SettingsSectionId) => void; onSearch: () => void; searchShortcut?: string }) {
  return (
    <ContextualSidebar label="设置">
      <SidebarHeader title="设置" />
      <SidebarSearchTrigger onOpen={props.onSearch} shortcut={props.searchShortcut} />
      <SidebarBody>
        <For each={SETTINGS_GROUPS}>
          {(group) => (
            <SidebarSection title={group.label}>
              <For each={group.sections}>
                {(section) => <SidebarItem label={section.label} icon={section.icon} active={section.id === props.section} onSelect={() => props.onSelect(section.id)} />}
              </For>
            </SidebarSection>
          )}
        </For>
      </SidebarBody>
    </ContextualSidebar>
  )
}
