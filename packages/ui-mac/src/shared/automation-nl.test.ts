// REQ-021 A1.2 —— 一句话确定性解析单测(中英句式 × schedule/prompt 拆分 × 诚实降级)。

import { describe, expect, test } from "bun:test"
import { parseAutomationText } from "./automation-nl"

describe("中文 · 天级", () => {
  test("每天早上 9 点 + 指令拆分", () => {
    const r = parseAutomationText("每天早上 9 点,检查本项目未处理的 TODO 并生成清单")
    expect(r.schedule).toEqual({ kind: "cron", expr: "0 9 * * *" })
    expect(r.prompt).toBe("检查本项目未处理的 TODO 并生成清单")
  })
  test("每天 18:30(冒号形)", () => {
    expect(parseAutomationText("每天 18:30 总结今日提交").schedule).toEqual({ kind: "cron", expr: "30 18 * * *" })
  })
  test("下午/晚上 +12;X点半", () => {
    expect(parseAutomationText("每天下午 3 点半 汇总").schedule).toEqual({ kind: "cron", expr: "30 15 * * *" })
    expect(parseAutomationText("每晚 10 点 备份笔记").schedule).toEqual({ kind: "cron", expr: "0 22 * * *" })
  })
  test("每天没写时刻 → 默认 09:00(预览可改)", () => {
    expect(parseAutomationText("每天 检查 CI 状态").schedule).toEqual({ kind: "cron", expr: "0 9 * * *" })
  })
  test("工作日 / 周末", () => {
    expect(parseAutomationText("工作日 9 点 站会准备").schedule).toEqual({ kind: "cron", expr: "0 9 * * 1-5" })
    expect(parseAutomationText("周末 10 点 整理 issue").schedule).toEqual({ kind: "cron", expr: "0 10 * * 0,6" })
  })
  test("每周一;多日列举 周一和周四", () => {
    expect(parseAutomationText("每周一 9 点 周报").schedule).toEqual({ kind: "cron", expr: "0 9 * * 1" })
    expect(parseAutomationText("每周一和周四 9 点 同步").schedule).toEqual({ kind: "cron", expr: "0 9 * * 1,4" })
  })
  test("每月 1 号", () => {
    expect(parseAutomationText("每月 1 号 9 点 出月报").schedule).toEqual({ kind: "cron", expr: "0 9 1 * *" })
  })
})

describe("中文 · interval", () => {
  test("每 30 分钟 / 每 2 小时 / 每半小时", () => {
    expect(parseAutomationText("每 30 分钟检查一次构建").schedule).toEqual({ kind: "interval", everyMinutes: 30 })
    expect(parseAutomationText("每 2 小时同步依赖").schedule).toEqual({ kind: "interval", everyMinutes: 120 })
    expect(parseAutomationText("每半小时看一眼队列").schedule).toEqual({ kind: "interval", everyMinutes: 30 })
  })
})

describe("english", () => {
  test("every day at 9am / daily at 18:30", () => {
    expect(parseAutomationText("every day at 9am summarize new commits").schedule).toEqual({ kind: "cron", expr: "0 9 * * *" })
    expect(parseAutomationText("daily at 18:30 check TODOs").schedule).toEqual({ kind: "cron", expr: "30 18 * * *" })
  })
  test("every monday at 9 / weekdays at 8:15 / monthly on the 1st", () => {
    expect(parseAutomationText("every monday at 9 write weekly report").schedule).toEqual({ kind: "cron", expr: "0 9 * * 1" })
    expect(parseAutomationText("weekdays at 8:15 standup prep").schedule).toEqual({ kind: "cron", expr: "15 8 * * 1-5" })
    expect(parseAutomationText("monthly on the 1st at 9am billing check").schedule).toEqual({ kind: "cron", expr: "0 9 1 * *" })
  })
  test("every 15 minutes / hourly", () => {
    expect(parseAutomationText("every 15 minutes poll the queue").schedule).toEqual({ kind: "interval", everyMinutes: 15 })
    expect(parseAutomationText("hourly check the deploy").schedule).toEqual({ kind: "interval", everyMinutes: 60 })
  })
  test("pm 换算 + 指令拆分", () => {
    const r = parseAutomationText("every day at 6pm collect release notes")
    expect(r.schedule).toEqual({ kind: "cron", expr: "0 18 * * *" })
    expect(r.prompt).toBe("collect release notes")
  })
})

describe("诚实降级", () => {
  test("解析不出周期 → schedule:null,原文整句作指令", () => {
    const r = parseAutomationText("把 README 里的安装步骤更新一下")
    expect(r.schedule).toBeNull()
    expect(r.prompt).toBe("把 README 里的安装步骤更新一下")
  })
  test("孤立时刻不猜周期", () => {
    expect(parseAutomationText("9 点跑一下测试").schedule).toBeNull()
  })
  test("空输入", () => {
    expect(parseAutomationText("  ").schedule).toBeNull()
  })
  test("interval 越界(0 分钟)不接受", () => {
    expect(parseAutomationText("每 0 分钟刷一次").schedule).toBeNull()
  })
})

// DESIGN-v033-plugins-preview-office §4.9(`#1592`):中文输入法打出来的是全角「，」「；」「：」。周期后面跟着它们时,
// 指令不能以标点开头(过去只认半角的 , ; :)。字符用转义写,不依赖编辑器的输入法。
describe("#1592 全角分隔符", () => {
  const FULL = { comma: "，", semicolon: "；", colon: "：" }
  test("周期与指令之间是全角逗号 / 分号 / 冒号 ⇒ 指令不带开头的标点", () => {
    expect(parseAutomationText(`每天早上 9 点${FULL.comma}检查本项目未处理的 TODO 并生成清单`)).toMatchObject({
      schedule: { kind: "cron", expr: "0 9 * * *" },
      prompt: "检查本项目未处理的 TODO 并生成清单",
    })
    expect(parseAutomationText(`每天 18:30${FULL.semicolon}总结今日提交`).prompt).toBe("总结今日提交")
    expect(parseAutomationText(`每周一 9 点${FULL.colon}整理周报`).prompt).toBe("整理周报")
  })
  test("指令末尾的全角标点同样去掉;句中的全角逗号保留", () => {
    expect(parseAutomationText(`每天 9 点${FULL.comma}拉取更新${FULL.comma}再跑测试${FULL.semicolon}`).prompt).toBe(`拉取更新${FULL.comma}再跑测试`)
  })
})

// alpha-code#2000(0.3.5 实机):新建页「每日站会摘要」模板这一句,存下来的指令是「每个  ，汇总昨天合并的拉取请求和还没关闭的议题」
// (~/Library/Application Support/com.tide.codepuppy/state/automations/auto-3c49e864.json 的 prompt)—— 只去掉了「工作日」,
// 「每个」留在指令开头,自动化里的模型把它读成缺了对象的半句话(那次运行的 report.md:「`每个` 后面是一个空位」)。
describe("#2000 「每个工作日」「每个周末」整段是周期", () => {
  test("站会模板原句 ⇒ 指令只剩要做的事", () => {
    expect(parseAutomationText("每个工作日早上 9 点，汇总昨天合并的拉取请求和还没关闭的议题")).toMatchObject({
      schedule: { kind: "cron", expr: "0 9 * * 1-5" },
      prompt: "汇总昨天合并的拉取请求和还没关闭的议题",
    })
  })
  test("每个周末 / 每周末 同理", () => {
    expect(parseAutomationText("每个周末上午 10 点，整理这周的议题")).toMatchObject({
      schedule: { kind: "cron", expr: "0 10 * * 0,6" },
      prompt: "整理这周的议题",
    })
    expect(parseAutomationText("每周末 10 点 备份笔记").prompt).toBe("备份笔记")
  })
})

// SPEC-desktop-execution-feedback AC-09 / BR-09(0.3.9 真机报告 B2):合法时刻原样保留;明确写了越界时刻就指出那一段
// (原输入 UTF-16 偏移,end 不含),不折成 09:00 当真;省略时刻照旧用默认。
describe("AC-09 时刻:合法保留、越界指出片段、省略用默认", () => {
  test("「每个工作日 02:17」「每天下午 3 点 15 分」保留所输入的时刻", () => {
    expect(parseAutomationText("每个工作日 02:17，检查待处理事项")).toMatchObject({ schedule: { kind: "cron", expr: "17 2 * * 1-5" }, time: { kind: "valid" }, prompt: "检查待处理事项" })
    expect(parseAutomationText("每天下午 3 点 15 分，整理当天记录")).toMatchObject({ schedule: { kind: "cron", expr: "15 15 * * *" }, time: { kind: "valid" }, prompt: "整理当天记录" })
  })
  test("「每天 25:61」⇒ invalid-time 指出原输入里的那一段,片段不进任务指令", () => {
    const input = "  每天 25:61，汇总当天待处理事项"
    const result = parseAutomationText(input)
    expect(result.time).toEqual({ kind: "invalid-time", start: 5, end: 10 })
    if (result.time.kind !== "invalid-time") throw new Error("unreachable")
    expect(input.slice(result.time.start, result.time.end)).toBe("25:61")
    expect(result.prompt).toBe("汇总当天待处理事项")
    expect(result.matched).toBe("每天")
  })
  test("中文钟点越界(24 点、9 点 70 分)同样指出,周期照认", () => {
    const pm = parseAutomationText("每个工作日 24 点 同步")
    expect(pm.time.kind).toBe("invalid-time")
    expect(pm.schedule).toMatchObject({ kind: "cron" })
    expect(parseAutomationText("每天 9 点 70 分 备份").time.kind).toBe("invalid-time")
  })
  test("省略时刻 ⇒ none,仍用原有默认 09:00", () => {
    expect(parseAutomationText("每天 检查 CI 状态")).toMatchObject({ schedule: { kind: "cron", expr: "0 9 * * *" }, time: { kind: "none" } })
  })
})
