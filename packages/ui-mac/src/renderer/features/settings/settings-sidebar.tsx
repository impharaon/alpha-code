// 设置模式的上下文左栏(已批样张 #shell-settings):顶上「← 设置」回到来的地方,可见搜索条,下面按四组列出分节;
// 诊断与恢复带未恢复问题的个数。
import { For } from "solid-js"
import { Badge, ContextualSidebar, SidebarBody, SidebarHeader, SidebarItem, SidebarSearchTrigger, SidebarSection } from "../../design-system"
import { SETTINGS_GROUPS, type SettingsSectionId } from "./sections"

export function SettingsSidebar(props: {
  section: SettingsSectionId
  onSelect: (section: SettingsSectionId) => void
  onSearch: () => void
  searchShortcut?: string
  /** 离开设置,回到进来之前的地方。 */
  onBack?: () => void
  /** 未恢复问题的个数(诊断与恢复一节行尾的数字)。 */
  problems?: number
}) {
  return (
    <ContextualSidebar label="设置">
      <SidebarHeader title="设置" onBack={props.onBack} />
      <SidebarSearchTrigger onOpen={props.onSearch} shortcut={props.searchShortcut} />
      <SidebarBody>
        <For each={SETTINGS_GROUPS}>
          {(group) => (
            <SidebarSection title={group.label}>
              <For each={group.sections}>
                {(section) => (
                  <SidebarItem
                    label={section.label}
                    icon={section.icon}
                    active={section.id === props.section}
                    onSelect={() => props.onSelect(section.id)}
                    meta={
                      section.id === "diagnostics" && props.problems ? (
                        <span data-settings-problems aria-label={`${props.problems} 个问题未恢复`}>
                          <Badge tone="warning" count>
                            {props.problems}
                          </Badge>
                        </span>
                      ) : undefined
                    }
                  />
                )}
              </For>
            </SidebarSection>
          )}
        </For>
      </SidebarBody>
    </ContextualSidebar>
  )
}
