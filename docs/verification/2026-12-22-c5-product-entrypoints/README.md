---
id: VERIFY-2026-12-22-c5-product-entrypoints
title: "C5 第三批：七个产品入口与 HC-05 用户旅程"
kind: verification
scope: native
status: active
summary: "核实原生桌面七大产品页面在正式装配上的真实动作、中文输入法、读屏角色、跨窗隔离、故障恢复及独立 HC-05 完整流程（G8）。"
owners: [owner]
last_reviewed: 2026-12-22
---

# C5 第三批：七个产品入口与 HC-05 用户旅程

日期 2026-12-22。首版场景在提交 `9b64f109bc`；第一轮代码审查（Codex R1，审查 `e61e531a3b`）的 20 项修复与 HC-05 拆分到 `f2ef66ca0b`（分支 `c5-batch3`）。规格 `alpha-work@624bdac`。依据 ADR-057#ui、ADR-059#runtime、ADR-060#boundaries、ADR-062#governance、ADR-063#entry。

## 命令

```sh
export CARGO_TARGET_DIR=<工作树以外的目录>   # node 与 bun 须在 PATH
cargo test --manifest-path codepuppy-desktop/Cargo.toml -p codepuppy-desktop \
  --test c5_product_entrypoints_g8 --test hc05_full_journey
bun scripts/native-architecture/check.ts
```

macOS arm64。产品入口 13 个用例约 2 秒，HC-05 场景 1 个用例约 6 秒，全部通过；HC-05 重复六次结果相同。没有跳过或按条件编译的用例，缺 `node` 直接失败。`check.ts` 输出 `G8 product entries: 7 entries, 103 actions and 12 proofs by 14 tests`。

两个目标共用 [`tests/support/entrypoints.rs`](../../../codepuppy-desktop/tests/support/entrypoints.rs) 里的平台、引擎与窗口操作。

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

编号取自 [`capability-wiring.json`](../../../scripts/native-architecture/baseline/capability-wiring.json)。用例名省略公共部分。HC-05 在 [`hc05_full_journey.rs`](../../../codepuppy-desktop/tests/scenarios/hc05_full_journey.rs)，其余在 [`c5_product_entrypoints_g8.rs`](../../../codepuppy-desktop/tests/integration/c5_product_entrypoints_g8.rs)。

| 能力 | 用例 | 观察到的结果 |
| --- | --- | --- |
| `account.sign-in`（AC-13） | `the_account_entry_…` | PKCE 登录后余额、会员与平台模型自动出现；钱包在浏览器打开；4 个请求同时被拒只续期 1 次，各自重发后成功 |
| `models.custom`（AC-07） | `the_models_entry_…`、HC-05 | 用输入法取中文名并保存，冷启动后仍在并可编辑，密钥不进入端点文档；模型被平台撤下后仍是用户的选择，不会改用别的模型 |
| `conversation.send`（AC-01、AC-08） | `the_conversation_entry_…`、HC-05 | 附件算出摘要并只请求 1 次文字稿；停止只中断 1 次；回执丢失后按原消息编号只读查询，每条提示只发送 1 次；含屏蔽词的消息留在输入框并说明原因；视频经同意上传后，文字稿随首条提示发出；完成的一轮归档 1 次 |
| `conversation.approval`（AC-09） | 同上 | 两窗相反作答，正反两种次序都只有先到的生效；「始终允许」先写入磁盘再答复引擎 `once`；重放的请求不再弹卡；操控电脑按会话放行，按停止后立即收回，下一次重新询问 |
| `workspace.files`（AC-06、AC-10） | `the_workspace_entry_…`、HC-05 | 未选目录就保持未选，不显示数据根；嵌套目录、差异、还原、暂存；两窗各有真实终端，关一窗只结束它自己的；2003 个文件的目录分批列完；另一窗改动列表后，按下的仍是本窗画出的那个文件 |
| `workspace.preview`（AC-10） | 同上、`the_preview_refuses_…` | 真实 `.docx` 显示正文，真实 `.png` 显示格式、尺寸与大小；换目录后上一个预览消失；同长度但改动一字节的文件被拒，窗口说明原因 |
| `customization.install`（AC-14） | `the_customization_entry_…`、HC-05 | 验签、安装、连接测试、停用、卸载；本机连接器闲置后引擎真正断开（`disconnect` 1 次），授权账本不变，再次使用重新连接；需要登录的连接器闲置后不断开，也不必重新登录；使引擎崩溃的插件被隔离，由用户解除；隔离与卸载记录在冷启动后仍有效 |
| `automation.run`（AC-11） | `the_automation_entry_…`、HC-05 | 无窗口时到期运行，重复唤醒仍只有 1 次；关窗后继续到结束；回执丢失并重启后以原 `run_id` 跟进，3 次运行共 3 条提示；第一个任务直接在自动化页写说明、选周期并创建；「查看报告」切到工作区并显示报告 |
| `automation.cloud`（AC-11、AC-13） | 同上、`the_account_entry_…` | 运行要等关联云任务结束才结束，窗口显示其进度；换账号时冻结 2 个云任务，前一账号的迟到回执被丢弃 |
| `settings.save`（AC-04、AC-05） | `the_settings_entry_…`、HC-05 | 两窗同时改相邻字段都保留，冷启动后一致；清除数据后两个终端都已结束，窗口回到首次启动；云端仍欠引擎一个回答时，清除一直等到它返回，之后数据根为空 |

G8 另外五项证明：

| 证明 | 用例 | 观察到的结果 |
| --- | --- | --- |
| 中文输入法 | `chinese_is_composed_…` | 组字中只显示、不算正文；提交、取消、按整字删除；发送的就是所见文字 |
| 键盘与读屏 | `every_page_is_operated_…` | 只用键盘到达七个页面；可操作项都有角色与名称；深浅两种外观的界面树相同。有文本框的六个入口用例另外核对页面上每个文本框在可达性树中是 `TextInput`；定制页没有文本框 |
| 窗口隔离 | `two_windows_share_…` | 共用登录，草稿、会话与所选模型各自独立 |
| 故障反馈 | `every_failure_is_said_…` | 平台离线与引擎起不来只在发起操作的窗口提示，草稿保留，恢复后再按即成功 |
| HC-05 | `one_user_goes_from_…` | 见下节 |

### HC-05 的步骤

一个数据根，三次启动。每一步都由窗口里的点按、键入、键盘、输入法或系统链接完成，不直接调用宿主方法建立状态。引擎一侧的回答、审批请求和云端调用由测试代引擎发出。

1. 首次启动：改字号，关闭后重开仍在。
2. 浏览器登录；新增自定义端点并选用它的模型。
3. 打开项目：`.docx` 与 `.png` 预览；2003 个文件的目录用键盘走到「… +3」并列完；两窗的过期行。
4. 对话：屏蔽词被拦下；视频经同意上传，文字稿随首条提示发出；一轮归档；操控电脑放行、免问、停止后收回。
5. 定制：离线时刷新失败有提示，恢复后安装；连接器闲置断开，再次使用重新连接。
6. 在自动化页写出第一个任务。
7. 一小时后重启：历史读不出来时窗口有提示，再次打开即恢复；到期任务只运行 1 次，`codepuppyAutomationRunId` 两侧一致；报告直接显示。
8. 云端回答未到时清除数据：等待回答，随后数据根为空，窗口回到首次启动，项目文件不受影响。

后两次启动各自结束时，绘制线程的阻塞读写与同步联网计数都是 0。

为确认这个场景能查出缺陷，逐一临时改坏产品代码再运行，五处都失败：按实时列表处理按压、停止后不收回操控权限、清除时不等云端回答、历史读取失败不提示、报告不切换页面。

换账号还核对了：`AccountEpoch` 增加、钱包分区清除、1 条隧道被撤销、旧代理凭据得到 `407`。余额不足时，模型页、选择器、设置与发送给出同一原因，按钮通往账号页。两类引擎（`Interactive`、`Automation`）各自保留自己的能力配置，互不借用。报告首次打开只发 `GET`，再次打开对引擎零请求。

## 场景暴露并在源头修复的缺陷

| 缺陷 | 修复 | 证据 |
| --- | --- | --- |
| `codepuppy_hub_status` 的 `kind` 筛选被管道信封的 `kind` 覆盖，插件拿到全部条目 | `pipe-parent-port.mjs` 以 `filterKind` 传递，`sidecar_wire.rs` 照此读取 | `an_engine_process_that_asks_for_one_kind_of_item_gets_no_other`，去掉修复即失败 |
| 正式装配中自动化报告始终显示未授权 | 从自动化引擎的历史只读取回，按运行保存 | `the_automation_entry_…`，改前为 `BlockedNotAuthorised` |
| 对话页发送被拦下时没有任何提示 | 窗口状态栏说明原因 | `two_windows_share_…`，改前无提示 |
| 重启后经链接打开的会话是空的 | 打开链接即读取历史，失败时在窗口提示 | HC-05，改前为空 |

## Codex R1 审查项处置

审查 `e61e531a3b`，共 20 项（3 Blocker、15 Major、2 Minor），全部已修复。「接缝」指四路修复合并后才能完成的部分。

| 项 | 问题 | 修复提交 | 回归用例 |
| --- | --- | --- | --- |
| Blocker 1 | 另一窗改动列表后，按下的行作用到别的文件 | `df6a83cf31` | `a_row_acts_on_the_file_its_window_drew_…`、HC-05 |
| Blocker 2 | 引擎无应答时，对已暂存的运行重复 `steer` | `39fe683fd2` | `a_staged_run_is_only_steered_again_…` |
| Blocker 3 | 清除数据前的云端回答写回已清空的数据根 | `335c7a27a3` | `a_cloud_answer_an_engine_still_waits_for_…`、HC-05 |
| Major 1 | 清除数据后仍沿用清除前的联网授权 | `938ad7663c` | `a_destination_allowed_before_a_data_clear_…` |
| Major 2 | 清除与换号在绘制线程读写文件 | `938ad7663c`、`af03f5fe37` | `a_pressed_data_clear_does_none_of_its_file_work_…`、`an_account_change_freezes_the_runs_at_once_…` |
| Major 3 | 更换模型密钥中断别的窗口正在进行的一轮 | `2f9a3dc16f` | `a_key_changed_in_one_window_…` |
| Major 4 | 闲置连接器只释放租约，引擎并未断开 | 接缝 `cba7d98ece`、`716f6fb9ea` | `a_connector_that_was_switched_on_to_be_used_…`、`a_connector_nobody_waits_for_any_more_…`、HC-05 |
| Major 5 | 历史读取失败没有提示，也不能重试 | `023ea85cbf` | `a_chat_whose_history_cannot_be_read_…`、HC-05 |
| Major 6 | 附加的视频从不生成文字稿（范围见「没有证明的」） | `00560bbf18` | `a_video_whose_upload_the_user_allows_…`、HC-05 |
| Major 7 | 视频提问、对话归档、屏蔽词与上传同意没有接入 | `06fe85b80d`、`50bcd85f1c`、`1f14cbb5c9`；接缝 `6460039611`（键盘发送）、`f0ed68344d`（管道工具） | `a_message_with_a_blocked_word_…`、`a_finished_turn_is_archived_once_…`、`an_engine_asks_about_a_clip_over_the_pipe_…`、HC-05 |
| Major 8 | `cloud_image_generate` 拒绝一切 `output_path` | `343f76d028` | `a_generated_image_is_charged_once_…` |
| Major 9 | 只有请求编号、无从查询时仍声称「正在核实」 | `af03f5fe37` | `a_charged_call_without_an_answer_…` |
| Major 10 | 操控电脑的请求不被识别，不能按会话放行 | `023ea85cbf` | `computer_use_allowed_for_the_session_…`、HC-05 |
| Major 11 | Office、PDF 与图片预览没有可见内容 | `e9fe011501` | `a_document_or_image_opened_from_the_page_…`、HC-05 |
| Major 12 | 长目录第 2000 项以后的文件无法到达 | `3c4d626b03` | `every_file_of_a_long_folder_is_reached_…`、HC-05 |
| Major 13 | 自动化页没有创建入口 | `8ceca8e351`；接缝 `ab0cd92299`（在本页直接写） | `an_automation_is_written_and_made_without_leaving_…`、HC-05 |
| Major 14 | G8 不沿真实分派链核对动作与输入 | `a84a9f7f15`、`5c14c73fdf` | `g8.test.ts` |
| Major 15 | G8 接受空跑或提前返回的证明 | `a84a9f7f15` | `g8.test.ts`、`native-architecture.fast.test.ts` |
| Major 16 | 文本框在系统可达性树中是 `Group` | `c0236ec50f` | `a_text_box_is_published_as_a_text_input_…`、六个入口用例 |
| Minor 17 | 查看报告后停在自动化页 | `8ceca8e351`、`5c33474895` | `an_automation_whose_steer_receipt_was_lost_…`、HC-05 |
| Minor 18 | HC-05 与入口用例混在一层 | `36f05694a5`、`f2ef66ca0b` | `hc05_full_journey` |

Major 4 的范围：只断开由桌面为使用而打开的本机连接器。引擎自行运行的，以及需要登录的连接器保持原样，因为引擎的 `disconnect` 会为所有对话停用它并注销登录。

## AC-22 试点数据

以下由任务编排方提供，本次没有重新测量。

| 试点 | 用时 | 质量 |
| --- | --- | --- |
| `T14` | 31 分 47 秒 | 0 处回归 |
| `T15` | 约 57 分 | 发现 1 个 TLS 计时器缺陷 |
| `T21` | 37 分 41 秒 | 未提供 |

计费 Tokens：`unmeasured (CLI does not expose billing token counters)`。

## 没有证明的

- **无窗口唤醒没有触发方。** `run_background_schedule` 可调用，也已验证，但桌面程序里没有代码调用它。现在只有窗口开着时才会触发到期任务。
- **自带引擎里的模型还不能就视频提问。** 桌面已能应答 `cloud_video_understand`，但自带引擎发出的是 `codepuppy.video.understand`（`packages/ext/src/hub-bridge.ts:391`），`sidecar_wire.rs` 不识别这条消息。附加视频的文字稿由桌面直接请求云端，不受影响。
- 只有 MP4 与 QuickTime 视频会生成文字稿。云端合同（`video-understanding.schema.json`）不接受音频，单独的音频文件照常发送；WebM、AVI 等云端接受的其他格式，桌面还读不出时长，同样照常发送。
- 图片预览显示格式、尺寸、大小与 SVG 文字，不画出图像；文档预览显示文字，不还原版式。
- 正式装配不为工作区文件记录摘要，摘要不符的场景由测试提供记录，读取与核对是正式实现。
- 本版本没有原生网页视图，钱包分区由替身提供；`PreviewSurfaces` 仍没有使用方。
- 目录中唯一需要登录的连接器 `supabase` 在仓库内没有安装包，它的定义由测试直接写入账本，隔离用的插件也由测试安装。
- 能力配置由测试直接触发写出，不是由引擎启动触发。
- 真机窗口、系统读屏、真实账号与付费、Windows、安装包均未覆盖。

## 留给第四批（`C6`）

`T12` 接入 `opencode-ai` 本机 SDK，`T23`、`T25` 安装包候选与运行时基准，`G9`、`G10`，以及 `T26`。
