import { APP_IDS, LEGACY_APP_IDS } from "./user-data-migration"
// [ac#1160] REQ-139 身份面冻结:APP_IDS 决定 userData 目录(动 = 存量数据"消失"),必须逐字不变。
// 这是运行时导出的值,不是源码文本;展示名 / 品牌文案的覆盖由 brand-residue-scan.test.ts 与各自的行为测试承担,
// 此前这里对源码与文案逐字 toContain 的坐标清单已删(换一个措辞就红、改坏行为却不红 —— 剧场式断言)。

import { describe, expect, test } from "bun:test"

describe("身份面冻结", () => {
  test("APP_IDS(userData 目录)与 LEGACY_APP_IDS 逐字未变", () => {
    expect(APP_IDS).toEqual({ prod: "com.tide.codepuppy", beta: "com.tide.codepuppy.beta", dev: "com.tide.codepuppy.dev" })
    expect(LEGACY_APP_IDS).toEqual({ prod: "ai.opencode.desktop", beta: "ai.opencode.desktop.beta", dev: "ai.opencode.desktop.dev" })
  })
})
