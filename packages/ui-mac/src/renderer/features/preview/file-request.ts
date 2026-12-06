// 一次性预览请求(ADR-058 决定 1;DESIGN-v033-plugins-preview-office §4.9 / §4.11):⌘K 文件结果与云作业交付项都进右栏唯一预览位。
// 预览 store 属于右栏(每个工作区一份),外壳拿不到它;外壳只投递「在这个目录里打开这个来源」,目录相同的右栏取走、补上自己的
// 工作区身份后打开。取走即清,换目录不会让别的项目的预览打开它;目录先变、右栏后挂也不丢。
import { createSignal } from "solid-js"
import type { PreviewSource } from "./preview-history"

type Unbound<K extends PreviewSource["kind"]> = Omit<Extract<PreviewSource, { kind: K }>, "workspace">

export type PreviewRequest = {
  directory: string
  /** = PreviewSource 的这两种去掉 workspace;取走的一方用自己的工作区身份补上。 */
  target: Unbound<"WorkspaceFile"> | Unbound<"RunArtifact">
}

const [pending, setPending] = createSignal<PreviewRequest | undefined>()

export function requestPreview(request: PreviewRequest): void {
  setPending({ directory: request.directory, target: { ...request.target } })
}

export const pendingPreview = pending

/** 目录相符才取走,取走即清;返回取走的来源。 */
export function takePreview(directory: string | undefined): PreviewRequest["target"] | undefined {
  const request = pending()
  if (!request || !directory || request.directory !== directory) return undefined
  setPending(undefined)
  return request.target
}
