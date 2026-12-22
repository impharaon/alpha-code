# C5 首个场景：设置与对话在正式装配上走通

日期 2026-12-22。基线 `alpha-code@619a3d0991`，代码与场景在分支 `foundation-proof`，到提交 `test(desktop): 首个 C5 场景在官方引擎上走通设置与对话` 为止。规格 `alpha-work@624bdac`。依据 ADR-036#generation、ADR-048#sovereignty、ADR-059#runtime、ADR-060#boundaries、ADR-062#governance、ADR-063#entry。

## 命令

```sh
export CARGO_TARGET_DIR=<工作树以外的目录>   # bun 须在 PATH
cargo test --manifest-path codepuppy-desktop/Cargo.toml -p codepuppy-desktop --test foundation_proof_c5 -- --nocapture
```

macOS arm64、Bun 1.4.4。3 个用例全部通过，约 3.2 秒，此前连跑 6 次均通过。场景不看任何环境变量，缺 `bun` 直接失败。文件只在 macOS 编译，因为进程、套接字的查证和断线都用 macOS 的手段。

## 真实部件

`CompositionProfile::Production` → `Runtime<WindowShell>`（无头 Rune，两个窗口）→ `DesktopHost` → `ManagedEngineActivator` → `ManagedEngineSupervisor` → `pipe-parent-port.mjs` → [`tree-engine.ts`](../../../codepuppy-desktop/crates/codepuppy-engine/src/managed/fixtures/tree-engine.ts) → 仓库自己的 `startEngine` 加 `@codepuppy/ext` → 本机模型端点。

由测试提供的只有电脑以外的东西和观察点：

- 模型是测试进程里 `127.0.0.1` 随机端口上的 OpenAI 兼容流式服务，记录每个请求，不收费。未安排回答的回合得到 400，多发一次就会失败。
- 登录由测试的 HTTP 接缝应答。时钟是测试时钟。
- `Observed` 包在激活器外，原样转交并计数。它还能丢掉引擎**已经给出**的回执、推迟事件，用来造出「已受理但未确认」。
- 数据根里预先放好上次运行留下的引擎模型表和已应用平台目录。

## 路径 A：设置

| 观察 | 结果 |
| --- | --- |
| 首帧前 / 首窗后 | `L0` / `L1`，引擎进程 0，渲染线程同步 I/O 与网络均为 0 |
| 窗口 1 按键 | 后续消息 `Queue → Steer`，字号 `14 → 17` |
| `U/settings.json` | 与预期文档逐字段相等，权限 `0600`，没有 `default.dat` 和 `state/ui` |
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
| 停止 | 第 2 回合的提示回执还没回来时按停止，`Interrupt` 1 次并先行送达，模型端看到连接断开，引擎进程不变，没有多余请求 |
| 回执丢失 | 第 3 回合回执与随后的自动查询都丢失，草稿保留并出现「对账」。按下后按原 `MessageId` 只读查到，发送仍为 1 次 |
| 事件流断开 | 回合中途切断真实套接字，自动重连，缺口由历史补齐，每条消息只出现一次 |
| 租约 | 另一用例：回合进行中越过空闲时限，引擎保留。引擎报告回合结束后越过同一时限，进程退出 |
| 退出 | `stopped 1`、`owned_children_remaining 0`、`unconfirmed_work 0`，进程组不存在，端口拒连 |

计数（一次完整运行）：引擎启动 1，提示发送 3，回合模型请求 3，中断 1，只读查询 2，事件流连接先后 2 条（断开前后各 1），历史读取 2，渲染线程同步等待 0，残留子进程 0。

**另有 1 次模型请求**：新会话由引擎自己请求一次标题（[`title.ts`](../../../packages/core/src/session/title.ts)），同样只到本机端点。「一个回合一次请求」不含它。

关联标识：会话 `ses_019af232b200_00000000000000c5_000000000008`，提示 `msg_019af232b200_00000000000000c5_000000000009`、`…18`、`…25`。引擎租约按 `req_…` 记录，首个为冷启动（`…10`），其后均命中已运行的实例。

## 在源头修复的共有缺陷

| 缺陷 | 影响 | 修复 | 回归 |
| --- | --- | --- | --- |
| 正式装配给引擎空的凭据表，也不给平台模型地址 | 任何模型都调不通 | `account_link.rs`、`engine.rs`、`managed_engine.rs`、`production.rs` | `production_composition_g6`：`an_engine_is_started_with_the_model_route_and_credentials_of_its_account` |
| 数据根经符号链接到达时，引擎收到的不是真实路径 | ext 拒绝，引擎启动失败 | `managed_engine.rs` | `production_composition_g6`：`the_fence_and_the_engine_know_the_same_listening_proxy` |
| 余额未知被当成余额用尽 | 平台模型全部不可选 | `codepuppy-models/src/resolve.rs` | `a_platform_model_is_offered_until_the_balance_is_known_to_be_used_up` |
| 字号只列 8 个固定值 | 17 等合法值选不到 | `feature-settings` | `every_font_size_from_eight_to_seventy_two_can_be_chosen` |

## 没有证明的

- 引擎从源码在 Bun 上运行，握手版本报 `local`。没有进入系统围栏（ADR-051#sandbox），也不含连接器启动器、远程技能确认和代理环境。安装包内的 `sidecar.js` 加 Node 未在此验证。
- 对外流量：端点全部指向本机，两次抽查引擎进程组的连接对端都是 `127.0.0.1`。这是抽样，不是抓包。
- 引擎仍是仓库当前代次，不是 2.6.7。审批、附件、未信任项目、BYOK 与自定义服务商、Windows 不在本场景内。
- `EngineHttpReady` 与 `ExtensionActivated` 两个启动里程碑没有任何写入方，启动报告总显示未发生。阶段 `L0–L3` 是真实读数，里程碑耗时不能引用。
- 原生桌面还不会读取账户余额，也不会自己写入已应用平台目录，本场景里的目录是预置的。
- 受管引擎向宿主提出的扩展、云端、固定文件等请求一律得到「不提供」。
