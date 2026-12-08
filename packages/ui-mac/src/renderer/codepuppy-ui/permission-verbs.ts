// 权限动作的人话动词:审批卡、设置里「已允许的文件夹与命令」与等待批准的系统通知同一套(UX-12)。
import type { t } from "../i18n"

type I18nKey = Parameters<typeof t>[0]

/**
 * 能力轴「要做什么」的人话(批准稿帧 A–D 的写法;稿里没有的动作用同一风格的短动词)。
 * 不在表里的动作一律「使用工具」—— 卡上不露原始动作名,原文只在开发者详情。
 */
const ACTION_VERB_KEYS: Record<string, I18nKey> = {
  bash: "codepuppy.permission.verbBash",
  edit: "codepuppy.permission.verbEdit",
  external_directory: "codepuppy.permission.verbExternalDirectory",
  task: "codepuppy.permission.verbTask",
  read: "codepuppy.permission.verbRead",
  glob: "codepuppy.permission.verbGlob",
  grep: "codepuppy.permission.verbGrep",
  webfetch: "codepuppy.permission.verbWebfetch",
  websearch: "codepuppy.permission.verbWebsearch",
  todowrite: "codepuppy.permission.verbTodowrite",
  lsp: "codepuppy.permission.verbLsp",
  skill: "codepuppy.permission.verbSkill",
  doom_loop: "codepuppy.permission.verbDoomLoop",
  workflow_tool_approval: "codepuppy.permission.verbWorkflowTools",
}

/** 动作的人话动词(审批卡与设置里「已允许的文件夹与命令」同一套);认不出的一律「使用工具」。 */
export function actionVerbKey(action: string): I18nKey {
  return Object.hasOwn(ACTION_VERB_KEYS, action) ? ACTION_VERB_KEYS[action]! : "codepuppy.permission.verbTool"
}
