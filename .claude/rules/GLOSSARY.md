# 术语表(GLOSSARY)

> 防 AI 幻觉术语。领域特有 / 项目内部 / 英文缩写 / 易引歧义的词都写这里。

> Electron、ui-mac、SolidJS、旧 SDK 和历史包数量仅解释旧客户端。原生端的设计系统、进程和上游版本以 ADR-059、ADR-060、ADR-061 和当前锁文件为准。

## 业务域术语
- **alpha-code** — 本项目。基于 opencode 的桌面编码 agent 产品(macOS 首发 + Windows,ADR-026;面向多用户 + 云多租户);**后端**薄定制层 + **前端**全面接管(ADR-056)、opencode 上游源码只读,云平台为独立运行时(见 平台仓多租户方案)。
- **opencode** — 上游基座(`anomalyco/opencode`),Bun+TS+Effect+SolidJS 的 AI 编码工具 monorepo(27 包)。本仓库是其 **fork**(非 submodule;ADR-005),经 `merge dev → alpha` 追平上游、无 pinned commit。
- **隔离接缝(isolation seam)** — opencode 官方提供、可在不改源码下扩展的入口:plugin hooks、`.opencode/*` 文件、MCP、SDK 驱动的前端。
- **定制中心(Extension Hub)** — alpha 自有的扩展管理界面(`ui-mac` renderer),浏览/安装/管理五类扩展:连接器(MCP)/技能(skill)/Agent/插件(plugin)/套件(bundle),外加云能力与自动化(REQ-020/021,规划中)。v3 起全类型通用化(ADR-014#hub v3 / REQ-018)。
- **插件(plugin) vs 套件(bundle)**(易混,D4 拍板澄清)— **插件** = opencode 引擎插件(hooks + 自定义工具的 JS 模块),**装不了** skill/agent;**套件** = alpha 自定义的组合安装清单(可含 MCP+skill+plugin+agent,安装时扇出)。与 Claude Code「plugin=大礼包」心智不同,勿混。
- **渠道根 U** — ADR-052 与 ADR-053 定义独立数据根。用户偏好在 settings.json，能力配置在 config.jsonc，凭据和应用状态分别归 credentials/ 与 state/。
- **安装账本** — 以 U/state/packages.db 为准，区分安装、启用、授权与实际运行状态。安装与来源校验见 ADR-028#source 和 ADR-052。
- **扩展生效** — 分开确认安装提交与引擎激活，按实际运行时验证生效或待生效。
- **项目内容边界** — 见 ADR-019#project、ADR-030 与 ADR-049，不把历史目录映射当作现行安装契约。
- **引擎配置** — 按渠道设置和能力配置派生。原生端保留单一偏好写入者和独立项目根。
- **薄定制层** — **仅指后端**:alpha 后端自有代码应远小于 opencode 体量(目标 < 5%),只经接缝叠加、不改上游源码。**前端不再适用**——ADR-056 起前端由 alpha 全面接管(厚定制层),见 [[前端接管]]。

- **输入语法分工(`/` vs `@`/`+`)**(用户拍板 2026-07-09 两轮:REQ-072 B 案立 v1,REQ-073 拍板修订 v2,**固化规则勿漂移**)— `/` = **显式执行一个动作**:命令 + 技能(技能的手动触发通道;技能另有模型按描述自动装载的路)+ MCP 生成命令 + 单条 `/agents` 管理入口;`@` 与 `+` = **装配本条消息**(同一统一弹窗的两个触发器):引用(指派子 agent / 引用文件)· 附加(文件、终端)· 模式(计划模式等主档切换)。**agent 不逐个平铺进 `/`**;**主档(build/plan)是"模式"、不进 Agent 引用节**;内部档(alpha-automation 系)任何弹窗不可见。一句话:斜杠回答"执行什么",@/+ 回答"这条消息怎么组装——让谁干、带上什么、用什么模式"。
- **command vs skill**(易混,与 Claude Code 心智一致)— **skill** = SKILL.md 能力包,模型可按描述**自动装载**,引擎同时为其生成同名 command 作显式入口;**command** = 纯模板展开,**只有**显式 `/name` 一条触发路。定制中心不单列 command tab(ADR-014#hub O2)。
- **出厂技能(factory skills)基线 = 7 件**(REQ-082 盘点落档,2026-07-09;真源 = `factory-skills.ts:FACTORY_SKILL_IDS`,守卫 = `assert-seed-assets.sh`)— skill-creator(造技能)· agent-creator(造 agent)· customize-alpha(引擎配置/治理/定制中心约定)· integrate-project(外来 `.claude`/`.agents` 导入,ADR-024)· alpha-workspace(`~/Alpha` 目录契约,ADR-025#workspace)· cloud-dispatch(云派发契约/预算/数据边界,ADR-021)· office-docs(办公文档连接器选型 + xlsx 惯例 + PDF 缺口补位,REQ-080)。随 app 打包、经 `skills.paths` 直指随包资源(REQ-065 纯度通道,不落 `.alpha`);新增出厂技能三处同改:资源目录 + FACTORY_SKILL_IDS + seed 守卫。

## 技术栈术语(opencode 侧,会在设计/实现里频繁出现)
- **`@opencode-ai/sdk`** — 由 server OpenAPI 生成的 HTTP/SSE 客户端(v1 `/…` + v2 `/api/*`)。旧版 SDK 接口。原生桌面使用 engine 适配层。公开 MIT。
- **`@opencode-ai/plugin`** — 插件/hook 类型契约包。server 插件签名 `(input, options) => Hooks`。公开 MIT。
- **`.opencode/`** — 上游项目级扩展目录。应用实际读取必须遵守 ADR-049 的项目配置与信任边界。
- **Hooks** — 插件可挂的回调:稳定的 `tool/event/config/auth/provider/chat.*/permission.ask/tool.execute.*/tool.definition/shell.env`,以及 unstable 的 `experimental.*`。
- **`AppInterface`** — `packages/app/src/app.tsx` 导出的渲染器挂载入口(props:`defaultServer/servers/router/...`)。仅解释历史接入，原生端按 ADR-060。
- **`Platform`** — `packages/app/src/context/platform.tsx` 的 host 能力接口(~40 方法:通知/选择器/更新器/存储/剪贴板/fetch…)。旧客户端历史接口。
- **`ui-mac`** — alpha 桌面外壳包(`packages/ui-mac`,Electron)。**历史名**:立项时 Mac-only;自 ADR-026 起同时承载 Windows,包名保留不改(改名 = 全仓 churn 零收益)。平台差异唯一运行时分叉点 = `src/main/platform/*`(seam,ADR-026)。
- **platform seam** — ADR-026 引入的平台差异收敛点:`ui-mac/src/main/platform/{index,darwin,win32}.ts` 按 `process.platform` 导出单例适配器(命令探测/DB 安全带/密钥文件保护/应用菜单/编辑器映射/CSP 谓词)。纪律:新代码禁止散落 `process.platform` 分支,一律走 seam;存量守卫渐进收编。
- **sidecar** — 自有的独立 HTTP 进程(Hono/Bun),用于提供 opencode server 没有的接口;内部经 SDK 调 opencode。也指 desktop 内嵌 opencode server 的子进程。**桌面单机下 Electron main-IPC(`*-ipc.ts` + `window.api`)即其等价物**(承载 alpha 自有 HTTP/RPC 能力的进程边界,免本地端口/鉴权);真 HTTP sidecar 仅在出现非 renderer 客户端需求时才建(见 ADR-002 修订 C8)。
- **System Context** — opencode 注入给模型的结构化上下文(见 `opencode/CONTEXT.md`);其 registry 不对外开放,自定义注入走 `experimental.chat.*.transform`。
- **~~submodule pin~~**(已废,ADR-005 fork pivot)— 原"钉死 opencode commit"概念;fork 模型下升级 = `git merge dev`,**无 pin**。

## 缩写
- **ADR** — Architecture Decision Record(架构决策记录,见 DECISIONS.md)。
- **SSE** — Server-Sent Events;opencode 的实时事件单条流 `GET /api/event`。
- **PTY** — 伪终端;opencode 唯一用裸 WS 的地方(每终端一条)。
- **B+A** — 历史挂载与换肤方案，现行产品界面权威见 ADR-056。

## 避免使用的词
- **~~用户~~** → 用具体画像("power user 终端 / **非技术用户(小白)** / 租户 / 平台运营者");pivot 后不再特指"作者本人"。小白自 2026-07-05(REQ-008 D3)为正式画像,分期服务(文档先行 → REQ-026)。
- **~~改 opencode~~** → 必须明确是"改 `.opencode/` 配置(可)"还是"改 `opencode/packages` 源码(禁)"。

## 外部术语
- Effect (v4) — opencode 内部的 TS 函数式运行时框架。见 github.com/Effect-TS/effect-smol。
