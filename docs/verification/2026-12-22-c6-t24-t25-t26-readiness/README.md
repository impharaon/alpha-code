---
id: VERIFY-2026-12-22-c6-t24-t25-t26-readiness
title: "T22 / T24 / T25 / T26：候选包旅程、能力对照、性能实测与替换条件"
kind: verification
scope: native
status: active
summary: "汇总两个桌面进程走完的随包引擎旅程（T22）、30 轮运行时性能矩阵与 13 项硬零值实测（T25）、旧端入口与 88 项决定的逐项对照（T24）、22 项 AC 及 macOS/Windows 独立替换条件（T26）。"
owners: [owner]
last_reviewed: 2026-12-24
---

# T22 / T24 / T25 / T26：候选包旅程、能力对照、性能实测与替换条件

候选包是 0.4.0（正式渠道，引擎 2.6.7，Node 24.24.0，TypeScript AI SDK）。它的提交、源码树和整包摘要见 [readiness-report.json](readiness-report.json) 的 `candidate`，旅程、性能和包本身的记录都绑定在同一个摘要上，换一个包就要重做。重做只要一条命令，见 [T09 / T23](../2026-12-22-t09-t23-candidate-g10/README.md)。规格 `alpha-work@ff38dc1`，对照基线 `alpha-code@939bd1ecc0`。依据 ADR-022#schedule、ADR-037#switch、ADR-048#sovereignty、ADR-051#sandbox、ADR-059#runtime、ADR-060#boundaries、ADR-061#rust、ADR-062#governance、ADR-063#entry。

机器可读：[readiness-report.json](readiness-report.json)（22 项 AC、10 项能力、88 项决定）、[t22-evidence.json](t22-evidence.json)、[t25-benchmarks.json](t25-benchmarks.json)、[t24-parity-manifest.json](../../../scripts/native-architecture/t24-parity-manifest.json)（旧端入口逐项对照）。候选包本身的记录见 [T09 / T23](../2026-12-22-t09-t23-candidate-g10/README.md)，与真实旧端并行的记录见 [T09](../2026-12-23-t09-clean-root-coexistence/README.md)。

之前两版针对引擎 2.2.5 的 0.1.0 候选包（`6692a3b5fa`、`a0cf8108e1`），已被本文取代。能力缺口与 22 项 AC 的判断沿用 2026-12-23 的核对，之后只改了与候选包、引擎版本和升级有关的条目；表格和数字由生成记录的命令写入。

## 结论

**两个平台都还不能替换旧客户端。**

| 平台 | 结论 | 含义 |
| --- | --- | --- |
| macOS arm64 | 候选包已验证，不能切换 | 候选包脱离仓库运行通过，两个桌面进程先后走完核心旅程，G1–G11 与 T24 全部通过。还有下面列出的能力缺口和切换条件 |
| Windows x64 | `unverified-on-windows-device` | 没有编译、打包、签名，也没有在设备上运行。macOS 的结果不能代替 |

## 用户会直接遇到的缺口

以下在 macOS 候选包上都还没有解决：

1. 退出应用后，到期任务不会运行。
2. 网页预览、MCP 应用界面和钱包网页都不显示，钱包只有地址。
3. 对话里装完扩展后，模型要等 20 秒，只得到「已提交」。
4. 围栏外的包管理器命令一律立即回答不可用，命令留在围栏里执行，页面会写明。
5. 首次发送若赶上引擎还没登记模型，会被拦在输入框里，要再按一次。
6. 没有 `/init`、`/review`，候选包也没有随带技能、Office、视频和电脑操作组件。
7. 需要容器、宿主授权或随包 Node 的连接器不会启动。
8. 没有首页、项目列表、命令面板、斜杠命令和 @ 提及，回答不排版 Markdown，模型只能在模型页更换。
9. 没有命令行工具安装器、反馈报告、日志导出、应用内更新、系统通知和登录时启动。
10. 只能经上游代理上网时，「全部批准（无沙盒）」档位下围栏外的命令连不出去：旧端随启动命令交出用户或系统的代理（`originalProxyEnvironment`），原生总是交空表。这是核对代码得出的，没有实测。

第 3 项在 T22 旅程里实际出现，第 5 项由 T25 的第一次运行撞上（见 T25）。其余来自逐项对照。完整清单见 `t24-parity-manifest.json` 各条目的 `gap`。

## 上一版以来关闭的缺口

| 上一版的缺口 | 现在 | 级别 |
| --- | --- | --- |
| 模型或连接器提问时窗口没有显示 | 对话里显示卡片，只作答一次，引擎没收下可改了再交，隐藏字段的默认值随答案提交。无人值守的运行由应用自动收回一次 | 显示与作答⑥，重试与收回③，隐藏默认值② |
| 没有权限档位 | 输入框旁四档可选，设置页的「自动批准」开关已按 U-27 移除。重启后按对话恢复档位。批准项目外的文件夹后，运行中的引擎立即可写，`FullUnsandboxed` 不受围栏限制 | ⑥，一次批准多个文件夹③ |
| 内置供应商的密钥没有页面，自定义与 BYOK 没有得到过回答 | 密钥在模型页录入、更换和删除。三条路由在带围栏的候选包引擎上都得到完整的流式回答 | ⑥，更换与删除③ |
| 不能在对话里安装扩展，不能就视频提问 | 对话里的安装请求由用户在扩展页确认后写入账本。`codepuppy.video.understand` 接到云域 | 安装⑥，视频③ |
| 图片预览不画出图像 | PNG、JPEG、WebP 解码成像素画出，Office 文档分页显示，网页文档只经载体提供，失去授权即撤回 | PNG 与 Word ⑥，摘要不符即拒绝④，JPEG、WebP 与网页文档③ |
| 重启后不记得模型和目录，模型表要先启动引擎 | 新的系统进程恢复字号、账户、所选模型、上次的文件夹和模型列表，都不启动引擎。对话从历史列表搜到并重开 | ⑥ |
| 引擎拿不到身份与行为说明 | 每次启动引擎前写到 `state/engine/`，`engine-global` 只放投影后的配置。候选程序自己写出的两份文件与源码一致。出厂命令层和随包技能仍缺 | ⑦（只到文件写出） |
| 自动化另起一个引擎 | 按 U-28 只有一个主引擎，配置、数据库和出网代理也只有一份。自动化用明确的 `build` 代理，在创建时的工作区运行 | ⑤ |
| 钱包打开系统浏览器 | 会话写进自己的 `Partitions/` 分区，Cookie 为 `HttpOnly`，换账号即清除。网页本身仍不显示 | ④，`HttpOnly` ③ |

## 证据级别

派单使用①至⑦，但没有给出定义，规格、计划和设计里也没有。下表是本报告自己的定义，右列是 `plan.md` 的证据层。

| 级别 | 含义 | 证据层 |
| --- | --- | --- |
| ① | 只有设计或契约 | — |
| ② | 静态门禁、内存规则或契约测试 | F |
| ③ | 真实模块、文件、进程或传输，对端由测试提供 | I |
| ④ | 正式装配，从窗口操作，引擎由测试提供 | S |
| ⑤ | 正式装配，从窗口操作，引擎由仓库源码启动 | S |
| ⑥ | 发布构建的桌面代码，从窗口操作，引擎来自脱离仓库解包的候选包 | S |
| ⑦ | 候选包自己的程序，脱离仓库运行 | R |

一项的级别是它的证据达到过的最高一级，没到这一级的部分写在缺口里。**T22 是⑥，不是⑦**：引擎来自解包后的候选包，桌面一侧是同一提交的发布构建，但运行在测试程序里，不是包里的可执行文件。达到⑦的是候选程序自己的启动、写出引擎说明、找到并停掉引擎、退出和数据隔离。

## T22：两个桌面进程走完的旅程

用例 [`candidate_core_journey.rs`](../../../codepuppy-desktop/tests/scenarios/candidate_core_journey.rs)。

<!-- journey: prove-candidates.ts --records -->

`t22-evidence.json`：`status` 为 `passed`，桌面进程（`desktopProcesses`）2 个，引擎进程（`engineProcesses`）2 个，退出后残留子进程 0，用时 45.8 秒，其中 7 步有审批。

<!-- /journey -->

桌面先后是两个操作系统进程，进程号不同，第二个只知道第一个留在磁盘上的东西。操作都是无界面 Rune 窗口里的点按、键入和浏览器带回的链接。

| 步骤 | 观察 |
| --- | --- |
| 首次启动 | 首帧之前没有引擎进程，没有读钥匙串，没有网络请求。改字号立即生效 |
| 登录与模型 | 登录后出现平台模型。在页面上录入 `deepseek` 的密钥，添加一个自定义端点 |
| 预览 | PNG 画出 40×24 像素，Word 文档分 2 页 |
| 只读档 | 写文件和命令都被拒绝，没有询问 |
| 询问档，带附件首发 | 模型收到附件内容。允许一次只执行一次。始终允许写入规则文件，之后不再询问 |
| 往引擎的库里写入批准 | 不起作用，下一条命令照样询问 |
| 对话里安装扩展 | 模型发起，用户在扩展页确认后写入账本。之后模型等 20 秒，只得到「已提交」 |
| 导入本机连接器 | 从别的工具的配置文件导入。模型调用它，它在对话里提问，用户作答后模型得到答案 |
| 项目外的文件夹 | 批准一个文件夹后，同一个引擎的写入和命令都能用它。没有批准的文件夹再问，拒绝后不写。`FullUnsandboxed` 直接写入 |
| 流式与停止 | 逐段显示。停止后模型端看到连接断开，已显示的内容保留。进行中备份扩展账本，副本能单独打开 |
| 事件流断开 | 自动重连，缺口由历史补齐，没有重发 |
| 计划 | 写进引擎数据目录，没有新的 `.opencode` |
| BYOK 与自定义模型 | 经应用的代理和 TLS 各得到完整的流式回答，各用自己的密钥 |
| 退出 | 引擎进程组消失，残留子进程 0 |
| 第二个进程 | 不启动引擎就恢复字号、账户、所选模型、模型列表和文件夹。搜到并重开原对话，档位仍是询问。已允许的命令不再问，新命令要问。写进引擎库的配置来源没有启动连接器 |

每一步的窗口动作、提示编号、引擎历史、审批请求与模型请求的对应关系在 `t22-evidence.json` 的 `trace` 里。

没有证明的，原文见 `notShown`：屏幕上的真实窗口；包里的可执行文件走这段旅程；真实的钥匙串、账号、目录和模型服务；引擎自带的 plan 代理（桌面没有页面能选）。

## T25：性能实测

5 种规模 × 冷热两种启动 × 各 3 次，共 30 次，每次都是单独的进程。机器、系统、电源和开始时的负载见 `t25-benchmarks.json` 的 `machine`。

每次运行都单独核对，不只看汇总：实际装上的插件、连接器和供应商数量，引擎认得的连接器数量，启动了几个连接器，以及 13 项零值约束的每个分项。`benchmarks.ts` 的 `reportProblems` 和 G10 都会重新检查本目录提交的这份报告，有一次失败、超时，或任何一个分项不是 0，就通不过。引擎接受的每一个连接都要对得上一次请求、唯一的事件流或启动桥的自检。

下面两张表是中位数，单位毫秒，由生成记录的命令写入。每格 3 个样本，不足 20 个，所以不报 p95，JSON 里也没有这个键。

**第一张：桌面内部记录的契约里程碑。** 起点「进程开始」取的是测试脚本启动进程的时刻，包含系统加载程序的时间。「受理」包含桌面到引擎的本机请求和引擎落盘，与产品里相同。

<!-- milestones: prove-candidates.ts --records -->

| 插件 | 启动 | 冷首帧 | 热首帧 | 可输入 | 受理 | 权限上下文 |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | 冷 | 1564 | — | 1571.9 | 70.5 | — |
| 0 | 热 | — | 45.4 | 48.8 | 70.5 | — |
| 10 | 冷 | 1551.3 | — | 1559.4 | 77.4 | — |
| 10 | 热 | — | 44.9 | 48.3 | 76.3 | — |
| 50 | 冷 | 1556.3 | — | 1563.1 | 95.1 | — |
| 50 | 热 | — | 45.4 | 48.9 | 94.1 | — |
| 100 | 冷 | 1563.8 | — | 1570.7 | 117.7 | — |
| 100 | 热 | — | 44.9 | 48.3 | 119 | — |
| 100 + 30 连接器 + 20 供应商 | 冷 | 2071.8 | — | 2079 | 153.8 | — |
| 100 + 30 连接器 + 20 供应商 | 热 | — | 47.4 | 51.3 | 152.9 | — |

<!-- /milestones -->

**第二张：从引擎外面观察到的代理时间，不是契约里程碑。** 契约里的 `localBeforeModel`、`firstToolAcquire`、`firstTool`、`repeatToolAcquire`、`repeatTool` 起止在引擎内部，桌面拿不到这些时刻。这里改由本机模型服务器读到请求的时刻，以及命令自己执行第一条指令的时刻来代替，所以比契约定义的更长。`firstTool` 和 `repeatTool` 对应的是相邻两列之和。每一列代替哪一项、多含了什么，见 `t25-benchmarks.json` 的 `spans`。

<!-- observed: prove-candidates.ts --records -->

| 插件 | 启动 | 按下发送 → 模型服务器读到请求 | 首次：模型请求 → 命令起跑 | 首次：命令起跑 → 下一次模型请求 | 再次：模型请求 → 命令起跑 | 再次：命令起跑 → 下一次模型请求 |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | 冷 | 113.1 | 101.6 | 35.5 | 71.4 | 31.4 |
| 0 | 热 | 109.7 | 96.8 | 35.2 | 71.3 | 31.7 |
| 10 | 冷 | 121.6 | 101.8 | 38.6 | 72.4 | 34 |
| 10 | 热 | 119 | 98.4 | 38.6 | 73.3 | 35 |
| 50 | 冷 | 146 | 101.6 | 50.2 | 74.3 | 46.9 |
| 50 | 热 | 142.8 | 102.1 | 50.4 | 76.5 | 46.8 |
| 100 | 冷 | 180 | 108.6 | 67.8 | 82.1 | 63 |
| 100 | 热 | 178.8 | 105.4 | 68.5 | 82.4 | 63.5 |
| 100 + 30 连接器 + 20 供应商 | 冷 | 227.1 | 132.3 | 83.5 | 104.8 | 81.9 |
| 100 + 30 连接器 + 20 供应商 | 热 | 223.1 | 127.7 | 83.8 | 101.8 | 82 |

<!-- /observed -->

- **目标没有定标。** `timingGate` 是 `Uncalibrated`。契约里的建议值是冷首帧 1000、热首帧 500、可输入 1500，只列出来对照，不作通过判定。
- **冷首帧的大部分是系统检查新文件**，在桌面开始工作之前。所以安装或更新后的第一次启动会多等约 1 秒。正式签名并公证后的包可能不同，没有测过。
- **负载会改变这些数字。** 测量时如果同一台电脑上还有别的构建在跑，数字偏大，要和 `machine.loadAverage` 一起看。
- 组合规模里引擎认得全部 30 个连接器，测量的运行里一个也没有启动。

没有测到的：

- 「冷」不是重启电脑后的首次打开。程序是新拷贝的，文件已从系统缓存清出，系统自己共用的部分仍是热的。
- 首帧画在内存里，没有真实窗口。引擎就绪与扩展激活由同一条消息得知，两个时刻相同。
- 首次与再次工具用的是不需审批的内置命令，没有测连接器的首次使用。
- 契约里的四种对照构建（`optimizedLegacy`、`legacy267`、`native267`、`native267RustAi`）没有放在一起比较，Windows 没有测，因此不能说比旧客户端快或慢。

## T24：能力与决定权对照

[`verify-t24-parity.ts`](../../../scripts/native-architecture/verify-t24-parity.ts) 从旧端源码取出全部入口，再逐项核对清单里的原生文件、符号和用例。它随 `check.ts` 运行，反例另在 ui-mac 的 `native-architecture.test.ts` 里运行。

级别不能超过所引用例能证明的级别，上限由校验器沿着用例真正调用的测试代码判定，不看用例放在哪个目录：

- 既用正式装配（`CompositionProfile::Production` 或 `production_host`）又打开窗口，才到④；引擎再由仓库源码启动，才到⑤。
- 只有替身装配、文件、进程、线程或本机连接的到③，只在内存里核对规则的到②。
- ⑥和⑦必须引用在候选包上运行的那一条用例，同一文件里的其他用例不算。

一个条目的级别是最强那条用例的级别，只到更低级别的部分写在 `gap` 里。校验器还要和旧提交比较：浅克隆没有历史，只按文件核对；完整克隆取不到基线或 #2058 时报错。

一条用例能证明什么是一回事，有没有跑过是另一回事，后者只看候选包的记录：T22、T25、G10 的记录，以及其余被引用的原生用例和 88 项决定的证明用例的 `t24-cases.json`。条目所引的用例，记录里都有且通过，条目才计入。改过名、被跳过或没有跑过的用例会让校验失败并点名。

记录只对它自己的候选包有效。候选包由哪些内容构建，用 `candidate.productTrees` 里的 git 内容标识说明：桌面代码和它的测试、`packages`、补丁、锁文件，以及构建和校验脚本（`inputs.ts`）。当前源码与它有一处不同，包括还没有提交的改动，或者记录属于 `native267RustAi`，条目就都读作 `not proven on this candidate`，汇总和 `check.ts` 也这样计数。产品在候选包之后继续前进不算错误，只是要在新的候选包上重做。PR 压缩合并后提交号会变，内容标识不变，所以不影响判断。

<!-- parity: prove-candidates.ts --records -->

301 条删项或改坏的反例全部被查出。

| 旧端清单 | 条目 | 已核对 | 有缺口 | 说明了不需要 | 其中到⑥或⑦ |
| --- | --- | --- | --- | --- | --- |
| 界面 | 19 | 5 | 13 | 1 | 6 |
| IPC 能力 | 36 | 3 | 33 | 0 | 18 |
| 菜单与快捷键 | 28 | 17 | 9 | 2 | 1 |
| 系统回调 | 12 | 3 | 8 | 1 | 1 |
| 上游组件 | 11 | 5 | 6 | 0 | 8 |

在原生完全没有对应的条目：`feedback-report`。

<!-- /parity -->

### 22 项 AC

<!-- criteria: prove-candidates.ts --records -->

「满足」只指 macOS：满足 6 项（AC-04、07、15、16、17、20），部分 15 项，未通过 1 项（AC-03）。Windows 全部没有验证，所以没有一项 AC 完整通过。每项的用例见 JSON。

| AC | macOS | 级别 | 缺口 |
| --- | --- | --- | --- |
| AC-01 | 部分 | ⑦ | 候选包上没有对比可信与未信任项目，也没有核对模型请求里带着身份与行为说明；没有出厂命令层，`/init`、`/review` 缺失，候选包也没有随带技能 |
| AC-02 | 部分 | ⑦ | 没有在屏幕上开窗：画面都在无界面的 `rune::Runtime` 里核对；旅程的桌面一侧是测试程序里的同一份发布库，不是包里的可执行文件。包里的程序只走过 `--headless-smoke` 和 `--engine-smoke` |
| AC-03 | 未通过 | ⑥ | 交付的候选包 `native267` 仍用 TypeScript AI SDK。只把引擎换成 `native267RustAi` 的候选包走过同一条旅程和同一次升级，但切换要按 ADR-037#switch 单独决定；三路的模型都由测试服务器应答，没有连过真实供应商 |
| AC-04 | 满足 | ⑥ | — |
| AC-05 | 部分 | ④ | 没有用真实的 `NSWindow`、VoiceOver 和系统缩放验证；没有对照批准的样张 |
| AC-06 | 部分 | ⑥ | 阅读位置只有领域层用例，没有从窗口验证；窗口只恢复所选模型和上次的文件夹，不恢复页面、草稿和窗口位置。两窗场景没有在候选包上走过 |
| AC-07 | 满足 | ⑥ | — |
| AC-08 | 部分 | ⑥ | 排队（queue）、插入（steer）及已受理回合断流期间新输入未受理草稿的保留尚未从窗口经真实或候选包引擎验证（现有证据为组件级②与宿主替身级③） |
| AC-09 | 部分 | ⑥ | 一行里有几条命令时，「始终允许」分不清它们之间是 `&&` 还是 `;`：引擎不交出原文；引擎扩展一侧的前缀规则仍会放行复合命令，如 `cargo *` 放行 `cargo test && cargo fmt`（U-51，搁置）；收回规则、两窗相反作答和一次批准多个文件夹没有在候选包上走过 |
| AC-10 | 部分 | ⑥ | HTML 预览和 MCP App 不画出内容：`PlatformWebSurfaceBackend` 只有策略、分区、Cookie、CSP 和文档服务，`#![forbid(unsafe_code)]` 下没有挂接 `WKWebView`/`WebView2`；Office 文档只显示提取出的内容，不还原版式。候选包没有随带 Office 与文档运行时；云端运行的产物没有打开入口 |
| AC-11 | 部分 | ⑤ | 退出应用后到期任务不会运行：没有向 `launchd` 或任务计划程序登记；没有在候选包的引擎上跑过自动化 |
| AC-12 | 部分 | ⑥ | 反例改坏的是仓库源码。没有在候选包上逐项改坏、再恢复，并从窗口看到原有结果 |
| AC-13 | 部分 | ④ | 没有真实账号、真实扣费和真实平台；钱包只显示地址，不画出网页，用户不能在应用里充值 |
| AC-14 | 部分 | ⑥ | 对话里装完扩展后，桌面不应答引擎的 `codepuppy.hub.request.request`：模型要等 20 秒，只得到「已提交」；围栏外的包管理器请求（`Authorize`、`Bind`）立即回答 `UNAVAILABLE`，页面用 `unserved_shell` 提示写出没有照批准执行的命令；需要宿主授权、容器或随包 Node（`bundledNode`）的连接器，原生不启动；停用、卸载、登录与隔离没有在候选包上走过，没有连过真实的 OAuth 服务 |
| AC-15 | 满足 | ② | — |
| AC-16 | 满足 | ⑦ | — |
| AC-17 | 满足 | ⑥ | — |
| AC-18 | 部分 | ② | 命令行工具安装器、反馈报告和日志导出在原生没有对应，应用内更新、系统通知和登录时启动也没有接通，逐项记在清单里 |
| AC-19 | 部分 | ② | 没有系统地去掉 BYOK 特判和重放去重来确认反例会失败；旧端其余样本没有统一回放 |
| AC-20 | 满足 | ⑥ | — |
| AC-21 | 部分 | ⑦ | 发布清单用一次性的 ed25519 测试密钥签名，应用没有 Developer ID 签名和公证；从 0.3.10 升级是在临时目录的副本上做的，两端都换成测试标识和临时签名；Windows 没有候选包 |
| AC-22 | 部分 | ② | Token 没有计量；没有同类任务的基线，不能说明是否提速 |

<!-- /criteria -->

### 10 项能力

<!-- capabilities: prove-candidates.ts --records -->

| 能力 | 级别 | 缺口 |
| --- | --- | --- |
| `account.sign-in`（AC-13） | ⑥ | 登录在 T22 里连到测试的账户服务。续期与换账号只到④；钱包只显示地址，不画出网页 |
| `models.custom`（AC-07） | ⑥ | 回答来自测试服务器，没有连过真实供应商，页面上也不能测试连接；没有缓存目录时，内置供应商的模型要等引擎登记后才出现 |
| `conversation.send`（AC-01、AC-08） | ⑥ | 首次发送若赶上引擎还没登记模型，会被拦在输入框里，草稿保留，需再按一次；排队与插入只有组件级（②）和宿主替身级（③）的证据。没有斜杠命令、@ 提及和粘贴图片 |
| `conversation.approval`（AC-09） | ⑥ | 一行里有几条命令时，「始终允许」分不清 `&&` 与 `;`；一次批准多个文件夹只到③ |
| `workspace.files`（AC-06、AC-10） | ④ | 差异与终端只到④，编辑与保存只到③，都没有在候选包上走过；终端按行输入、按纯文本显示，全屏程序用不了 |
| `workspace.preview`（AC-10） | ⑥ | 网页与 MCP App 不画出内容；Office 文档不还原版式 |
| `customization.install`（AC-14） | ⑥ | 对话里装完后，模型 20 秒后只得到「已提交」；从目录页安装、停用与卸载只到④；语言服务没有返回过真实诊断 |
| `automation.run`（AC-11） | ⑤ | 退出应用后不会到期运行；没有在随包引擎上跑过；不能定时刻或写 cron |
| `automation.cloud`（AC-11、AC-13） | ④ | 没有真实云端，没有产生过真实扣费；视频提问已接到云域，只在宿主替身上走过（③）。超长片段不会自动减半 |
| `settings.save`（AC-04、AC-05） | ⑥ | 能力配置的改动在下一次启动引擎时才生效；通知、声音和「用什么打开文件」只保存，没有功能读取 |

<!-- /capabilities -->

### 88 项决定

<!-- decisions: prove-candidates.ts --records -->

登记的 88 项决定共 108 个证明文件、392 条用例，都在本候选包的源码上跑过，392 条通过。逐条结果见 [t24-cases.json](t24-cases.json)。

这些证明文件里另有 10 条 OpenCode 自带的用例不通过。这是既定决定的结果，不是缺陷：我们在 `packages/core/src/permission.ts` 里的改动取代了它们期待的行为。它们不计入上面的条数，也不证明任何决定：

| 文件 | 取代它的决定 | 为什么 | 用例 |
| --- | --- | --- | --- |
| `packages/core/test/tool-shell.test.ts` | `engine-db-records-not-honoured` | 引擎判定权限时不采用库里已存的批准；这些用例先存一条批准，再期待它放行 | pipeline redirect keeps the redirect target visible to exact approval and denial；zsh: for value ($(printf a)) do printf %s "$value"; done；bash: printf %s "$(probe() case value in (value) printf hello;; esac; probe)"；bash: heredoc substitution reuses existing approvals；bash: function and case reuses existing approvals；bash: arithmetic statement reuses existing approvals；zsh: heredoc substitution reuses existing approvals；zsh: function and case reuses existing approvals；zsh: arithmetic statement reuses existing approvals |
| `packages/core/test/tool-shell.test.ts` | `permission-session-grant` | 「始终允许」不写成项目级的已存批准；这条用例期待它写进去 | declarations reuse approvals while substitutions retain reject/once/always behavior |

88 项里，81 项由随包引擎执行（其中 5 项打包在 `sidecar.js` 里），5 项的原有代码属于旧端、不在候选包里，2 项是构建与测试脚本。

37 项有原生用例，其中⑦ 1 项、⑥ 16 项、⑤ 7 项、④ 4 项、③ 7 项、② 2 项（②只在内存里核对规则）。其余 51 项也在②：证明用例运行在 TypeScript 一侧，说明引擎仍守着这些决定，没有原生用例断言它。有原生用例但仍有缺口的 26 项：

| 决定 | 属主 | 级别 | 缺口 |
| --- | --- | --- | --- |
| `tool-policy-execution-gate` | `codepuppy-permissions` | ⑥ | 候选包上，只读档的 `write` 和 `shell` 都没有执行，也没有询问。「先于其他钩子」只有引擎侧用例。 |
| `tool-policy-three-state-ask` | `codepuppy-permissions` | ⑥ | 询问会等用户，批准前不运行。「别的插件不能把询问改成允许」只有引擎侧用例。 |
| `tool-policy-document` | `codepuppy-permissions` | ⑤ | 桌面按同一格式写整份文档，拒绝重复和坏记录；真实引擎读它，从下一次调用起照它执行，重启后也一样。候选包上没有走过。 |
| `tool-policy-settings-api` | `codepuppy-permissions` | ⑤ | 候选包上没有走过按工具改策略。 |
| `adr041-display-snapshot` | `codepuppy-permissions` | ② | 桌面读取快照并核对来源。快照由引擎侧生成，只有引擎侧用例证明它不可变。 |
| `adr033-receipt-premises` | `codepuppy-permissions` | ⑥ | 候选包上核对过：换一条命令要重新询问，写进引擎库的批准不算数。指纹过期后拒绝执行只有领域用例。 |
| `adr033-decision-receipt` | `codepuppy-permissions` | ⑥ | 结果未知时重放原决定只在测试引擎上走过。 |
| `engine-db-records-not-honoured` | `codepuppy-permissions` | ⑥ | 库里的其他记录只有引擎侧用例。 |
| `plan-directory-in-engine-data` | `codepuppy-session` | ⑥ | 计划由自动档的对话写出。桌面没有页面能选引擎自带的 plan 代理。 |
| `adr041-history-display-conversion` | `codepuppy-session` | ② | 原生没有这项转换。以后如果决定迁移旧版历史，要另行实现。 |
| `l1r-review-turn-supply` | `codepuppy-session` | ③ | 引擎由测试提供，没有在真实引擎上审查过。 |
| `chat-install-main-owned` | `codepuppy-extensions` | ⑥ | 候选包上走过的是改动之前的做法（在扩展页再确认一次），这一版还没有在候选包上走过。 |
| `project-file-change-events` | `codepuppy-engine` | ③ | 事件由测试引擎发出，没有在真实引擎上走过。 |
| `project-agent-permissions` | `codepuppy-permissions` | ④ | 项目里代理自定的权限、模型和模式会逐项列给用户，允许后才写进引擎读的信任记录，引擎按项目文件夹认得这条记录。已信任项目的只读代理不能改文件，只有引擎侧用例。 |
| `provider-allowlist` | `codepuppy-models` | ⑥ | 候选包上三类允许的来源都能选、能回答。不在名单里的供应商会被挡下，只有引擎侧用例。 |
| `project-opencode-config-trust` | `codepuppy-permissions` | ④ | 项目的连接器在允许后运行、插件在单独确认后运行，已用真实引擎验证。拒绝、读不出配置和重启后不再问，引擎由测试提供。 |
| `package-disable-pending-mcp-requests` | `codepuppy-extensions` | ③ | 引擎由测试提供，没有在真实引擎上停用过包。 |
| `plugin-hook-elicitation` | `codepuppy-extensions` | ③ | 没有由插件钩子发起提问的原生用例。 |
| `plugin-language-services` | `codepuppy-extensions` | ④ | 用例核对发出的消息，没有让真实语言服务返回过诊断。 |
| `mcp-elicitation-reaches-user` | `codepuppy-extensions` | ⑥ | 候选包上由本机连接器提问，用户在对话里作答。远程连接器和插件钩子的提问没有走过。 |
| `mcp-oauth-client-and-revocation` | `codepuppy-extensions` | ⑤ | 登录、切换账户和退出都在真实引擎上对着测试服务走过：登记的名字是 Code Puppy，换账户另外登记一次，登好才收回原来的钥匙，退出时先删掉本机的钥匙再请服务收回，服务没有确认时连接器那一行会说明。取消过的登录页回到下一次登录，只有引擎侧用例。没有连过真实的 OAuth 服务，候选包上没有走过。 |
| `engine-data-config-sovereignty` | `codepuppy-engine` | ⑦ | 没有核对模型请求里带着这些说明。 |
| `execution-fence-scope` | `codepuppy-platform` | ⑥ | 候选包上走过批准单个项目外文件夹和 `FullUnsandboxed`。一次批准多个文件夹时全部放行或全部拒绝，在候选包的引擎上走过；这一条不在候选验收里，要另外跑。Windows 和 Linux 没有系统级围栏。 |
| `runtime-plugin-admission` | `codepuppy-extensions` | ③ | 用户授权绑定到来源，崩溃后隔离。求值前的检查点和保留身份保护只有引擎侧用例。 |
| `mcp-2026-skills-and-tasks` | `codepuppy-extensions` | ③ | MCP 任务只连过测试用的连接器。 |
| `location-viewed-not-idle` | `codepuppy-engine` | ③ | 引擎由测试提供。没有核对真实引擎因此不回收该目录。 |

<!-- /decisions -->

## AC-22：开发效率

**Token 没有计量，也没有同类任务的基线，所以不能说明是否提速，这里也不给出节省比例。**

| 试点 | 用时 | 质量 |
| --- | --- | --- |
| `T14` | 31 分 47 秒 | 0 处回归 |
| `T15` | 约 57 分 | 发现 1 个 TLS 计时器缺陷 |
| `T21` | 37 分 41 秒，与 `T13` 同一路完成，没有拆开 | 回归数没有提供 |

试点用时由任务编排方提供。计费 Token：`unmeasured (CLI does not expose billing token counters)`。

| 批次 | 合并 | 间隔 | 独立审查（各 1 轮） |
| --- | --- | --- | --- |
| T00–T05 | `ec870e3243` | — | 12 项，全部已改（Blocker 2、Major 10、Minor 0） |
| 第一波 | `365dd97758` | 2 小时 58 分 | 19 项，全部已改（Blocker 5、Major 12、Minor 2） |
| 第二波 | `cdd1e8de43` | 12 小时 18 分 | 28 项，全部已改（Blocker 12、Major 15、Minor 1） |
| 第一批 C1/C2 | `63a157a4f7` | 6 小时 11 分 | 21 项，全部已改（Blocker 0、Major 20、Minor 1） |
| 第二批 C3/C4 | `619a3d0991` | 3 小时 45 分 | 14 项，全部已改（Blocker 1、Major 12、Minor 1） |
| 扩面前基础证明 | `200ddfa953` | 1 小时 39 分 | 9 项，全部已改（Blocker 0、Major 5、Minor 4） |
| 第三批 C5 | `8c02e4feea` | 7 小时 18 分 | 20 项，全部已改（Blocker 3、Major 15、Minor 2） |
| 候选包与评估 C6 #2056 | `12d2c0f90d` | 4 小时 30 分 | 14 项，全部已改（Blocker 1、Major 10、Minor 3），修改没有复审 |
| 第一批 #2058 | `5ecc903e40` | 3 小时 49 分 | 13 项，全部已改（Blocker 0、Major 8、Minor 5），修改没有复审 |
| 第二批 A #2060 | `99eceadb52` | 2 小时 27 分 | AC-FAIL 10 项、OBS 3 项。修复没有再做独立审查 |
| 第二批 B / 第三批 A #2062 | `d21c440a31` | 2 小时 48 分 | AC-FAIL 12 项、OBS 4 项。AC-FAIL #1 撤销，#2 只修 Rust 一半（U-51），OBS #3 未改；修复没有再做独立审查 |
| 第三批 B #2063 | `939bd1ecc0` | 4 小时 35 分 | AC-FAIL 13 项、OBS 5 项。13 项 AC-FAIL 全部已改；修复没有再做独立审查 |
| 第四批（本批） | 没有合入 | — | AC-FAIL 2 项、OBS 3 项。2 项 AC-FAIL 全部已改，OBS #1 记为缺口，#2 已改，#3 留作后续；修复没有再做独立审查 |

「间隔」是与上一次交付合并之间的日历时间，含等待、审查和并行的治理改动，不是工时。宿主、契约和门禁由各批共用，没有分摊给试点。

合并冲突：第二批 C3/C4 变基时 `scripts/native-architecture/README.md` 有一处文字冲突，其余各次合并的 `merge-delta` 都退出 0。第一批 C1/C2 的 PR 没有记录 `merge-delta`。第三批 C5 合并后有 5 个文件的断言仍按单路行为书写，另行对齐。

## T26：替换条件

### macOS arm64

1. AC-03：交付的候选包没有换成 Rust AI SDK，需要 ADR-037#switch 要求的独立决策与门禁。
2. 用户会直接遇到的能力缺口，见 `openForUsers` 与 `t24-parity-manifest.json`。
3. 候选包没有在真实窗口、VoiceOver、真实钥匙串弹窗和真实账号上走过旅程。旅程的桌面一侧是测试程序里的同一份发布库。
4. 从 0.3.10 升级只在副本上用测试标识和临时签名验证过，没有用正式签名走过。
5. 没有 Apple Developer ID 签名、公证和负责人的发布授权，发布清单用的是一次性测试密钥。
6. #2056、#2058、#2060、#2062、#2063 和本批各做了一轮独立审查，审查后的修复没有再审。

### Windows x64

已有的只是静态证据：操作系统分叉只出现在 `codepuppy-platform`，DACL、Job Object、薄启动器与内嵌 SQLite 备份有合同用例。本机的离线 `rustup` 只有 `aarch64-apple-darwin`。

1. 没有编译过 `x86_64-pc-windows-msvc`，`cfg(windows)` 的代码也没有编译过。
2. 没有安装包。
3. 没有 Authenticode 签名，也没有适用手动分发例外的决定。
4. 没有连过真实的 WSL。
5. 没有在 Windows 设备上跑旅程和 T25。

### 替换前必须成立的条件（2026-12-30）

上面两份清单写于 12-24，对着旧候选包；源码后来补上的能力没有回写到「用户会直接遇到的缺口」。下面两张表按最终候选包 `431a74f45d82…`（源提交 `4df7951319`）的回执和源码 `a6aa49aaa0` 填写，只列事实，不作结论。

- 规则：可替换只由 T26 按平台得出，任一适用条件失败或待证，这个平台就暂缓（`spec.md:109,111`）。一个平台不能替另一个平台作证（`plan.md:160`）。
- `spec.md`、`plan.md` 是 `alpha-work@f695c47` 的 `docs/specs/codepuppy-native-upgrade/`。回执在本机 `~/.cache/cp-native-u30/evidence/final-p21g/task-receipts/`。「真机手册」是 [native-device-verification.md](../../runbooks/native-device-verification.md)，「发版手册」是 [distribution.md §6](../../runbooks/distribution.md#6-原生客户端040-起签名公证磁盘映像和更新源)。
- 签名会改变包的指纹，签完以后要对着签好的包重新取证（`plan.md:252`）。

**macOS arm64**

| 条件 | 依据 | 状态 | 证据 | 谁判定 |
|---|---|---|---|---|
| 核心旅程连续可用（T22） | `plan.md:244` | 70 项里已证 48、部分 22 | `t22-core-journey.md` | 独立复核 |
| 每项功能与 0.3.10 一致，本身也正确（T24，AC-18、AC-19） | `plan.md:246`，`spec.md:202-203` | 138 项里已证 79、部分 58、环境不具备 1；两项结论都未判定 | `t24-parity.md` | 独立复核 |
| 同一个包真机安装、升级、重开、失败恢复（T25，AC-21） | `plan.md:247,281`，`spec.md:205` | T25 共 177 项，已证 122；其中安装 7 项只有「重开」已证 | `t25-candidate.md:80-87` | 独立复核 |
| 真实账号从浏览器登录，凭证进用户的钥匙串（AC-13、AC-20） | `spec.md:197,204` | 没有做过；登录回来要签名安装和真实账号 | `t25-candidate.md:62-66,78`；真机手册 M3、M4 | 独立复核 |
| 三条线路各真实调用一次本地 Rust SDK（AC-03） | `spec.md:187`，`plan.md:234`，ADR-037#switch | 候选包用的是 TypeScript SDK（`candidate.json` 的 `sdkMode`）；要求的独立决定没有做 | 候选包的 `candidate.json`、`t25-candidate.md:38-40` | 负责人，先有独立的能力清点和行为反转门禁 |
| 中文输入法、键盘、读屏都能完成主路径（AC-05） | `spec.md:189` | 完整路径 7 项里已证 5；输入法候选窗和真人听旁白没有做 | `t24-parity.md:43-44`；真机手册 M5、M6 | 独立复核 |
| 自动化到点只跑一次，睡眠和重启后不丢（AC-11） | `spec.md:195` | 系统到点触发和真实睡眠没有跑过；另外 7 项没有保留单条结果 | `t24-parity.md:77-84`；真机手册 M8 | 独立复核 |
| 新旧客户端并存，互不改数据（AC-16） | `spec.md:200` | 完整路径 4 项都是部分：3 项的旧端是同一提交的开发构建，1 项的数据是当场造的；受控集成 2 项没有保留单条结果 | `t23-native-package.md:36-41` | 独立复核 |
| 权限矩阵（AC-09） | `spec.md:193` | 56 格里已证 35；19 格等登记（其中 16 格没有留下原始输出），1 格没有 0.3.10 的样本，1 格要真实 Docker，用例只有占位 | `t25-candidate.md:41-61` | 独立复核 |
| 性能矩阵（RT-16） | `spec.md:248`，`plan.md:361` | 计划是两个构建各 30 次；这一版只量了 `native267` 的 30 次，失败 0 次 | `t25-candidate.md:317-329` | 独立复核 |
| Developer ID 签名、公证、装订 | `plan.md:281,322` | 没有做；材料和脚本都在（`scripts/native-release/`），没有用真证书跑过 | 发版手册 | 负责人授权，独立复核看结果 |
| 从真实的 0.3.10 原地更新，失败能退回 | `plan.md:281` | 只在副本上走过，用测试标识和临时签名 | `t25-candidate.md:83,85`；真机手册 M9、M10 | 独立复核 |
| 例外逐条有依据，没证明的不放行（AC-21） | `plan.md:248`，`spec.md:111` | 逐项判定没有执行；例外清单没有按最终候选包重写 | `t26-replacement-decision.md:48-50` | 独立复核，再由负责人决定 |
| 发布、切流、退役旧客户端的授权 | `plan.md:19,21` | 没有 | — | 负责人 |

**Windows x64**

| 条件 | 依据 | 状态 | 证据 | 谁判定 |
|---|---|---|---|---|
| 实编 `x86_64-pc-windows-msvc`，产物能启动（AC-06） | `plan.md:281` | 没有编译过；本机没有这个目标 | 真机手册 §2.1 | 独立复核 |
| 安装包和薄启动器 | `plan.md:245,281` | 没有；只有启动器的描述格式 | 真机手册 §2.1 | 独立复核 |
| Authenticode，或有依据的适用例外 | `plan.md:281,322`，`../codepuppy-native-integration/spec.md:131` | 两样都没有；认可的发布者名单是空的 | `scripts/native-package/release-manifest.ts:40`、`release.ts:131` | 负责人 |
| DACL、Job Object、SQLite 完整性、WAL、备份恢复 | `plan.md:281` | 只有合同用例，在 macOS 上跑 | `tests/integration/candidate_packaging_and_backup.rs:190-227` | 独立复核 |
| 协议注册、系统数据保护、路径 | `plan.md:322` | 协议没有登记；其余写了没有跑过 | 真机手册 §2.1 | 独立复核 |
| WSL 与退出 | `plan.md:281,322` | WSL 只有路径换算，退出没有跑过 | `crates/codepuppy-engine/src/connection/directories.rs` | 独立复核 |
| 权限矩阵：Windows、WSL 各 4 格（AC-09） | `spec.md:193` | 没有用例 | `t26-replacement-decision.md:18`；真机手册 W8、W9 | 独立复核 |
| T22、T24、T25 在 Windows 上各做一遍 | `plan.md:244-247`，`spec.md:109-111` | 登记 270 项，执行 0 项 | 回执都写明「Windows 和 Linux：没有执行」 | 独立复核 |
| 性能矩阵（RT-16） | `spec.md:248`，`plan.md:361` | 0 次 | — | 独立复核 |
| 三条线路各真实调用一次本地 Rust SDK（AC-03） | 同 macOS | 没有执行 | — | 负责人，条件同 macOS |
| 发布、切流的授权 | `plan.md:19,21` | 没有 | — | 负责人 |

## 复现

构建、校验、升级、性能和旅程由一条命令依次做完，见 [T09 / T23](../2026-12-22-t09-t23-candidate-g10/README.md#命令)。单独重跑其中一步：

```sh
export CARGO_TARGET_DIR=<工作树以外的目录>   # bun 须在 PATH，工作树须干净
bun scripts/native-package/run-benchmarks.ts --bundle "<候选包>/Code Puppy.app" --evidence <目录>     # 期间不要做别的事
bun scripts/native-package/verify-t22-t25.ts --bundle "<候选包>/Code Puppy.app" --benchmarks <目录>/t25-benchmarks.json
bun scripts/native-package/verify-cases.ts --bundle "<候选包>/Code Puppy.app" --evidence <目录>          # 被引用的原生用例与 88 项决定的证明用例
bun scripts/native-architecture/verify-t24-parity.ts
```

候选包的产品代码与工作树不同时，前三个脚本会拒绝运行。
