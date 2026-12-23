---
id: VERIFY-2026-12-22-c5-foundation-proof
title: "C5 首个场景：设置与对话在正式装配上走通"
kind: verification
status: active
summary: "在正式生产装配与真实无头 Rune 窗口上证明设置落盘重开（Path A）、经受管引擎受理对话、中途停止与断流只读对账不重发（Path B），以及记忆、推理摘要与自动批准在运行中的引擎上生效（Path C）；附设置字段逐项消费表。"
owners: [owner]
last_reviewed: 2026-12-23
---

# C5 首个场景：设置与对话在正式装配上走通

日期 2026-12-22。基线 `alpha-code@619a3d0991`，代码与场景在分支 `foundation-proof`，到提交 `fix(desktop): 字号改为一行可步进、可输入，页面在窗口内滚动` 为止，已含 R1 审查的修复（见文末）。规格 `alpha-work@624bdac`。依据 ADR-036#generation、ADR-048#sovereignty、ADR-059#runtime、ADR-060#boundaries、ADR-062#governance、ADR-063#entry。

2026-12-23 补充：分支 `native/s2c-c5-settings-consumption-proof`，基线 `alpha-code@5ecc903e40`，代码与场景到提交 `6599a343a2`。新增路径 C 和「设置字段消费表」，全部用例重跑一次，读数在 [`c5-evidence.json`](c5-evidence.json)。路径 A、B 两节的表是 2026-12-22 的记录，重跑结论相同。

## 命令

```sh
export CARGO_TARGET_DIR=<工作树以外的目录>   # bun 须在 PATH
cargo test --manifest-path codepuppy-desktop/Cargo.toml -p codepuppy-desktop --test foundation_proof_c5 -- --nocapture
```

macOS arm64、Bun 1.4.4。6 个用例全部通过，约 12 秒（2026-12-22 时为 4 个用例、约 6.6 秒）。场景不看任何环境变量，缺 `bun` 直接失败。文件只在 macOS 编译，因为进程、套接字的查证和断线都用 macOS 的手段。

## 真实部件

`CompositionProfile::Production` → `Runtime<WindowShell>`（无头 Rune，两个窗口）→ `DesktopHost` → `ManagedEngineActivator` → `ManagedEngineSupervisor` → `pipe-parent-port.mjs` → [`tree-engine.ts`](../../../codepuppy-desktop/crates/codepuppy-engine/src/managed/fixtures/tree-engine.ts) → 仓库自己的 `startEngine` 加 `@codepuppy/ext` → 本机模型端点。

由测试提供的是电脑以外的东西、几处宿主接缝和观察点：

- 模型是测试进程里 `127.0.0.1` 随机端口上的 OpenAI 兼容流式服务，记录每个请求，不收费。未安排回答的回合得到 400，多发一次就会失败。
- 登录由测试的 HTTP 接缝应答。时钟是测试时钟，随机数与各类 ID 由测试的发生器给出。
- `MasterKeyStore` 与 `BrowserOpener` 也是测试接缝：没有读写系统钥匙串，没有打开真实浏览器。
- 工作目录由测试预先建好，并作为配置交给宿主，没有经过系统的目录选择框。
- `Observed` 包在激活器外，原样转交并计数，也记下引擎收到的每个审批答复。它还能丢掉引擎**已经给出**的回执、推迟事件，用来造出「已受理但未确认」。
- 数据根里预先放好上次运行留下的引擎模型表和已应用平台目录。

## 路径 A：设置

| 观察 | 结果 |
| --- | --- |
| 首帧前 / 首窗后 | `L0` / `L1`，引擎进程 0，受观察接缝上的渲染线程等待为 0（范围见「没有证明的」） |
| 窗口 | 首次启动两个窗口都是 1280×720，重开后用应用的默认尺寸 960×720 |
| 窗口 1 按键 | 后续消息 `Queue → Steer`，字号 `14 → 8 → 72 → 17`，逐次提交 |
| 可达性 | 字号 14 与 17 时，字号、三个字体框、两个字体按钮、三个主题选项都完整落在页面可视区内，不用滚动。72 时滚动可达，并能改回 |
| `U/settings.json` | 其中已提交的 `CodePuppySettings`（`ui` 段）与预期值逐字段相等，权限 `0600`，没有 `default.dat` 和 `state/ui`。文件的其他段不在比较之内 |
| 两个窗口 | 同一新 `RevisionToken`，绘制所用字号都是 17。各自的页面、主题、草稿不变 |
| 退出后在同一数据根重开 | 值、修订号、两页控件的绘制结果与退出前一致 |

## 路径 B：对话

| 步骤 | 观察 |
| --- | --- |
| 发送前 | `L0 → L1 → L2`，登录、选目录、选模型、输入草稿都不启动引擎，进程 0 |
| 按下发送 | 按键约 3 ms 返回，引擎仍在 `Starting`，窗口 2 照常输入。含引擎冷启动，约 2 秒后出现回复 |
| 引擎 | `L3`，进程 1 个，连接 1 条（事件流）。无口令的 `/api/info` 得 401 |
| 受理 | 提示 1 次，引擎历史中的 `MessageId` 就是预先生成的那个，全量扫描 0 |
| 模型 | 本回合请求 1 次，`POST /v1/chat/completions`，Bearer 是当前账户的 `model.invoke` 令牌，正文是输入的原文 |
| 界面 | 窗口 1 显示 `你好 foundation proof 🐶` 与 `foundation-reply-ok`，草稿清空。窗口 2 的 `window 2 untouched` 保留 |
| 停止 | 第 2 回合的提示调用还没返回时按停止。记录到的次序是「回执被扣住 → 中断到达 → 中断得到应答 → 回执放行」，扣住回执的闸门没有超时。模型端看到连接断开，引擎进程不变，没有多余请求 |
| 回执丢失 | 第 3 回合回执与随后的自动查询都丢失，草稿保留并出现「对账」。按下之前先越过空闲时限，引擎没有被回收，进程不变。按下后按原 `MessageId` 只读查到，发送仍为 1 次 |
| 事件流断开 | 回合中途切断真实套接字，自动重连，缺口由历史补齐，每条消息只出现一次 |
| 租约 | 另一用例：回合进行中越过空闲时限，引擎保留。引擎报告回合结束后越过同一时限，进程退出 |
| 凭据与路由 | 另一用例，账户不变：令牌更新后，同一进程的下一次请求就用新令牌。平台地址改变或新增 BYOK key 后，下一回合换新引擎，对话接着原来的历史，旧地址不再收到请求 |
| 退出 | 用时约 0.2 秒，断言不超过给定的 20 秒预算。`stopped 1`、`owned_children_remaining 0`、`unconfirmed_work 0`，进程组不存在，端口拒连 |

计数（一次完整运行）：引擎启动 1，提示发送 3，回合模型请求 3，中断 1，只读查询 2，事件流连接先后 2 条（断开前后各 1），历史读取 2，受观察接缝上的渲染线程等待 0，残留子进程 0。

**另有 1 次模型请求**：新会话由引擎自己请求一次标题（[`title.ts`](../../../packages/core/src/session/title.ts)），同样只到本机端点。「一个回合一次请求」不含它。

关联标识：会话 `ses_019af232b200_00000000000000c5_000000000008`，提示 `msg_019af232b200_00000000000000c5_000000000009`、`…18`、`…25`。引擎租约按 `req_…` 记录，首个为冷启动（`…10`），其后均命中已运行的实例。

## 路径 C：运行中的对话跟随设置

两个用例。两个窗口，一个是对话，一个是设置页，设置都由按键改动并落盘。每个用例从头到尾是同一个引擎进程，启动 1 次，受观察接缝上的渲染线程等待 0。

记忆：读的是模型端收到的 HTTP 请求正文里 `Long-term memory the user saved in Code Puppy for …` 之后的内容。

| 回合 | 设置 | 请求里的记忆 |
| --- | --- | --- |
| 1 | 还没有记忆 | 无 |
| 2 | 项目文件里 1 条已确认、1 条未确认，设置页存下「所有项目」1 条 | 项目条目，然后是「所有项目」条目。未确认的那条从未出现在任何请求里 |
| 3 | 最多带入条数改为 1 | 只剩项目条目 |
| 4 | 关闭「在对话中带入记忆」 | 无 |
| 5 | 重新打开 | 项目条目。记忆本身没有丢 |

推理摘要：模型回了 `reasoning_content`。开关关着时页面没有这一行，打开后出现，再关又消失，已有的回复不变。

自动批准：用户自己的 `config.jsonc` 要求 `shell` 逐次询问，命令由引擎真实执行。

| 步骤 | 观察 | 引擎收到的答复 |
| --- | --- | --- |
| 开关关，运行命令 | 出卡片，等满 0.5 秒仍在，按「允许一次」后执行 | 允许 |
| 开关开，运行命令 | 不停在卡片上，命令执行，回合继续 | 允许（一次性） |
| 开关开，写工作区外的文件 | 出卡片并一直等。按「拒绝」，文件没有写出 | 拒绝 |
| 开关开，托管策略含本版本不认识的 `killSwitch` | 出卡片并一直等。按「拒绝」 | 拒绝 |
| 开关再关，重复第二步的命令 | 又要询问 | 允许 |

结束时规则文件不存在：自动批准没有留下任何长期规则。

反向验证：断开记忆的连接，第 2 回合的请求里没有记忆，用例失败；让开关恒为关，第二步的命令停在卡片上，用例失败。随后已还原。

## 设置字段消费表

从 `U/settings.json`（`UserSettingsV1`）查到用它的代码。「只存」表示值能改、能存、能在重开后保留，但原生桌面没有代码按它行事。

| 字段 | 使用方 | 结论 | 证据 |
| --- | --- | --- | --- |
| `ui.general.followup` | `application/mod.rs` 的 `followup`：回车与发送的投递方式、状态栏 | 生效 | 路径 A |
| `ui.general.showReasoningSummaries` | `application/conversation.rs` → 对话页的行 | 生效 | 路径 C |
| `ui.general.openFilesWith` | 无 | 只存。V1 用它选打开文件的编辑器 | 查代码 |
| `ui.general.shellToolPartsExpanded`、`editToolPartsExpanded` | 无。对话页的工具卡没有展开状态 | 只存 | 查代码 |
| `ui.general.autoSave`、`releaseNotes`、`showFileTree`、`showNavigation`、`showSearch`、`showStatus`、`showTerminal`、`showSessionProgressBar`、`showCustomAgents`、`mobileTitlebarPosition`、`shouldDisplayTabsToast` | 无 | 只存。V1 的 `packages/ui-mac` 除设置页、适配器和初始值外也没有读取方 | 查代码 |
| `ui.appearance.fontSize` | `application/frame.rs` → `DesktopTheme` | 生效 | 路径 A |
| `ui.appearance.sans`、`mono`、`terminal` | 无。`DesktopTheme::for_env` 只收字号 | 只存 | 查代码 |
| `ui.keybinds` | `application/input.rs` → `CommandRegistry` | 生效 | `wave1_settings_memory_deeplink` |
| `ui.permissions.autoApprove` | `application/approvals.rs` → 权限域 `evaluate` | 生效（本次接通） | 路径 C |
| `ui.memory.inject`、`maxItems` | `composition/local.rs` 的 `MemoryContext` → `memory-context/` → 引擎每次请求现读 | 生效（本次接通） | 路径 C |
| `ui.models.newChat` | `application/mod.rs` 的 `sync_preference` → 模型域 | 生效 | `codepuppy-models` 的 `issue_2000_*` |
| `ui.notifications.agent`、`permissions`、`errors` | 无。原生桌面没有系统通知适配器 | 只存。V1 有 | 查代码 |
| `ui.sounds.*`（6 个字段） | 无。原生桌面没有播放声音的适配器 | 只存。V1 有 | 查代码 |
| `desktop.defaultServerUrl`、`wslServers`、`pinchZoomEnabled` | 无。设置域有写入方法，应用没有调用，也没有读取 | 只存 | 查代码 |
| `updater.ready` | 无。同上，更新器还没有接入 | 只存 | 查代码 |
| `endpoints.web` | 登录与换取令牌、钱包页、对话存档，引擎出网名单 | 生效 | 查代码 |
| `endpoints.platform` | 模型路由（引擎启动参数）、云端工具（搜索、抓取等），引擎出网名单 | 生效 | 「凭据与路由」用例 |
| `endpoints.cloud` | 云任务与账户状态的地址 | 生效 | 查代码 |
| `endpoints.account` | 只进入引擎出网名单，没有请求直接发往它 | 部分生效 | 查代码 |
| `endpoints.mcp` | 无。能解析、能显示，没有请求用它 | 只存 | 查代码 |

`bindings/{models,settings}.rs` 填的页面属性都有来源，没有断开的。上面「只存」的字段要接在对话页、主题、平台适配器或更新器里，不在本次写入范围内。

## 在源头修复的共有缺陷

| 缺陷 | 影响 | 修复 | 回归 |
| --- | --- | --- | --- |
| 正式装配给引擎空的凭据表，也不给平台模型地址 | 任何模型都调不通 | `account_link.rs`、`engine.rs`、`managed_engine.rs`、`production.rs` | `production_composition_g6`：`an_engine_is_started_with_the_model_route_and_credentials_of_its_account` |
| 数据根经符号链接到达时，引擎收到的不是真实路径 | ext 拒绝，引擎启动失败 | `managed_engine.rs` | `production_composition_g6`：`the_fence_and_the_engine_know_the_same_listening_proxy` |
| 余额未知被当成负余额且无有效套餐 | 平台模型全部不可选 | `codepuppy-models/src/resolve.rs` | `a_platform_model_is_offered_until_the_account_is_known_to_be_unable_to_pay` |
| 字号只列 8 个固定值 | 17 等合法值选不到 | `feature-settings` | `every_font_size_from_eight_to_seventy_two_can_be_stepped_to_and_typed` |

## R1 审查与修复

审查方 `codex / gpt-6.3-astra`（`xhigh`），对象是提交 `7c1ab8868d`，结论 `FIX-THEN-MERGE`：0 个 Blocker、5 个 Major、4 个 Minor，没有提出新限制。9 项全部已改。

| 发现 | 修复 | 证据 |
| --- | --- | --- |
| M1 路由、凭据与 BYOK key 分次读取，切换账号时可能拼在一起 | `AccountService::model_access` 在一次加锁内核对 epoch 并取全，启动引擎前再核对一次 | `a_switch_of_accounts_never_mixes_what_an_engine_calls_models_with`（改前失败） |
| M2 同一账号的路由或凭据变化后，仍在用旧值 | 只记摘要、不记原文。凭据推送给运行中的引擎，路由或 key 变化则为下一次请求换引擎 | 本场景的「凭据与路由」用例（改前收到旧令牌）、`an_engine_that_calls_models_the_earlier_way_ends_for_the_next_prompt_and_for_nothing_else` |
| M3 结果未知的提示提前放掉租约 | 租约保留到确认不存在、回合结束、停止或窗口关闭 | 本场景第 3 回合、`a_prompt_nobody_knows_the_engine_took_keeps_the_engine_until_that_is_known`、`an_unconfirmed_prompt_keeps_the_engine_for_as_long_as_its_window_can_look_for_it` |
| M4 65 行字号列表把字体与主题挤出窗口 | 一行「减小 / 输入 / 增大」，页面在标签栏与状态栏之间滚动 | 路径 A、`every_appearance_control_is_within_reach_in_the_window_a_user_gets`、`a_page_taller_than_the_window_scrolls_between_the_tabs_and_the_status_strip` |
| M5 停止的先后只靠闸门，超时也会通过 | 记录次序，并断言闸门没有超时 | 路径 B 的「停止」 |
| m6 余额用语与用例 | 行为不变：零余额可用，只有负余额且无有效套餐才不可用，未读到不拒绝 | `only_a_negative_balance_without_an_active_plan_is_known_to_be_unable_to_pay` |
| m7 真实路径只在一侧规范化 | 两侧都用 `directory_identity`，并要求交给引擎的就是真实路径 | `the_fence_and_the_engine_know_the_same_listening_proxy` |
| m8 退出没有量时间 | 断言实际用时不超过给定预算 | 四个用例的退出 |
| m9 本文范围写得过宽 | 已按实际范围改写 | 本文 |

M3 与 M5 的场景断言另做过反向验证：让中断等提示返回，或让未知结果放掉租约，场景都在对应断言处失败，随后已还原。

修复后的检查：`codepuppy-account`、`codepuppy-models`、`feature-settings`、`codepuppy-ui`、`codepuppy-engine`、`codepuppy-desktop` 六个包 589 个测试全部通过，`fmt`、`clippy -D warnings`、原生架构检查（G1–G7、G11）与其 47 个快速测试通过。

## 没有证明的

- 引擎从源码在 Bun 上运行，握手版本报 `local`。没有进入系统围栏（ADR-051#sandbox），也不含连接器启动器、远程技能确认和代理环境。安装包内的 `sidecar.js` 加 Node 未在此验证。
- 渲染线程等待为 0 只指生产装配里包了 `Watched` 的接缝：HTTP、浏览器、`MasterKeyStore`、工作目录访问和引擎模型表文件。其余读写不在计数内。
- 对外流量：端点全部指向本机，两次抽查引擎进程组的连接对端都是 `127.0.0.1`。这是抽样，不是抓包。
- 引擎仍是仓库当前代次，不是 2.6.7。附件、未信任项目、BYOK 与自定义服务商、Windows 不在本场景内。
- 审批只走了命令、工作区外写入和托管策略三种。电脑操作、出网连接、安装、云派发、目录授权和规则文档损坏时仍由用户回答，由 `application/engine_events.rs` 的用例在进程内引擎上证明，没有经过真实引擎。
- 默认助手运行命令不询问，卡片来自用户自己的询问规则。原生桌面还没有权限档选择。
- 原生桌面没有托管审批策略的来源与格式。这里只证明了：读不懂的托管文件让每个调用都等用户。V1 写的内置助手、技能、命令策略由引擎自己执行，不算审批上限。
- 在应用之外直接改记忆文件，要到桌面下一次读取或写入记忆时才进入引擎。设置文件读不出来时，记忆的改动也暂不送达。
- `EngineHttpReady` 与 `ExtensionActivated` 两个启动里程碑没有任何写入方，启动报告总显示未发生。阶段 `L0–L3` 是真实读数，里程碑耗时不能引用。
- 原生桌面还不会读取账户余额，也不会自己写入已应用平台目录，本场景里的目录是预置的。
- 受管引擎向宿主提出的扩展、云端、固定文件等请求一律得到「不提供」。
