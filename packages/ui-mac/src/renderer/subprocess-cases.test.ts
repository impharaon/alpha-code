// 要 mock electron、改进程级全局或起子进程的 *.cases.ts 的宿主表(ADR-0014:原来每个 cases 文件一个单用例宿主文件,并成这一张表)。
// 每行在独立的 `bun test` 子进程里跑一个 cases 文件:它们 mock electron / 改进程级全局,bun 的 mock.module 在同一进程
// 里会泄漏到后续文件,所以不能直接放进整包运行。每行断言:退出 0、恰好 `pass` 条通过、0 条失败、恰好跑了 1 个文件
// (子进程一条用例都没跑却 exit 0 时 `0 fail` 恒成立,只看失败数会放行);到 `timeout` 还没结束就杀掉子进程判红。
// 每行的条数是这张表的判据,整张表的行数登记在 scripts/gate-files.tsv。
import { expect, test } from "bun:test"
import { join } from "node:path"

const UI_MAC = join(import.meta.dir, "../..")

type Host = { title: string; cases: string; pass: number; args?: string[]; cwd?: string; timeout: number }

const HOSTS: Host[] = [
  { title: "#1553 附件卡:读取路径标签随引擎能力与登录状态变化、发送前拒绝、读取结果与重新读取、两处缩略图打开看大图对话框(真组件用例)", cases: "test-component/attachment-cards.cases.ts", pass: 6, timeout: 60_000 },
  { title: "#1911 3A 外壳切模式与对话保活、自动化与定制中心挂进新外壳、设置页自动保存(正在保存 / 已保存 / 失败保留选择并重试 / 本地设置损坏重基与恢复)与 ⌘K(分组过滤、按最佳匹配排组、高亮、异步文件、上下回绕、回车执行、Esc 关闭、关闭后焦点回到原处、关了马上又开不丢原处、打开会话的结果自己接管焦点);窗口级输入框通道(只交给目标会话、离开对话即丢弃、不在对话时到的请求不排队);窄栏更新状态条五态互异、ready 回放可安装、未主动检查不显示已是最新;单一顶栏(会话面包屑进外框标题位)、右栏开关、问题与后台活动四个模式都在、归档项目的来源会话照样打开;对话左栏调宽(实时改、松手写、四模式共用、收起为 0)、项目可收起与同名消歧(#1927);头像弹层(#2018 卡片式):尚未读到不当未登录、已登录无邮箱、摘要三类、查看套餐与充值先标记过期、外观 / 版本复制 / 帮助 / 检查更新 / 设置各走自己的入口、换号登出不留旧账号的数、弹层开着时账户现值回来不拆掉焦点所在的按钮", cases: "test-component/app-shell.cases.ts", pass: 62, timeout: 120_000 },
  { title: "#1557 模型目录刷新失败不在全局层(真组件用例)", cases: "test-component/catalog-failure-banner.cases.ts", pass: 3, timeout: 60_000 },
  { title: "#1909 设计系统真组件:七态状态、四态边界、禁用原因、设置行保存态、SchemaForm 校验与多选、DataTable 排序与 CSV、Chart、排队栏与审批卡、Slider 受控按键、RadioGroup 禁用原因项、Tabs 键盘契约(↑↓ 与带修饰键的方向键原样交还)、Tabs.fill 撑满高度(#1929)、Tree 刷新后 Tab 入口不丢(#1994)、左栏受控分隔条与可收起的项目标题(#1927)、附件标签可选中(#1958)、开关的名字与说明落在 input 上(设置行兜底引用标题)", cases: "test-component/design-system.cases.ts", pass: 32, timeout: 120_000 },
  { title: "#1911 Slice 3C 真组件:活动胶囊空闲不占位/先快照后增量/真实取消与回到对话、账户与用量(共享现值、未登录一张引导卡、查看套餐、换号与登出清空)、模型矩阵与密钥测连通、记忆与可回收缓存、上下文圆环、运行环境与 WSL 设置对话框", cases: "test-component/domain-surfaces.cases.ts", pass: 35, timeout: 120_000 },
  { title: "package safe view and admission traverse the production ExtensionHub card and ExtensionDetail paths", cases: "test-component/ext-package-detail-wiring.cases.ts", pass: 18, timeout: 60_000 },
  { title: "项目信任组件:不完整下次再查、已有决定不再查、允许后重载(ext-trust-watcher.cases.ts,3 条)", cases: "test-component/ext-trust-watcher.cases.ts", pass: 3, timeout: 60_000 },
  { title: "SPEC-desktop-execution-feedback AC-03 自动化同次文件的预览请求只交给原会话右栏:本会话且目录对才取走、别的会话或任务后来改到的目录不取(真外壳 + 假引擎)", cases: "test-component/automation-run-preview.cases.ts", pass: 3, args: ["--timeout", "20000"], timeout: 120_000 },
  { title: "desktop-ui-refresh BR-05 首页右栏(文件/终端)按项目挂载、本项目的运行产物请求在唯一预览位打开的真组件用例", cases: "test-component/home-right-panel.cases.ts", pass: 5, timeout: 60_000 },
  { title: "A4 production install card: main progress, engine truth, remount, provenance and management", cases: "test-component/hub-install-card.cases.ts", pass: 24, args: ["--max-concurrency", "2"], timeout: 60_000 },
  { title: "定制中心三页结构:页签、页头、列表行、「添加 ▾」、已安装与系统分段、缺什么直接说、默认关闭与待生效、本机文件条目(真 useExtensions + 真 ExtensionHub)", cases: "test-component/hub-three-pages.cases.ts", pass: 98, args: ["--max-concurrency", "2"], timeout: 120_000 },
  { title: "needs_auth 从引擎状态一路走到用户能点的按钮(真 useExtensions + 真 ExtensionHub)", cases: "test-component/mcp-needs-auth-wiring.cases.ts", pass: 15, timeout: 120_000 },
  { title: "REQ-126 CODE-D 新对话页工作区选择器与切目录内容保护的真组件用例;#2018 首页 / 新对话首发即上屏与没受理撤回;#2024 首发晋升后不回写已移除的草稿;首发待核实与只读核实交接、在途重挂原文附件不丢、明确未受理可重试、旧回执晚到不拿走新草稿、审核途中切走被拦后原文附件仍在(15 例)", cases: "test-component/new-session-workspace.cases.ts", pass: 85, timeout: 60_000 },
  { title: "BC4 shared package token dialog uses main declarations and one credential writer", cases: "test-component/package-account-dialog.cases.ts", pass: 19, args: ["--max-concurrency", "2"], timeout: 60_000 },
  { title: "REQ-128 `#810` 三个生产安装入口经同一个 useExtensions 方法出站并接引擎重扫", cases: "test-component/package-install-engine-reload.cases.ts", pass: 13, timeout: 120_000 },
  { title: "BC1 production source results render real records, isolate selection, and follow the current query", cases: "test-component/plugin-source-results.cases.ts", pass: 19, args: ["--max-concurrency", "2"], timeout: 60_000 },
  { title: "the production ExtensionDetail header states the recorded artifact digest, or says it is not recorded; a document tool's runtime section reads the bundled runtime (#1564)", cases: "test-component/receipt-artifact-display.cases.ts", pass: 6, timeout: 60_000 },
  { title: "#1951 打开自动化运行会话:路由交接绑定目标服务器,看着自动化会话时去首页 / 主引擎会话切回用户在浏览的服务器;其间用户在浏览的服务器的事件流与连接器登录一直可用", cases: "test-component/automation-run-route.cases.ts", pass: 9, timeout: 120_000 },
  { title: "#1911 3D-2 会话工作区槽位挂进生产外壳(fake-engine):停靠区排队输入(移除后立刻刷新、退回编辑与草稿合并、撤回途中换会话原文回原会话 #1994)、同一项目里换会话不重挂输入框(#2000)、上下文圆环、会话菜单、右栏角标与本机插件离开守卫、审查评论标签跳回那一行(#1958)、停止回答快捷键(#2000)、回答进行中与答完模型区不闪、时间线模型名跟着模型清单更新(#2000)、停止生成即见「正在停止」与失败恢复、真实中断时随帧读取 503 仍可发下一条、待送输入在时间线与排队栏只显示一处(AC-06)、同会话连发两条的回合记点按提交归因(含工具先行,§4.6)、只有附件的排队消息写文件名且退回编辑带回附件", cases: "test-component/session-mounted-slots.cases.ts", pass: 25, args: ["--timeout", "20000"], timeout: 120_000 },
  { title: "#1911 会话三块界面真组件:时间线富块(挂载/坏格式/离线流程图与晚到结果丢弃/流式不重挂/排序导出展开/高度占位/[mm:ss])、右栏唯一预览与前后历史、右栏页签铺满高度(#1929)、页签角标/运行点/预览标题就地更新不重挂正文、文件页签、云产物下载卡、停靠审批与阻断同意分离、连接器多选表单与排队输入;设置「自动批准权限」开关", cases: "test-component/session-preview-surfaces.cases.ts", pass: 37, timeout: 120_000 },
  { title: "#652 会话内连发三条:第 2、3 条真发出去并渲染出回复;#2018 发送即上屏(文字 0 ms 上屏、被拒撤回、在跑时进排队区)与未发送草稿跨重挂留存", cases: "test-component/session-second-send.cases.ts", pass: 18, timeout: 60_000 },
  { title: "use-projects 恢复语义(8 例)+ REQ-126 供给回报(2 例)+ #692 非 Git 侧栏与 #2000 F1 不为列表起实例(1 例)+ #882 catalog.updated 接线(1 例)+ REQ-236 首页斜杠命令档位(1 例)+ #1560 首发显式模型(1 例)+ #1739 session.idle 取账户现值(1 例)+ #2021 首页只附音视频(1 例)+ 首发建会话回执丢失按预铸 id 读回(1 例)+ 侧栏复制对话内容带排着的输入、恰逢送达不漏不重(1 例)", cases: "test-component/use-projects.cases.ts", pass: 22, timeout: 120_000 },
]

test.each(HOSTS)(
  "$title",
  async ({ cases, pass, args = [], cwd = ".", timeout }) => {
    const child = Bun.spawn([process.execPath, "test", ...args, join(UI_MAC, cases)], {
      cwd: join(UI_MAC, cwd),
      env: process.env,
      stdout: "pipe",
      stderr: "pipe",
    })
    const guard = setTimeout(() => child.kill(), timeout)
    const [stdout, stderr, exitCode] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited])
    clearTimeout(guard)
    const output = `${stdout}${stderr}`
    expect(exitCode, output).toBe(0)
    expect(output.match(/^\s*(\d+) fail$/m)?.[1], output).toBe("0")
    expect(output.match(/^\s*(\d+) pass$/m)?.[1], output).toBe(String(pass))
    expect(output.match(/Ran \d+ tests? across (\d+) files?/)?.[1], output).toBe("1")
  },
  180_000,
)
