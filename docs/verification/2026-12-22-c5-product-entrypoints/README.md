# C5 第三批：七个产品入口与 HC-05 用户旅程

日期 2026-12-22。场景与产品修复在提交 `9b64f109bc`（分支 `c5-batch3`，此前为 `e4791f2428`），G8 门禁与本文在其后一个提交。规格 `alpha-work@624bdac`。依据 ADR-057#ui、ADR-059#runtime、ADR-060#boundaries、ADR-062#governance、ADR-063#entry。

## 命令

```sh
export CARGO_TARGET_DIR=<工作树以外的目录>   # node 与 bun 须在 PATH
cargo test --manifest-path codepuppy-desktop/Cargo.toml -p codepuppy-desktop --test c5_product_entrypoints_g8
bun scripts/native-architecture/check.ts
```

macOS arm64。14 个用例全部通过，约 3.5 秒，连续五次结果相同。没有跳过或按条件编译的用例，缺 `node` 直接失败。`check.ts` 输出 `G8 product entries: 7 entries, 86 actions and 11 proofs by 14 tests`。

## 真实部件与替身

`CompositionProfile::Production` → `ComposedHost` → `DesktopHost` → 无头 Rune `Runtime<WindowShell>`。操作只有点按、键入、键盘和输入法事件，例外见「没有证明的」。判断依据是窗口画出的内容、数据根里的文件和对端收到的请求。

由测试提供的部分：

| 部分 | 替身 |
| --- | --- |
| 网站、平台、云端、目录 | 测试进程在 `127.0.0.1` 的 HTTP 服务。目录用仓库内随版本发布的签名文件原文，验签是真实 ed25519。发往其他地址的请求被拒绝并使用例失败 |
| 引擎 | 测试自己的 HTTP 与事件流服务，经 `EngineActivatorPort` 接入。只有 `kind` 用例启动真实 `node` 进程与管道，运行的是协议夹具。仓库自己的引擎由[首个场景](../2026-12-22-c5-foundation-proof/README.md)验证 |
| 出网代理的上游 | 代理、凭据与隧道是正式实现，拨号改到本机的回显服务 |
| 系统接缝 | 钥匙串、随机密钥、浏览器、时钟与 ID 发生器 |
| 终端 | 真实 `SystemPtySupervisor` 与真实进程，运行 `/bin/sh` 而不是用户的 shell，以免读写用户文件 |

## 十项能力

编号取自 [`capability-wiring.json`](../../../scripts/native-architecture/baseline/capability-wiring.json)。用例名省略公共部分，全部在 [`c5_product_entrypoints_g8.rs`](../../../codepuppy-desktop/tests/integration/c5_product_entrypoints_g8.rs)。

| 能力 | 用例 | 观察到的结果 |
| --- | --- | --- |
| `account.sign-in`（AC-13） | `the_account_entry_…` | PKCE 登录后余额、会员与平台模型自动出现；钱包在浏览器打开；4 个请求同时被拒只续期 1 次，各自重发后成功 |
| `models.custom`（AC-07） | `the_models_entry_…`、HC-05 | 用输入法取中文名并保存，冷启动后仍在并可编辑，密钥不进入端点文档；模型被平台撤下后仍是用户的选择，不会改用别的模型 |
| `conversation.send`（AC-01、AC-08） | `the_conversation_entry_…`、HC-05 | 附件算出摘要并只请求 1 次文字稿；停止只中断 1 次；回执丢失后按原消息编号只读查询，每条提示只发送 1 次 |
| `conversation.approval`（AC-09） | 同上 | 两窗相反作答，正反两种次序都只有先到的生效；「始终允许」先写入磁盘再答复引擎 `once`；重放的请求不再弹卡 |
| `workspace.files`（AC-06、AC-10） | `the_workspace_entry_…` | 未选目录就保持未选，不显示数据根；嵌套目录、差异、还原、暂存；两窗各有真实终端，关一窗只结束它自己的 |
| `workspace.preview`（AC-10） | 同上、`the_preview_refuses_…` | 换目录后上一个预览消失；同长度但改动一字节的文件被拒，窗口说明原因 |
| `customization.install`（AC-14） | `the_customization_entry_…`、HC-05 | 验签、安装、连接测试、停用、卸载；登录后闲置回收，授权保留；使引擎崩溃的插件被隔离，由用户解除；隔离与卸载记录在冷启动后仍有效 |
| `automation.run`（AC-11） | `the_automation_entry_…`、HC-05 | 无窗口时到期运行，重复唤醒仍只有 1 次；关窗后继续到结束；回执丢失并重启后以原 `run_id` 跟进，3 次运行共 3 条提示 |
| `automation.cloud`（AC-11、AC-13） | 同上、`the_account_entry_…` | 运行要等关联云任务结束才结束，窗口显示其进度；换账号时冻结 2 个云任务，前一账号的迟到回执被丢弃 |
| `settings.save`（AC-04、AC-05） | `the_settings_entry_…` | 两窗同时改相邻字段都保留，冷启动后一致；清除数据后两个终端都已结束，窗口回到首次启动 |

G8 另外四项证明与 HC-05：

| 证明 | 用例 | 观察到的结果 |
| --- | --- | --- |
| 中文输入法 | `chinese_is_composed_…` | 组字中只显示、不算正文；提交、取消、按整字删除；发送的就是所见文字 |
| 键盘与读屏 | `every_page_is_operated_…` | 只用键盘到达七个页面；可操作项都有角色与名称；深浅两种外观的界面树相同 |
| 窗口隔离 | `two_windows_share_…` | 共用登录，草稿、会话与所选模型各自独立 |
| 故障反馈 | `every_failure_is_said_…` | 平台离线与引擎起不来只在发起操作的窗口提示，草稿保留，恢复后再按即成功 |
| HC-05 | `one_user_goes_from_…` | 自定义模型 → 安装（首次失败有提示）→ 选项目 → 发送 → 审批 → 停止 → 重启 → 读回会话 → 到期任务。会话、审批与 `codepuppyAutomationRunId` 在两侧一致，没有重复执行 |

换账号还核对了：`AccountEpoch` 增加、钱包分区清除、1 条隧道被撤销、旧代理凭据得到 `407`。余额不足时，模型页、选择器、设置与发送给出同一原因，按钮通往账号页。两类引擎（`Interactive`、`Automation`）各自保留自己的能力配置，互不借用。报告首次打开只发 `GET`，再次打开对引擎零请求。

## 场景暴露并在源头修复的缺陷

| 缺陷 | 修复 | 证据 |
| --- | --- | --- |
| `codepuppy_hub_status` 的 `kind` 筛选被管道信封的 `kind` 覆盖，插件拿到全部条目 | `pipe-parent-port.mjs` 以 `filterKind` 传递，`sidecar_wire.rs` 照此读取 | `an_engine_process_that_asks_for_one_kind_of_item_gets_no_other`，去掉修复即失败 |
| 正式装配中自动化报告始终显示未授权 | 从自动化引擎的历史只读取回，按运行保存 | `the_automation_entry_…`，改前为 `BlockedNotAuthorised` |
| 对话页发送被拦下时没有任何提示 | 窗口状态栏说明原因 | `two_windows_share_…`，改前无提示 |
| 重启后经链接打开的会话是空的 | 打开链接即读取历史，失败时在窗口提示 | HC-05，改前为空 |

## AC-22 试点数据

以下由任务编排方提供，本次没有重新测量。

| 试点 | 用时 | 质量 |
| --- | --- | --- |
| `T14` | 31 分 47 秒 | 0 处回归 |
| `T15` | 约 57 分 | 发现 1 个 TLS 计时器缺陷 |
| `T21` | 37 分 41 秒 | 未提供 |

计费 Tokens：`unmeasured (CLI does not expose billing token counters)`。

## 没有证明的

- **无窗口唤醒没有触发方。** `run_background_schedule` 与 `on_system_wake` 可调用，也已验证，但桌面程序里没有代码调用它们。现在只有窗口开着时才会触发到期任务。
- 自动化没有新建入口，场景经宿主方法 `upsert_automation` 建立任务。
- 正式装配不为工作区文件记录摘要，摘要不符的场景由测试提供记录，读取与核对是正式实现。
- 本版本没有原生网页视图，钱包分区由替身提供；`PreviewSurfaces` 仍没有使用方。
- 目录中唯一需要登录的连接器 `supabase` 在仓库内没有安装包，它的定义由测试直接写入账本，隔离用的插件也由测试安装。
- 能力配置由测试直接触发写出，不是由引擎启动触发。没有生成文字稿的服务，场景只证明请求一次并如实提示。
- 真机窗口、系统读屏、真实账号与付费、Windows、安装包均未覆盖。

## 留给第四批（`C6`）

`T12` 接入 `opencode-ai` 本机 SDK，`T23`、`T25` 安装包候选与运行时基准，`G9`、`G10`，以及 `T26`。
