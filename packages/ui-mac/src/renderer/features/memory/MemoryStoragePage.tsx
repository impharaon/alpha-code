// 设置 · 记忆与存储(挂在设置页「记忆与存储」节里,页头由设置页给)(spec BR-08 / AC-12,样张 #settings-memory-storage 下半):本机存储(按类占用 + 可回收的缓存)与长期记忆放在一页。
import "./memory.css"
import { MemorySection } from "./MemorySection"
import { StorageSection } from "./StorageSection"
import type { SettingsStore } from "../settings"

export function MemoryStoragePage(props: { projectDirectory?: string; settings?: SettingsStore }) {
  return (
    <>
      <StorageSection />
      <MemorySection projectDirectory={props.projectDirectory} settings={props.settings} />
    </>
  )
}
