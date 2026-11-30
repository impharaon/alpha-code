// I-01(INT-mcp-and-plugin-platform):MCP 服务端向用户要输入(elicitation)—— Code Puppy 自有的约定,代际无关。两个冻结客户端都没有
// 对应的类型,按设计 §4.3 规则 2 自声明。表单模式(要填的字段)与网址模式(一个要在浏览器里完成的 external 字段)同一个形状;
// 回复三选一:accept(带答案)/ decline(用户明确拒绝)/ cancel(用户关掉、不作选择)。

export type ElicitationOption = { readonly value: string; readonly label: string }

type FieldBase = { readonly key: string; readonly title?: string; readonly description?: string; readonly required?: boolean }

export type ElicitationField =
  | (FieldBase & {
      readonly type: "string"
      readonly format?: "email" | "uri" | "date" | "date-time"
      readonly minLength?: number
      readonly maxLength?: number
      /** JSON Schema 正则(ECMAScript 语法;不自动加首尾锚)。 */
      readonly pattern?: string
      readonly placeholder?: string
      readonly default?: string
      readonly options?: readonly ElicitationOption[]
    })
  | (FieldBase & { readonly type: "number" | "integer"; readonly minimum?: number; readonly maximum?: number; readonly default?: number })
  | (FieldBase & { readonly type: "boolean"; readonly default?: boolean })
  | (FieldBase & {
      readonly type: "multiselect"
      readonly options: readonly ElicitationOption[]
      readonly minItems?: number
      readonly maxItems?: number
      readonly default?: readonly string[]
    })
  | { readonly key: string; readonly type: "external"; readonly url: string; readonly title?: string; readonly description?: string }

/** 一条等用户回答的请求。`sessionID` 为 "global" 表示不归某个会话(连接或列工具时问的),归它所在的目录。 */
export type McpElicitationRequest = {
  readonly id: string
  readonly sessionID: string
  readonly server: string
  readonly title: string
  readonly message?: string
  readonly fields: readonly ElicitationField[]
}

export type ElicitationValue = string | number | boolean | readonly string[]

export type McpElicitationReply =
  | { readonly action: "accept"; readonly content: Readonly<Record<string, ElicitationValue>> }
  | { readonly action: "decline" }
  | { readonly action: "cancel" }

/** 请求不再等回答(答了、拒了、关了、服务端放弃了)。 */
export type McpElicitationSettled = { readonly sessionID: string; readonly requestID: string }
