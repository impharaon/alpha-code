---
id: VERIFY-2026-12-24-c5-first-scenes
title: "C5 首场景：两条路径在同一修订、真实进程上走通"
kind: verification
scope: native
status: active
summary: "在 alpha-code@faa50b62d4 上，设置（默认模型与外观）和对话（停止、受理后断网）两条首场景各由一个用例走完，都经正式装配、窗口按键、仓内受管引擎和两个先后的桌面进程；附 T05 退出条件逐条对照、一个待修缺陷和未证明的范围。"
owners: [owner]
last_reviewed: 2026-12-24
---

# C5 首场景：两条路径在同一修订、真实进程上走通

产品代码是 `alpha-code@faa50b62d4`。用例在其后的提交 `08acbcc9e9`，只加了测试。依据 ADR-036#generation、ADR-048#sovereignty、ADR-057#ui、ADR-059#runtime、ADR-060#boundaries、ADR-062#governance、ADR-063#entry。

```sh
cargo test --manifest-path codepuppy-desktop/Cargo.toml --locked --offline -p codepuppy-desktop --test first_scenes_c5 -- --nocapture
```

macOS 26.3.1 arm64、Bun 1.4.4、Rust 1.100.1。连续三次全部通过，每次约 5 秒。14 核上同时跑 24 个占满 CPU 的进程时再跑一次，通过，11.5 秒。

每条路径是[一个用例](../../../codepuppy-desktop/tests/scenarios/first_scenes_c5.rs)，依次启动两个真实桌面进程，共用一个临时数据根。前一个进程退出、进程号消失、没有留下引擎之后，后一个才启动。引擎的 XDG 目录和主目录都在临时目录里。

## A：设置

| 环节 | 断言 |
| --- | --- |
| 保存 | 对话 1 用选中的 Flash。在设置页存下新对话默认 Pro 和深色，`settings.json` 里是这两个值 |
| 立即生效 | 窗口画出的底色与文字变成深色。新对话的第一条请求到模型服务器时，模型是 `deepseek-v4-pro` |
| 第二个进程 | 第一帧就是深色。又一个新对话用 Pro |
| 旧对话 | 默认是 Pro 时重开对话 1，仍发 Flash。默认改成 Flash 后重开对话 2，仍发 Pro |
| 合计 | 模型服务器依次收到 Flash、Pro、Pro、Flash、Pro。引擎入口收到 5 条提示，没有重复 |

## B：对话

| 环节 | 断言 |
| --- | --- |
| 停止 | 回合 1 说到一半按停止：中断 1 次，模型请求断开，已出的文字保留 |
| 断网 | 引擎对回合 2 的提示答了 `200`，这个答复和全部事件流同时断开，新的事件流也连不上 |
| 对账 | 此后关于这个对话的第一个请求是按原 id 的 `GET …/message/{id}`。草稿清空，不出现「对账」按钮 |
| 不误报 | 断网期间引擎已把回合做完，窗口不显示结尾，也不显示已结束 |
| 恢复 | 网络恢复后，原窗口显示完整回复并回到空闲。另一个窗口的草稿不变 |
| 不重复 | 引擎入口 2 条提示。引擎数据库里是 id1 `interrupted`、id2 `succeeded`。模型服务器收到两个回合，各一次 |
| 重开 | 第二个进程从历史打开，四行文字一致，没有新的提示和模型请求 |

**反向验证**　改产品代码，看到失败后还原：

- A：新对话不理会已存的默认模型。请求里是 Flash，用例失败。
- B：没有答复时再发一次，不去查。引擎入口出现 3 条提示（id2 两次），用例失败。

## 缺陷，未修

**应用每次启动后，第一次按「发送」不会发出。** 最小步骤：已登录、有过对话的数据根，启动应用，输入，按一次发送。结果是 `Preflight(NotReady)`，窗口说模型还在加载，文字保留，引擎随后启动，但没有提示到达引擎，必须再按一次。全新数据根的首次启动也一样。

原因：启动时从 `state/engine/models.json` 读上次的模型登记，而原生端没有代码写这个文件。发送用例大多由 `write_engine_models` 预先放好它，放好后按一次就能发出，所以一直没有暴露。这与 RT-07「首次发送可冷启」不符。本场景把没有发出的那一次打印出来，然后再按一次。

## T05 退出条件

「通过」指所列用例或检查在本修订上重跑过：定向 Rust 用例 419 个、`native-architecture.fast.test.ts` 229 个、`check.ts`，全部通过。「试改」是临时改动后看检查是否拒绝，没有留下自动用例。

| 条件 | 证明 | 结论 |
| --- | --- | --- |
| G1 | `multi_window_settings` 的 `two_windows_and_background_requesters_…`、`the_engine_keeps_its_last_good_config_…`；`codepuppy-settings` 的 `a_stale_submission_…`；`projection` 的 `malformed_commas_…`；门禁用例 `G1: all 68 live LAYER_LAYOUT paths…` | 通过 |
| G2 | 重叠归属：门禁用例 `G2 & G3: authority overlap…`。退役 ID：试改绑定，`t00_baseline` 与快照校验都拒绝。另写默认解析：见「架构反例」 | 通过 |
| G3 | `wire.cases.ts` 的枚举增减、契约分级、未答复不查等反例；`host_convergence` 的 `a_send_that_is_not_taken_…`；本场景 B | 通过 |
| G4 | 页面依赖存储、业务依赖 Rune、契约反向依赖：试改均被拒绝。改名与条件编译：门禁用例 `G4 R5 & E6…`、`G4 E5…`。端口替换：`port_swap`。重复订阅：见「架构反例」 | 通过 |
| 固定可构建边界 | macOS：在空目录离线构建整个工作区通过，41 秒。上游 SHA、Rune 与依赖：`check.ts`、`t00_baseline` | 部分。Windows 构建**缺** |
| 原生纵向样板 | 无头窗口：`vertical_slice_journey`（中文输入、明暗、选择器、BYOK、阻止发送、草稿）、`port_swap` | 部分。两端屏幕上的真实窗口都**缺** |
| 设置跨窗与重启 | `two_windows_and_background_requesters_…`（queue→steer、字号、更新器、缩放、端点、换渠道）、`channel_isolation`、本场景 A | 通过 |
| 决定权反例 | 重叠与退役同 G2。投影不改用户文件：`the_engine_keeps_its_last_good_config_…`。审批：`foundation_proof_c5` 的四档权限用例。绕过审批：旧端样本与原生重放，见表后 | 通过 |
| 架构反例 | 第二个页面入口、重复端口、缺失能力映射、改名绕过均被拒绝。自选默认模型：门禁用例 `G5: only the models domain…`，18 种写法被拒绝，8 种合法写法放行。第二条事件订阅：`G5: the engine's events have one subscription…`，12 种写法被拒绝，运行时另有 `every_subscriber_shares_one_stream`。两者加进真实源码的应用、绑定、装配和页面后同样被拒绝：`G5: in the real tree…`。关掉这两条规则，三个用例都失败 | 通过 |
| 可复制的交接 | 命令见上。第二个只读使用点是 `DesktopHost::status`（`vertical_slice_journey`），影响范围由 `impact.ts` 的用例覆盖 | 通过 |

G2、G4、决定权反例和架构反例原有的三个缺口在 `b656573c04` 上补齐，产品代码与 `8cac805288` 相同。`native-architecture.fast.test.ts` 232 个用例和 `check.ts` 在那里通过。

**绕过审批**　计划没有写明是哪一份旧端样本。这里取执行权限设计 EP-03 列出的[引擎库植入样本](../../../packages/ui-mac/src/main/engine-db-records.engine.cases.ts)：往引擎数据库写入一条已存批准、一条会话放行规则和一个带连接器的 wellknown 来源。

- 旧端样本重跑，3 条通过。
- 原生端由 [candidate_core_journey](../../../codepuppy-desktop/tests/scenarios/candidate_core_journey.rs) 重放同样三种植入，经正式装配、窗口按键和仓内引擎，通过，35 秒。写入批准和放行规则后，下一条命令仍弹出审批卡，拒绝后没有执行。植入的连接器没有启动。
- 反向验证：临时让引擎采用会话行里的放行规则，命令不经审批直接执行，原生用例失败。已还原。

仓内引擎从源码启动，不进围栏。对话里的命令在围栏内也能写入这个数据库，这一段只有旧端样本证明。候选包上的重放仍归 T16。

还缺两项：Windows 构建，以及 macOS 和 Windows 屏幕上的真实窗口。因此 T05 **还不能整项关闭**。

## 没有证明的

- 目标引擎。本修订的仓内引擎是 2.2.5，结论只限与版本无关的机制，2.6.7 合入后要重跑。
- 候选包。引擎由 Bun 从源码启动，桌面进程是测试程序，不是打好的应用。
- 屏幕上的真实窗口和 Windows。这里都是 macOS 上的无头窗口。
- 真实登录、平台目录和付费模型。这些由本机测试服务器应答，钥匙串与时钟是测试件。
- 真实网络故障。断网由引擎进程内、端口前的转发器造出，桌面一侧没有替换。
