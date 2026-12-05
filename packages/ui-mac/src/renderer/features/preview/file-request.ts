// ⌘K 文件结果 → 右栏唯一预览位(ADR-058 决定 1)。预览 store 属于会话工作区(每个工作区一份),外壳拿不到它;
// 外壳只投递「打开这个目录里的这个文件」,目录相同的会话工作区取走并在预览页签打开。取走即清,不重复打开。
import { createSignal } from "solid-js"

export type WorkspaceFileRequest = { directory: string; relPath: string }

const [pending, setPending] = createSignal<WorkspaceFileRequest | undefined>()

export function requestWorkspaceFile(request: WorkspaceFileRequest): void {
  setPending({ ...request })
}

export const pendingWorkspaceFile = pending

/** 目录相符才取走;返回取走的相对路径。 */
export function takeWorkspaceFile(directory: string | undefined): string | undefined {
  const request = pending()
  if (!request || !directory || request.directory !== directory) return undefined
  setPending(undefined)
  return request.relPath
}
