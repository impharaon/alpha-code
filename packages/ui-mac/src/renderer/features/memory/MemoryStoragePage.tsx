// 设置 · 记忆与存储(spec BR-08 / AC-12,样张 #settings-memory-storage 下半):可回收的缓存与长期记忆放在一页。
import "./memory.css"
import { PageScaffold } from "../../design-system"
import { MemorySection } from "./MemorySection"
import { StorageSection } from "./StorageSection"

export function MemoryStoragePage(props: { projectDirectory?: string }) {
  return (
    <PageScaffold title="记忆与存储" variant="centered">
      <StorageSection />
      <MemorySection projectDirectory={props.projectDirectory} />
    </PageScaffold>
  )
}
