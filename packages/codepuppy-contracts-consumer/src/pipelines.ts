// #1895 (U1):云端管线 kind 的唯一来源是平台发布、本仓按锁 vendor 的 cloud-pipeline-registry.json。
// 桌面不手写 kind 名单:平台加一个管线,重 vendor 之后这里自动多一个成员;删一个,类型层就报错。
import registry from "../vendor/alpha-platform/contracts/v1/cloud-pipeline-registry.json"

export type CloudPipelineKind = keyof typeof registry.kinds

export const CLOUD_PIPELINE_KINDS = Object.freeze(Object.keys(registry.kinds)) as readonly CloudPipelineKind[]

export const isCloudPipelineKind = (value: unknown): value is CloudPipelineKind =>
  typeof value === "string" && Object.hasOwn(registry.kinds, value)
