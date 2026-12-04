// Slice 2c(#1910,ADR-056 决定 2):自动更新状态的自有契约。
//
// 逐字承接冻结包 `@opencode-ai/app/updater` 的 `UpdaterState` 联合;main 的 `updater-controller.ts`、preload 的类型面与
// renderer 的更新入口(`sidebar/updater-state-surface.ts`)读同一份,零 import。

export type UpdaterState =
  | { status: "disabled" }
  | { status: "idle" }
  | { status: "checking" }
  | { status: "downloading"; version: string; percent?: number }
  | { status: "ready"; version: string }
  | { status: "up-to-date" }
  | { status: "installing"; version: string }
  | { status: "error"; message: string }
