import type { EntryV2 } from "@codepuppy/kernel"

export function pluginEntryRuntimeAvailable(entry: EntryV2): boolean {
  if (["skill", "command", "agent", "mcp", "monitor", "lsp", "output-style"].includes(entry.kind)) return true
  return (
    entry.kind === "hook" &&
    ((entry.hook.type === "command" &&
      [
        "SessionStart",
        "SessionEnd",
        "Notification",
        "FileChanged",
        "UserPromptSubmit",
        "Stop",
        "PreToolUse",
        "PostToolUse",
        "PostToolUseFailure",
        "StopFailure",
        "PermissionRequest",
        "UserPromptExpansion",
        "ConfigChange",
        "PostToolBatch",
        "PreCompact",
        "PostCompact",
        "InstructionsLoaded",
        "SubagentStart",
        "SubagentStop",
        "Elicitation",
        "ElicitationResult",
      ].includes(entry.hook.event)) ||
      (entry.hook.type === "prompt" && ["PreToolUse", "PermissionRequest", "PostToolUse", "PostToolUseFailure", "PostToolBatch", "UserPromptSubmit", "UserPromptExpansion", "Stop", "SubagentStop"].includes(entry.hook.event)))
  )
}
