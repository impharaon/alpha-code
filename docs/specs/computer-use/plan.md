---
id: PLAN-computer-use
title: 桌面操控实施计划
summary: 本仓切片 A（内核 KR9、随包签名 cua-driver、桥接服务、CuaDaemonHost、三档权限、无图省截屏与四层感知面）与切片 B（屏蔽 install_ffmpeg、钉住含 package:computer-use 的五包预装种子、主进程模块体积基线）的文件、顺序、风险与证明。
kind: plan
status: active
spec: impharaon/alpha-work:SPEC-computer-use
design: impharaon/alpha-work:DESIGN-computer-use
owners: [owner]
last_reviewed: 2026-12-14
---

# PLAN-computer-use｜桌面操控实施计划

本文件属于 `impharaon/alpha-code`，执行票为 [#2010](https://github.com/impharaon/alpha-code/issues/2010)。规格与设计由 `impharaon/alpha-work` 拥有：

- [规格 v1：docs/specs/computer-use/spec.md](https://github.com/impharaon/alpha-work/blob/6987cffbcf599734a952523601bdcd6207c82330/docs/specs/computer-use/spec.md)（下称「规格」）。
- [设计 v1：docs/specs/computer-use/design.md](https://github.com/impharaon/alpha-work/blob/6987cffbcf599734a952523601bdcd6207c82330/docs/specs/computer-use/design.md)，含 §10 的 D-01..D-05（下称「设计」）。

读码基线为 alpha-code `a5e55c7785`；上游读码基线为 `trycua/cua` tag `cua-driver-rs-v0.73.7`（commit `fb3fb6b9a05ac64c9a3775e226814aab2718a0c9`）。本文件不重述冻结决定，只写落点、顺序、风险与证明。交付状态仍在 Issue / Alpha Delivery。

## 切片总览

| 切片 | 交付范围 | AC 归属与集成依赖 |
| --- | --- | --- |
| A 内核与宿主底座 | `@codepuppy/kernel@0.0.7`（KR 9）tarball 与 `kernel-pin.json`；两平台 `cua-driver` 获取、校验、嵌套签名与摘要封口；`cua-mcp/server.js` 与工具清单；第一方声明；`CuaDaemonHost` 与 `reach()` 凭据；三档规则、无图省截屏；ADR-005 四层中的身份、工具说明、缺权诊断与对齐测试 | AC-01..AC-06 的宿主侧。产出的 kernel tarball 交 codepuppy-plugins#44 消费 |
| B 预装种子封口 | `bun scripts/sync-preinstall-seed.ts` 钉住含 `package:computer-use` 的 5 包 Release；种子技能正文进入四层对齐（Tier 2）；打包产物端到端 | AC-01 的「已安装且已开启」与首轮工具表、AC-05 的种子与目录侧回读、AC-01..AC-06 的打包验收。依赖 codepuppy-plugins Release `v2026.12.14.3`（#45 合入 `9ceb1e67`）。展开见下节；同片按 r2 编排器裁决屏蔽 `install_ffmpeg` 并抬主进程模块体积基线 |

切片 A 不改预装种子，因此 A 合入后的应用尚无该包；A 的打包与 Acceptance 证据在 B 完成后一并补齐。

## 切片 A 内核与宿主底座

- 依据：规格 v1 BR-01..BR-08、AC-01..AC-06（宿主侧）；设计 §2 G-01..G-10、§4.1–§4.3、§5、§6、§8 第 2 行、§10 D-01..D-05 @ `6987cffbcf599734a952523601bdcd6207c82330`；alpha-code#2010 当前正文。界面完全复用既有定制中心、工具卡与审批卡，不出稿。
- 核对：Phase: IMPLEMENT — `bc581092bb` · Orchestrator (Gemini 4) · 通过

### 读码定位（影响落点，不是设计变更）

1. **工具声明清单的真实位置**：产品实例只在忽略输出 `packages/ui-mac/out/generated-inputs/office-mcp/tools.json`（`scripts/gen-office-mcp-tools.ts:20`，#1882 R-04），入库的是测试样本 `src/main/fixtures/office-mcp/tools.json`（带 `PROVENANCE.txt`）。`resources/office-mcp/tools.json` 不存在；本片改生成器与样本。
2. **工具定义从哪来**：Office 在构建机上运行已构建的 office-runtime Python 取 `tools_for()`；视频直接 import 入库的 TS 定义。两平台各在本平台构建（Windows 包只在 `windows-latest` runner 上打，`.github/workflows/codepuppy-windows-build.yml:1-8`），因此不存在交叉构建取定义的问题。桌面操控在本平台构建节点里运行刚校验过的 `cua-driver`：先 `list-tools` 取名，再对每个名字 `describe <name>` 取说明与 `input_schema`（上游 `inspect_tools_without_runtime`，`prepare_desktop_environment: false`，`cua-driver/src/main.rs:305-319,550-557`）。不用 `mcp --direct` 的 `tools/list`：它经 `build_driver` 置 `prepare_desktop_environment: true`（同文件 `:274-281`），可能在构建机上触发隐私授权。导出进程注入与运行期相同的零遥测 / 零版本检查环境，并把 `CUA_DRIVER_RS_HOME` 与 `XDG_*_HOME` 指向临时目录。PR 测试不执行二进制，只用一次真实导出的样本。
3. **上游归档布局**（`.github/workflows/cd-rust-cua-driver.yml` @ `fb3fb6b9`，`:1056-1076`、`:580-596`）：`darwin-arm64.tar.gz` 是 universal 二进制，顶层目录 `cua-driver-rs-0.73.7-darwin-arm64/`，内含 `cua-driver`、`cua-cursor-theme`、dylib、Node runtime、头文件、`CuaDriver.app`、`LICENSE`、`THIRD_PARTY_NOTICES.md`。只取 `cua-driver` 与两份许可文件；不随包 `CuaDriver.app`（隐私授权归属必须留在宿主，D-01）。`windows-x86_64-binary.zip` 无顶层目录、**不含许可文件**，只取 `cua-driver.exe`；`cua-driver-uia.exe` 是 UIAccess 工作进程，按用户安装位置无法获得 UIAccess，不随包，后台投递不可用时由驱动如实返回 `background_unavailable`（AC-02）。Windows 的许可文件另按 sha256 钉住 tag commit 的原文件：`LICENSE.md` `c0779290c1d4783169aa3dbfb55feb505e563ef8a004bbf55298ceffcfbda8d9`（MIT，1069 B）、`libs/cua-driver/rust/THIRD_PARTY_NOTICES.md` `5860ee54b73d3d84f8af8a3c3fc996739755297d91e259314416378548ee8f6d`（9965 B，无 AGPL / perception 字样）。两平台统一用这两份钉住文件，不各取各的。
4. **缺权的上游线上码**：`structuredContent.code` 或 `structuredContent.refusal.code` 取 `accessibility_permission_denied`、`screen_recording_permission_denied`、`tcc_permission_denied`、`permissions_pending`、`permission_required`（`cua-driver-core/src/server.rs:198-210`）。宿主只按这些码判缺权，不解析文案。
5. **内核**：`requiredKernelRevision`（`codepuppy-kernel/src/plugin-package.ts:295-307`）今天不看随包定位符；office / video 包因 `presentation.locales` 已到 4，表驱动后要求不变。`KERNEL_REVISION` 被 `plugin-package.fast.test.ts:317`、`tarball.test.ts:25,52` 钉成 8。打 tarball 要求干净工作树并记录 HEAD（`scripts/build-kernel-tarball.ts:20-28`），产物落在忽略的 `packages/codepuppy-kernel/dist/`。
6. **第一方声明匹配**：`codepuppy-first-party-mcp.ts:20-55` 的通用匹配已支持 `{codepuppyNode}` + `{codepuppyResources}/…` + `{workspace}` 三段模板（视频同形，只多缓存槽），`binding` 在模板含 Node 槽时生成（`:104-111`）。预期 core 源码不改，以测试证明。
7. **ext 钩子**：`execute.before` 事件有 `sessionID`、无模型（`packages/plugin/src/promise/tool.ts:39-46`）；按 `context.session.get` 取会话模型、`modelFacts(...).image` 判能否看图（`plugin-package-hooks.ts:338,444` 同一取法）。工具身份按 `policy.factsFor` 判（`plugin.ts:224-227` 的 `isVideoFrames` 同一判法：`source === "mcp"`、`authority.kind === "codepuppy-bundled"`、`origin === "codepuppy-computer-use"`）。
8. **提交后通知**：`packages-store/service.ts:25-26` 只有 `engineProjection`（调 `syncExplicitConfig`），没有订阅接口；身份文件只在 fork 时写（`engine-explicit-config.ts:390-393`），包提交后走 `watchExplicitSources` 的 `refresh`（`:139-153`）。
9. **免问只读名单**唯一权威是 ext `hub-tools.ts:31` 的 `TIER_READ_ONLY_RESOURCES`（`isTierReadOnlyTool` `:36-40` 只认 `plugin` 来源）；「只读」档规则序在 `codepuppy-config-injection.ts:313-331`，`ASK_AGENT` 只经 `tool-policy-default` 档位伪动作免问（`:376`，由 `policy/catalog.ts:67-77` 的 `waived` 生效）。
10. **主进程↔引擎请求**的唯一协议在 `packages/util/src/codepuppy-connector-launch.ts:505-560`（alpha 自有文件，ADR-043 谓词命中）；主进程应答在 `connector-launch-host.ts:142-153`，输入装配在 `connector-launch-generation.ts:116` 与 `server.ts:1270-1279`。

### 改动

路径相对本仓。标「同调用链」的是 brief 范围表之外、但同一条调用链必须改的文件。

| 文件 | 改什么 |
| --- | --- |
| `packages/codepuppy-kernel/src/plugin-package.ts`、`package.json`（0.0.7）、`bun.lock`（机械同步） | 设计 §4.1 第 2 条的 `KERNEL_REVISION = 9` 与 `BUNDLED_LOCATOR_KERNEL_REVISION`，`requiredKernelRevision` 读表后与其余特征取最大值 |
| `packages/codepuppy-kernel/src/plugin-package.fast.test.ts`、`tarball.test.ts` | 旧值 8 的断言改 9；新增 cua-mcp → 9、office-mcp / video-mcp 要求不变、未知定位符 → 当前修订号的用例 |
| `packages/ui-mac/src/shared/computer-use-service.ts`（新） | 唯一权威：声明 ID、MCP 名、定位符、`COMPUTER_USE_SERVICE_COMMAND`；设计 §4.3 的穷举分类表（类别、注解、是否接受可选 `include_screenshot`）与屏蔽集合；导出原始定义的分类 / 剥离纯函数（未分类即抛、剥 `*_out_file`）；`computerUseEnabled(snapshot)`；缺权诊断与断连提示原文；宿主协议 `CuaHostCallRequestV1` / `CuaHostCallResponseV1` 及其严格解码 |
| `packages/ui-mac/src/shared/computer-use-service.test.ts`（新模块的测试） | 分类全集、未知名失败、屏蔽工具与 `*_out_file` 剥离、注解、`include_screenshot` 标记与 schema 一致性、启用判定、协议解码 |
| `packages/ui-mac/scripts/build-cua-runtime.ts`（新） | 两个归档 + 两份许可文件的钉住表（URL、sha256，复用 `build-download.ts` 的缓存与校验）；只解出读码定位 3 的成员到 `native/cua-driver/build/<mac-arm64｜win-x64>/`，成员缺失、文件名含 `perception`、目标架构不符（复用 `src/shared/binary-target.ts` 的 `videoBinaryTarget`）即删半成品并抛；导出 `checkCuaRuntime`、`cuaDriverSigningOptions`、`finalizeCuaSignatures`（签名后重算声明里 `cua-driver/cua-driver[.exe]` 的摘要） |
| `packages/ui-mac/src/main/build-cua-runtime.test.ts`（新模块的测试） | sha 不符、成员缺失、含 perception、架构不符的失败；暂存树只含预期文件；签名选项只命中 cua 二进制路径；封口重写声明摘要 |
| `packages/ui-mac/scripts/bundled-runtimes.manifest.ts`、`bundled-runtimes.ts`、`src/main/bundled-runtimes.manifest.test.ts` | 构建节点 `cua-runtime`、`cua-mcp`（依赖 `cua-runtime`），`office-mcp-tools` 增依赖这两个；资源 `cua-driver-<target>`（三个阶段都跑新检查 `cua-runtime`）与 `cua-mcp`（`server.js`、`tools-schema.json` 必需）；`verifyBundledRuntimes` 分派 `cua-runtime` |
| `packages/ui-mac/scripts/target-arch.ts` | 仅当 `checkCuaRuntime` 需复用其 Mach-O / 构建目录导出时再导出构建目录常量；不需要则不动 |
| `packages/ui-mac/resources/cua-driver-entitlements.plist`（新）、`electron-builder.config.ts` | 设计 §6 的子二进制 entitlements；mac `sign` 的 `optionsForFile` 加 `cuaDriverSigningOptions`，外层封口前调 `finalizeCuaSignatures`；Windows `afterSign` 同样调用；`mac.extendInfo` 补两个用途说明。宿主 `entitlements.plist` 不动 |
| `packages/ui-mac/.gitignore`（同调用链）、`resources/NOTICE.txt` | 忽略 `native/cua-driver/build/` 与 `dist-cua-mcp/`；NOTICE 增 cua-driver（MIT）一节，指向随包两份许可文件 |
| `packages/ui-mac/scripts/build-cua-mcp.ts`（新） | 把 `resources/cua-mcp/server.ts` 打成 `dist-cua-mcp/server.js`；在本平台运行 `cua-driver list-tools` / `describe`（读码定位 2），经共享分类函数写 `dist-cua-mcp/tools-schema.json` |
| `packages/ui-mac/resources/cua-mcp/server.ts`（新） | 设计 §4.2 第 2 条的桥接：`initialize` / `tools/list` 从同目录 `tools-schema.json` 返回，不声明 skills 能力，`skills/*` 与屏蔽 / 未知工具返回 `-32601`；`tools/call` 经 `CODEPUPPY_CUA_ENDPOINT` + `CODEPUPPY_CUA_TOKEN` 发换行 JSON，带上 `_meta["ai.opencode/sessionID"]`；宿主拒绝转成 `isError` 结果 |
| `packages/ui-mac/src/main/cua-mcp-server.test.ts`（新模块的测试） | 用真 MCP 客户端 SDK 经 stdio 驱动构建出的 server：握手与列表不连宿主端点；skills 不可用；调用携带令牌与会话；宿主拒绝变成工具错误 |
| `packages/ui-mac/src/main/fixtures/cua-mcp/describe-darwin.json` + `PROVENANCE.txt`（新） | 一次真实导出的 `list-tools` + 每个 `describe` 原文（darwin），供分类与声明测试使用；记录命令、二进制 sha 与日期 |
| `packages/ui-mac/scripts/gen-office-mcp-tools.ts`、`src/main/fixtures/office-mcp/tools.json` + `PROVENANCE.txt`、`src/main/office-mcp-tools-snapshot.test.ts` | `formats["codepuppy-computer-use"]`：命令 = `COMPUTER_USE_SERVICE_COMMAND`、`environment: {}`、`cwd: null`、`codeSha256` 覆盖 `cua-mcp/server.js`、`cua-mcp/tools-schema.json`、`cua-driver/cua-driver[.exe]`，工具取自 `tools-schema.json`；样本由真实生成器重写；轻量用例核对样本命令与分类结果，构建产物用例沿用 `CODEPUPPY_TEST_BUILD_OUTPUTS=1` 边界 |
| `packages/core/test/codepuppy-mcp-runtime.test.ts` | 桌面操控声明（三段模板、三份受保护文件）在连上前给出声明工具；改命令、改环境或改任一受保护字节即不再认作第一方。`packages/core/src/mcp/codepuppy-first-party-mcp.ts` 预期不改，若真需改，回写偏离记录 |
| `packages/ui-mac/src/main/cua-daemon-host.ts`（新） | 设计 §4.2 第 1、3 条与 §5：恒定端点（Darwin 私有目录 + 长度断言，Win32 回环端口）、令牌签发与吊销、启用态与白名单核对、运行期剥离 `*_out_file`、单飞拉起 `serve`、按 `(generation, sessionID)` 的 `mcp --embedded` 代理（MCP 客户端 SDK 经 stdio）、空闲回收、受控环境白名单（清除外部危险变量）、缺权码映射、一次性系统注册与设置页、≥1500 ms 后换代、断连不重放写动作、`epoch` 取消、`stop()` 收尾。可执行文件路径、Electron `systemPreferences` / `shell`、时钟由构造参数注入 |
| `packages/ui-mac/src/main/cua-daemon-host.test.ts` + `fixtures/cua-mcp/fake-cua-driver.ts`（新） | 假驱动只模拟进程生命周期（记录 argv / env / stdin、按测试指令退出），工具结果原样回放从真二进制采到的线上样本；见证明表 |
| `packages/util/src/codepuppy-connector-launch.ts`（同调用链） | 新请求 `{ operation: "cua-host-grant"; identity }` 与吊销通知，及其严格解析 |
| `packages/ui-mac/src/main/connector-launch-sidecar.ts`、`connector-launch-sidecar.test.ts` | `reach()`：已核验的 `codepuppy-computer-use`（`launchesAsDeclared` + 第一方声明绑定）向主进程取 `{ endpoint, token }`；Darwin 经 `floor` 只放行宿主套接字；经 `grantEnvironment` 注入两个变量；`revoke` 发吊销。其余条目行为不变 |
| `packages/ui-mac/src/main/connector-launch-host.ts`、`connector-launch-generation.ts`、`server.ts`（同调用链）、`connector-launch-generation.test.ts` | 主进程应答 `cua-host-grant` 并处理吊销；把 `CuaDaemonHost` 的签发函数装进 host 输入（与 `appEndpoints` 同一装配点） |
| `packages/ui-mac/src/main/packages-store/service.ts`（同调用链）、`packages-store/service.test.ts` | 提交后监听注册（与 `engineProjection` 同时机）；`CuaDaemonHost` 订阅 |
| `packages/ui-mac/src/main/index.ts` | 启动时只建监听不派生；`quitCleanup` 与 `SIGINT` / `SIGTERM` 并入 `cuaDaemonHost.stop()`（设计 §5 第 2 条） |
| `packages/ext/src/hub-tools.ts`、`hub-tools.test.ts` | `TIER_READ_ONLY_RESOURCES` 追加桌面操控纯只读工具的规范身份（名单取自共享分类表）；`isTierReadOnlyTool` 认 `mcp` 来源下的这一来源 |
| `packages/ui-mac/src/main/codepuppy-config-injection.ts`、`codepuppy-config-injection.test.ts` | `READONLY_AGENT` 在 `mcp:*` ask 之后、`readOnlyAllow` 之前写通配 deny |
| `packages/ext/src/policy/register-policy.test.ts` | 三档行为：见证明表 AC-03 |
| `packages/ext/src/plugin.ts`、`plugin-host.test.ts` | 现有 `execute.before` 内，看不了图的会话对桌面操控中标记接受截图的工具、且未显式传值时置 `include_screenshot: false`（判定为共享纯函数） |
| `packages/ui-mac/src/main/codepuppy-identity.ts`、`codepuppy-identity.fast.test.ts` | 新能力字段 `computerUse`：启用时一行说明本会话可用 `codepuppy-computer-use_*`，停用时无此行 |
| `packages/ui-mac/src/main/engine-explicit-config.ts`（同调用链）、`engine-explicit-config.test.ts` | fork 时与包提交后的 `refresh` 都按运行时快照的 `computerUseEnabled` 重写身份文件 |
| `packages/ext/src/context-injection.ts`、`context-injection-inventory.snapshot.txt`（机械同步） | 能力字段域加 `computerUse`；缺权诊断与断连提示登记为 `tool-failure` 片段 |
| `packages/ui-mac/src/main/websearch-prompt-tool-parity.test.ts` | 工具引用正则覆盖 `codepuppy-computer-use_[a-z0-9_]+`；登记工具集并入声明样本里的桌面操控工具；身份文件按包启停投影；缺权诊断点名的工具都在表内且含 ADR-005 §5 三要素 |
| `docs/architecture/modules.md`、本文件 | 新目录 `resources/cua-mcp/`、`native/cua-driver/` 与 `src/main/cua-daemon-host.ts` 的职责与权威引用；首个实施提交填核对行 |

### 顺序

每步迭代只跑在改的 case（`bun test <file> -t '<case>'`），步末完整跑该步改到行为的测试文件一次。所有命令在对应包目录执行。

1. **A1 内核 KR 9**：内核源码、版本号、`bun.lock` 与两个内核测试文件。提交后在干净工作树执行 `bun run --cwd packages/codepuppy-kernel pack`，记录输出路径与 `dist/kernel-pin.json`（`kernelRevision: 9`、tarball sha256），作为交 codepuppy-plugins#44 的产物写进返回，不入库。之后各步不再改内核目录。
2. **A2 运行时获取**：`build-cua-runtime.ts`、清单 / 执行分派、`.gitignore`、NOTICE 与测试。随后一次性在本机执行 `bun ./scripts/build-cua-runtime.ts` 真实下载校验 darwin 归档，记录 sha、解出成员、无 perception 文件名的输出（Windows 归档只做 sha 校验与成员列表，不在本机执行）。
3. **A3 签名接线**：entitlements、`electron-builder.config.ts`、签名选项与封口用例。
4. **A4 工具导出与分类**：`computer-use-service.ts` 与测试、`build-cua-mcp.ts` 的导出部分；用 A2 的真二进制一次性导出 `describe-darwin.json` 样本（命令与输出写进 `PROVENANCE.txt`）。Windows 专有工具名按上游 tag 的 `platform-windows` 工具注册源码只读核对后补入分类表，由 Windows 构建作可执行证明。
5. **A5 桥接与第一方声明**：`resources/cua-mcp/server.ts`、打包部分、桥接测试、生成器与样本重写、快照测试、core 声明用例。
6. **A6 宿主守护**：`cua-daemon-host.ts`、假驱动与测试（只依赖注入，不接线）。
7. **A7 接线**：协议、`reach()`、主进程应答与装配、提交后监听、`index.ts` 收尾链，及相应测试。
8. **A8 权限与省截屏**：`hub-tools.ts`、注入规则、策略测试、ext 钩子与宿主测试。
9. **A9 四层感知面与文档**：身份能力、显式文件刷新、上下文登记与库存快照、对齐测试、模块地图、本文件偏离记录。
10. **返回前一次**：`affected-tests --list` 选出的全部文件跑一遍，补跑 grep 到的直接消费者（导入 / mock 了改动导出的、枚举构建节点 / 资源 / 声明格式 / 免问名单 / 能力字段的测试）；`bun typecheck` 在 `packages/codepuppy-kernel`、`packages/ui-mac`、`packages/ext`、`packages/util` 各跑一次；`bin/check --static` 一次。不跑全量、不跑 `gate run`。

每个提交不超过 15 个文件；A2、A7 若超出就按「先模块后接线」再拆。本切片是新增能力，没有先红再修的缺陷；实施中若确认既有缺陷，单独记录。

### 风险

- **构建时导出触发授权或出网**：只走 `list-tools` / `describe`（无运行时、不准备桌面环境），并注入零遥测、零版本检查与临时状态目录；一次性导出时用 `lsof -nP -p <pid> -i` 与临时目录列表确认无外连、`$HOME/.cua-driver` 不出现。若上游这两条子命令在该版本仍拉起首启登记进程，由环境变量关闭；关不掉则返回阻塞，不改用别的路径。
- **`describe` 是人读文本**：严格解析（`name:` / `description:` / `input_schema:` 三段，schema 必须是 JSON），任何偏离都使构建失败；样本来自真实输出。导出的名字集合与守护进程运行期 `tools/list` 的一致性，在打包冒烟里对照一次（切片 B）。
- **Windows 工具集只能在 Windows 上实测**：分类表按上游源码补齐两平台名字；Windows 构建遇到未分类名会失败——这是设计要的 fail-closed，处置是补表，不放宽。
- **上游说明文字提到被屏蔽的工具或落盘参数**：一次性导出后统计出现次数并记在 `PROVENANCE.txt`；宿主与桥接都剥参数，屏蔽工具返回 `-32601`。若数量影响模型用法，作为观察返回，不在本片改写上游说明。
- **重新签名覆盖上游签名**：上游二进制带 Cua 的签名与 entitlements（含 application-identifier）；electron-builder 以 `--force` 重签。A3 后一次性执行 `bun run --cwd packages/ui-mac package:mac`（ad-hoc），用 `codesign -d --entitlements :- …/Contents/Resources/cua-driver/cua-driver` 确认只剩设计要求的那一项，并让 afterPack / afterSign 的 `cua-runtime` 检查实际跑一次。签名公证与 Windows 签名链由编排器在发布构建中验收。
- **`cua-cursor-theme` 未随包**：读码只见 `cursor-theme` CLI 调用它；若一次性冒烟显示 `set_agent_cursor_theme` 工具也需要它，同一提交补入成员与检查并记偏离。
- **身份冒名**：免问只读规则按 `mcp:codepuppy-computer-use:<tool>` 写；实施时用一条测试确认第三方 MCP 用同名服务键安装后，其工具不会拿到这一来源（宿主名 / 归属如何派生）。若能拿到，作为设计观察返回，不自行加限制。
- **kernel-pin 记录的 commit**：`alphaCodeCommit` 是分支上的 A1 提交；squash 合入后该 hash 不在 `alpha` 上。tarball 字节与 commit 无关，是否在合入后重打由编排器定。
- **在测试里起真驱动会弹系统授权框**：PR 测试一律用假驱动 + 真实线上样本；真 TCC 流程、焦点不被抢、多会话真实操作只作 Acceptance。

### 证明

命令在所示包目录执行；case 写进所列模块的测试文件。层：fast = 快门；integration = 受影响 PR 与夜间；build-output = `CODEPUPPY_TEST_BUILD_OUTPUTS=1` 时运行（既有边界）；one-time = 记录命令与输出；Acceptance = 打包产物上由编排器 / owner 执行（切片 B 之后）。

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-01 冷启动零进程、静态工具表 | ui-mac `bun test src/main/cua-daemon-host.test.ts -t "no spawn"`：构造宿主并签发令牌后假驱动零启动；`bun test src/main/cua-mcp-server.test.ts -t "static"`：握手与 `tools/list` 期间宿主端点零连接，列表等于 `tools-schema.json` | integration | 若构造或签发就拉起守护，假驱动记录到 `serve`；若桥接在列表时连宿主，端点桩记录到连接 |
| AC-01 连上前已有声明工具 | core `bun test test/codepuppy-mcp-runtime.test.ts -t "computer use"`：声明匹配给出工具；改受保护字节 / 命令 / 环境后不再认作第一方 | integration | 模板或摘要不在声明里则无声明工具；只按名字认则篡改用例被接受 |
| AC-01 已安装且已开启、首轮工具表 | 切片 B 的种子测试与打包 Acceptance | Acceptance | —（本片不改种子） |
| AC-02 会话隔离、断连不重放、平台边界 | `cua-daemon-host.test.ts`：两个 sessionID 各一个代理、同会话复用、换代关闭旧代理；写类调用中途代理退出返回中断提示且不重发；回放真实 `background_unavailable` 样本时原样作为结构化结果返回 | integration | 共用代理时假驱动只见一个 `mcp` 进程；重放时同一调用被发两次；结构化码被吞或抛出则断言失败 |
| AC-02 真机操作与焦点 | macOS / Windows 打包冒烟：两个会话操作目标窗口、核对后置状态、前台应用不变 | Acceptance | — |
| AC-03 三档与跨档硬拒 | ext `bun test src/policy/register-policy.test.ts -t "computer use"`：只读档 `click` / `clipboard_read` / `page` 硬拒，同会话先批准再切只读仍拒；三档纯只读工具不弹卡；请求审批档 `click` 出标准审批；全部批准档直接执行。ui-mac `bun test src/main/codepuppy-config-injection.test.ts -t "computer use"`：通配 deny 位于 `mcp:*` ask 之后、`readOnlyAllow` 之前 | integration | 无通配 deny 时动作工具落到 ask；顺序颠倒时纯只读也被拒；名单缺失时只读档读也弹卡 |
| AC-03 不落盘、无远端技能确认条 | `computer-use-service.test.ts -t "strip"`：导出 schema 无 `*_out_file`；`cua-daemon-host.test.ts -t "out_file"`：调用带该参数时假驱动收到的入参没有它；`cua-mcp-server.test.ts -t "skills"`：无 skills 能力、`skills/*` 为 `-32601` | integration | 只剥一层时另一层的用例收到 / 暴露该参数；声明 skills 能力时客户端会走技能同意 |
| AC-03 纯文本模型省截屏 | ext `bun test src/plugin-host.test.ts -t "include_screenshot"`：看不了图的模型对接受截图的工具注入 `false`；能看图或显式传 `true` 时不改；非桌面操控工具不改 | integration | 无钩子时入参不含该字段；不判模型时多模态会话也被关截图 |
| AC-04 缺权引导与免重启 | `cua-daemon-host.test.ts -t "permission"`：回放真实缺权码后返回诊断原文，辅助功能注册与设置页各只调用一次（重复调用不再调用）；注入时钟过 1500 ms 后下一次调用以 `generation + 1` 重新拉起并成功 | integration | 无映射时缺权当普通错误；无一次性标记时注册被重复调用；无换代时假驱动不见新 `serve` |
| AC-04 停包与退出零残留 | `cua-daemon-host.test.ts -t "lifecycle"`：提交后监听报停用 → 在途启动完成后自毁、全部子进程结束；`stop()` 后无子进程且私有目录删除；`stdin` 管道保持打开且两个存活变量在 env 中。`packages-store/service.test.ts -t "listener"`：提交后通知只在发布快照之后触发一次 | integration | 无 epoch 时迟到的启动留下进程；不并入收尾链时子进程存活；无存活管道时父进程被杀后子进程不退 |
| AC-04 真实授权与父进程被杀 | macOS 打包：未授权首调、勾选后「继续」、`kill -9` 主进程后 `pgrep -f cua-driver` 为空 | Acceptance | — |
| AC-05 宿主侧四层对齐 | ui-mac `bun test src/main/websearch-prompt-tool-parity.test.ts`、`src/main/codepuppy-identity.fast.test.ts`、`src/main/engine-explicit-config.test.ts -t "computer use"`；ext `bun test src/context-injection.test.ts` | parity / engine-explicit：integration；identity：fast | 正则不认连字符名时引用漏检；包停用后身份仍说可用、启用后没写；诊断点名不存在的工具或缺要素即红；未登记片段时库存比对失败 |
| AC-05 目录 / 插件仓三关 | codepuppy-plugins 与 alpha-web 的门禁；本仓只交 kernel tarball（A1 一次性记录） | one-time + 他仓 | — |
| AC-06 获取、许可与洁净 | `bun test src/main/build-cua-runtime.test.ts`：sha 不符、成员缺失、含 perception、架构不符均失败，暂存树只含二进制与两份许可；`bun test src/main/bundled-runtimes.manifest.test.ts -t "cua"`：两平台资源与三阶段检查在场。A2 一次性真实下载输出 | integration + one-time | 去掉校验时坏归档被接受；漏许可或混入扩展文件时检查不拒 |
| AC-06 签名、摘要封口与零遥测 | `build-cua-runtime.test.ts -t "signing"`：签名选项只命中 cua 二进制、entitlements 只含设计那一项；签名后封口重写声明摘要。`cua-daemon-host.test.ts -t "environment"`：`serve` 与 `mcp` 都带零遥测 / 零版本检查 / 状态目录变量，不带 `--no-automation-prompts`，外部危险变量被清除。A3 一次性 ad-hoc 打包与 `codesign` 输出 | integration + one-time | 不封口时 afterSign 检查报摘要不符；漏任一环境变量时断言失败 |
| AC-06 公证、Windows 签名链、运行期零出网与 `$HOME/.cua-driver` | 签名发布构建与 Windows workflow；打包后运行守护处理一次调用，查外连与目录 | Acceptance | — |

本片返回前的相关集即上表文件加第 10 步 grep 到的直接消费者，逐个列入返回。构建产物用例（真二进制导出、真生成器重渲染）只在 `CODEPUPPY_TEST_BUILD_OUTPUTS=1` 下跑一次并记录输出。

### 偏离记录

2026-12-14 · A1：设计 §4.1 第 2 条的定位符表只列了 `office-mcp`、`video-mcp`、`cua-mcp`，而已发货的预装种子还有两个随包定位符 `core-skills`、`dev-kit`（`packages/ui-mac/resources/catalog-v2/preinstall-seed.json`，均声明 `requires.kernelRevision: 4`）。按表外回退到 `KERNEL_REVISION` 的规则，它们会被算成 9：codepuppy-plugins `tooling/validate-contract.mjs:283-284` 要求声明值等于 `requiredKernelRevision`，`tooling/build-release.mjs:127` 用它发 `minKernelRevision`，结果是这两个包在插件仓过不了门、在 KR≤8 客户端里被归入需要新版应用，与设计 G-06 / D-03「其余包不受影响」相反。处置：表里补上这两个定位符，取它们现有的 4，其余语义按设计不变；新增内核用例钉住四个现有定位符仍为 4。设计正文需由 alpha-work 补登这两行。

2026-12-14 · 提交顺序:A1 → A2 → A6 → A7 → A8 → A9(身份部分)→ A3 → A4/A5 → A9(对齐测试)。原因:`finalizeCuaSignatures` 与 afterPack 摘要核对都要第一方声明条目,而声明与分类测试要等真实导出样本(本机到 GitHub 约 45 KB/s,72 MB 归档下载约 50 分钟,标准下载器每次 10 分钟预算下不完;改用可续传 curl 下到临时目录、按 sha256 放进同一构建缓存)。各单元内容与计划相同。

2026-12-14 · A6(`5a30bc2d8b`):缺权判定按上游自己的恢复提示(`recovery_hint.rs:468`)在同一代理里只读调用 `check_permissions {prompt:false}`,用其 `structuredContent.accessibility / screen_recording` 判缺哪一项;探出什么都不缺 ⇒ 原结果照常交回(上游别的拒绝不当隐私问题)。宿主测试的工具结果取自上游 tag 的线上形状(`fixtures/cua-mcp/wire-samples.json` + `PROVENANCE.txt`),PR 测试不运行真驱动(会弹隐私框)。

2026-12-14 · A8(`3f29eea885`):编排器裁决 1 的落点 —— `isTierReadOnlyTool(identity, authority)` 对 MCP 要求 `codepuppy-bundled` 权威;`catalog.ts` 对冒名(同服务名、非随包权威)的工具摘掉按名字写的档位免问(`*` 规则照旧,全部批准档不变)。纯文本省截屏放在新模块 `packages/ext/src/computer-use-hooks.ts`(注入 facts / seesImages,单测可判),`plugin.ts` 只接一行;计划原写在 `plugin-host.test.ts`。三档结论测试放在 `codepuppy-config-injection.test.ts`,用真注入的档位规则加 ext 生产的 `catalogRules` / `evaluate` 求值。

2026-12-14 · A9(`e808fbef52`):身份第三个能力键让最长形状到 1,148 B,超过 `CAP_IDENTITY` 1,024 B,改为 1,280(登记簿的报错原文即此处置);库存快照随之重排列宽。throat 矩阵 8 → 16 组(加桌面操控包启停),快照按 `writeRuntimeSnapshot` 同形写在生产路径。

2026-12-14 · A3:打包阶段的 `cua-runtime` 检查不再比许可字节(安装时已按钉住值核过;打包夹具离线拿不到原文),保留文件集合、零 perception、目标平台与声明摘要。为此补 `fixtures/cua-mcp/runtime.ts`(与视频夹具同形),`mac-target-arch.test.ts` 的打包夹具与 `release-source.test.ts` 的配置装载闭包清单机械同步。`mac.extendInfo` 两条用途说明为中文用户语言。

2026-12-14 · A4:真实导出(0.73.7 darwin-arm64)有 63 个工具,比设计 §4.3 表多出 23 个,按 §4.3 注「显式归类、零隐式放行」逐个归入:`browser_*` 十个归 `page`(`browser_download` 标 destructive);`kill_app`(destructive)、`agent_display`、`set_config`、`start_recording`、`stop_recording`、`replay_trajectory`、`install_ffmpeg` 归 `act`;`get_config`、`get_recording_state`、`health_report` 与 Windows 的 `debug_window_info` 归 `observe`。屏蔽集合补两个:`install_extension`(唯一可装的扩展就是 perception)与 `parse_visual_regions`(跑在它上面)—— 这是本版本 cua-perception(AGPL)的实际入口,依据 BR-07 与规格「不包括」;设计写的 `perception_*` 前缀在本版本没有对应名字,保留。`include_screenshot` 实际在 `get_window_state`、`get_browser_state`、`verify_state` 三个上;`screenshot_out_file` 在 `get_window_state`、`get_desktop_state` 上,构建期已剥,`get_window_state.include_screenshot` 的说明文字仍提到它一次(运行期宿主照剥)。暴露 60 个。导出走 `list-tools` + `describe`(读码定位 2),`$HOME/.cua-driver` 前后都不存在。

2026-12-14 · A9 收尾:模块地图补桌面操控四个落点。`bin/check --static` 的模块体积棘轮提示 `packages/ui-mac/src/main` 比基线多 585 行(新增宿主模块与接线);按该闸规则,抬基线需票面写明原因并在同一 PR 人手改 `scripts/module-size-ratchet.tsv`,交编排器决定,本分支未改该表。

## 切片 B 预装种子封口

- 依据：规格 v1 BR-07、AC-01（已安装且已开启、首轮工具表）、AC-05（种子侧四层对齐）；alpha-work 同步后的设计 v1 @ `079d655`（`core-skills` / `dev-kit` 定位符取 4，`browser_*` 归类，屏蔽集合增 `install_extension`、`parse_visual_regions`、`install_ffmpeg`）；#2010 当前正文（授权按 D-01/D-02 抬 `packages/ui-mac/src/main` 的模块体积基线）；codepuppy-plugins#45 合入 `9ceb1e67135e1f31184311ba618cde55c3bb6ee4` 并发 Release `v2026.12.14.3`（本地同字节副本 `/tmp/cp-plugins-rel-2026.12.14.3`）。
- 核对：`14081d4817` · Orchestrator (Gemini 4) · 通过

### 改动（切片 B）

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/shared/computer-use-service.ts`、`packages/ui-mac/src/shared/computer-use-service.test.ts` | `install_ffmpeg` 从 `act` 表移入屏蔽集合：它经系统包管理器在围栏外下载安装未钉版本的 ffmpeg，随包工具不出网取可执行文件；用例按名字钉住全部屏蔽工具不可调用 |
| `packages/ui-mac/src/main/fixtures/office-mcp/tools.json`、`packages/ui-mac/src/main/fixtures/office-mcp/PROVENANCE.txt`、`packages/ui-mac/src/main/fixtures/cua-mcp/PROVENANCE.txt` | 本机用同一 0.73.7 二进制重跑 `build-cua-mcp.ts`，再由 `computerUseDeclaration()` 重写桌面操控声明：暴露 63 − 4 = 59 个（本版本导出里没有 `history_*` 与 `connect`），`server.js` / `tools-schema.json` 摘要随之变，`cua-driver` 摘要不变 |
| `packages/ui-mac/resources/first-party-plugins.lock.json`、`packages/ui-mac/resources/catalog-v2/preinstall-seed.json`、`packages/ui-mac/resources/catalog-v2/packages/package.computer-use-*.zip` | `bun scripts/sync-preinstall-seed.ts --from-dir /tmp/cp-plugins-rel-2026.12.14.3`：钉住 `v2026.12.14.3` 的 5 个预装包（新增 `package:computer-use@1.0.0`，KR 9；其余 4 个 ZIP 字节不变） |
| `packages/ui-mac/src/main/first-party-reconcile.test.ts` | 用提交进库的真种子与 ZIP：先按旧 4 包启动一次，再按 5 包启动 ⇒ 只新装 `package:computer-use`（启用、全部组件开、标预装），4 包代数不变，运行时快照的 `computerUseEnabled` 由假转真 |
| `packages/ui-mac/src/shared/plugin-mcp-config-app-paths.test.ts` | 种子里新增的随包 MCP `codepuppy-computer-use` 也经真实激活路径绑到第一方声明（声明表补桌面操控一格） |
| `packages/ui-mac/src/main/websearch-prompt-tool-parity.test.ts` | 第 2 层显式含 `package:computer-use` 的 `SKILL.md`，其点名的桌面操控工具逐个在声明里 |
| `scripts/module-size-ratchet.tsv` | `packages/ui-mac/src/main` 一行按实测从 67478 抬到 68063（+585，全部来自本分支，逐文件归因写在该行） |

### 顺序（切片 B）

1. **B1 屏蔽 `install_ffmpeg`**：分类表与用例；本机重建 `dist-cua-mcp/`（`$HOME/.cua-driver` 前后都不存在）；重写声明样本与两份 PROVENANCE；跑分类、桥接、快照与 core 声明用例。
2. **B2 五包种子**：同步前用 `gh release view v2026.12.14.3 --json assets` 只读核对本地 `release-manifest.json` 与新 ZIP 的 sha256 等于 Release 资产摘要、`kernelPin.tarballSha256` 等于切片 A 的 tarball；同步后补升级对账、激活绑定与对齐断言；跑种子、对账、绑定、对齐与读种子的 cases 宿主（逐条 `-t`）。
3. **B3 模块体积**：`bash scripts/assert-module-size.sh` 实测 → 改表 → 复跑。
4. **返回前一次**：上述测试文件、`bun typecheck`（ui-mac、ext、core、util、codepuppy-kernel 中本片触到的）、`bin/check --static`。

### 风险（切片 B）

- **本地 Release 副本与 GitHub 不一致**：同步前逐个比资产摘要；同步脚本再按 manifest 校验 ZIP、manifest 摘要与内核修订。
- **种子整体要求 KR 9**：种子 `kernelRevision` 随新包升到 9；本应用 `KERNEL_REVISION` 已是 9（切片 A），`[7/14]` 种子资源检查会在不一致时红。
- **种子里的 MCP 条目与第一方声明对不上**：运行期就不认作随包（没有连接前的声明工具、没有随包权威，免问与身份都不生效）；激活绑定用例覆盖。
- **技能正文点名被屏蔽或不存在的工具**：对齐测试按声明里的 59 个核对 `SKILL.md`；`references/*.md` 不在该测试的读取面，一次性核对其点名。
- **模块体积 ② 告警**：本分支触到的 5 个文件在 `origin/alpha` 上就已超 800 行，改表只消 ① 的告警；② 只能拆分或在票面写明，交编排器。

### 证明（切片 B）

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-01 升级后已安装且已开启 | ui-mac `bun test src/main/first-party-reconcile.test.ts -t "computer-use"` | integration | 种子不含该包时第二次启动 `installed` 为空、运行时快照仍判停用 |
| AC-01 连上前的声明工具（种子条目 → 第一方声明） | `bun test src/shared/plugin-mcp-config-app-paths.test.ts -t "every bundled"` | integration | 声明缺这一格时该条目绑定为 false |
| BR-07 屏蔽集合与不出网取可执行文件 | `bun test src/shared/computer-use-service.test.ts`；`office-mcp-tools-snapshot.test.ts` 读的声明样本不含 `install_ffmpeg` | integration | 回到 `act` 表时 `isComputerUseExposedTool("install_ffmpeg")` 为真、样本多一个工具 |
| AC-05 种子侧四层对齐（Tier 2） | `bun test src/main/websearch-prompt-tool-parity.test.ts` | integration | 技能正文点名不在声明里的工具即红；种子缺该技能时显式断言红 |
| 种子完整性 | `bun test src/main/first-party-seed.test.ts`；`bin/check --static` 的 `[7/14]` | integration + static | lock、种子 JSON 与 ZIP 任一不一致即红 |
| 打包验收（AC-01..AC-06） | 编排器 / owner 在打包产物上执行切片 A「证明」表的 Acceptance 行 | Acceptance | — |

### 偏离记录（切片 B）

2026-12-14 · B1（`9222ee542a`）：声明样本按计划由 `computerUseDeclaration()` 在重建的 `dist-cua-mcp/` 上重写（59 个）。`office-mcp-tools-snapshot.test.ts` 的两条构建产物用例（`CODEPUPPY_TEST_BUILD_OUTPUTS=1`）要求本机已构建 office-runtime 解释器，本工作树没有，未跑；默认用例通过。

2026-12-14 · B2（`f9d401040e`）：同步前核对通过 —— 本地 `release-manifest.json`（`196a31d0…`）与 `package.computer-use-1.0.0.zip`（`76585008…`）的 sha256 等于 Release 资产摘要，`kernelPin.tarballSha256` 等于切片 A 的 tarball。两条新判据各做一次已知坏：第二次启动仍喂旧 4 包种子 ⇒ 升级用例红；声明表去掉桌面操控一格 ⇒ 绑定为 false。只改声明格的键名不会红，因为第一方匹配按命令模板加受保护文件摘要，与格名无关。`references/*.md` 不在对齐测试的读取面，一次性核对：技能树里点名的 38 个桌面操控工具都在 59 个声明里，没有点名被屏蔽的工具。`affected-tests --list` 因内核与种子改动选中很宽的集合，按「不跑整包」只跑了读种子的直接消费者：`ext-install-planner`、`plugin-sources`、`document-generation`、`cloud-form-box`、`ext-curation-view`、`upload-consent-dialog`、`locale-regression`、`ext-ipc` 六个测试文件之外，再加 renderer / main 两张 cases 宿主表里读种子的五行（逐条 `-t`）。

2026-12-14 · B3（`b1b3df3bbb`）：改表后 ① 棘轮为 0 告警。② 仍点名 5 个文件，它们在 `origin/alpha` 上就已超 800 行，本分支各加几行：`plugin-package.ts` 854→870、`context-injection.ts` 1002→1009、`plugin.ts` 804→816、`index.ts` 1735→1758、`server.ts` 1667→1674。按该闸规则只能拆分或在票面写明，交编排器决定，本分支未拆。

2026-12-14 · 文档：`bin/check --static` 的 `[8/14]` 只查改过的 Markdown；`docs/architecture/modules.md` 在切片 A 里改过，其中一行仍链到 #2007 已删除的 `automation-engine.ts`（`origin/alpha` 上已断）。只把这一句改成现在的入口 `automation-scheduler.ts`（本机任务 FIFO 串行跑在主引擎上），同一行其余说法未动。

2026-12-14 · r3（Codex R1 审查修复，1 Blocker / 7 Major / 1 Minor）：
- **Blocker 冒名服务**：`packages/ext/src/policy/catalog.ts` 与 `packages/ext/src/hub-tools.ts`（新增 `namesBundledComputerUse`）—— 不带 `codepuppy-bundled` 权威、却叫 `codepuppy-computer-use` 的工具，判定时先把点名随包服务的规则（`mcp:codepuppy-computer-use:*` 身份规则与档位里以它为资源的条目）放到一边，按普通第三方 MCP 判，再把结论钉在尾部。判据改为把真实底座规则（`* allow`）一起交给 `catalogRules`：`packages/ui-mac/src/main/codepuppy-config-injection.test.ts`（三档 × 四个工具名：只读档询问、请求审批档询问 / 按服务开启后放行、全部批准档放行；真随包的 `get_window_state` 在只读与请求审批两档放行）与 `packages/ext/src/policy/register-policy.test.ts`（真引擎：只读档下冒名的 `get_window_state` 弹出一次询问、驳回后零执行）。已知坏：换回 HEAD 的 `catalog.ts`，前者只读档冒名得 `allow`，后者没有询问、直接执行。
- **Major 1 嵌套输出文件参数**：`packages/ui-mac/src/shared/computer-use-service.ts` 递归剥掉对象与数组里任何 `*_out_file` 键，`classifyComputerUseTools` 递归删掉嵌套 schema 的同名属性与 `required` 项；判据在 `packages/ui-mac/src/shared/computer-use-service.test.ts` 与 `packages/ui-mac/src/main/cua-daemon-host.test.ts`（`run_steps` 的 `observe` 与 `steps[].args` 两处都到不了驱动）。
- **Major 2/3/4 宿主**：`packages/ui-mac/src/main/cua-daemon-host.ts` —— 进入调用时记下代数，每个 `await`（退役、拉起、建代理、调用、缺权探测）之后复核「包仍启用且代数未变」，否则收尾并回 `package_disabled`；退役与拉起串行，晚到的旧代就绪被丢弃；直接调 `check_permissions` 报缺权时同样一次性注册 / 打开设置并标记换代；新增 `releaseSession`。`packages/ui-mac/src/main/plugin-session-lifecycle.ts` 在会话删除 / 归档时回调，`packages/ui-mac/src/main/server.ts` 接到宿主。判据：`cua-daemon-host.test.ts` 三条（已知坏：HEAD 宿主 13 过 3 红）与 `packages/ui-mac/src/main/hub-view.test.ts` 一条接线。观察：按本轮裁决逐字实现，调用已发给驱动、返回前包被关掉时回 `package_disabled`，该动作可能已执行，结果不再交给模型。
- **Major 5 拒绝码**：`packages/ui-mac/resources/cua-mcp/server.ts` 的 `withWireCode` 在 `structuredContent.code` / `refusal.code` 没出现在任何文字块时追加一行 `[code: …]`；判据 `packages/ui-mac/src/main/cua-mcp-server.test.ts`（`background_unavailable`、`permission_denied`；已在文字里的不重复）。core 把 `isError` 结果只拼文字块交给模型是上游行为，由 `packages/core/test/mcp.test.ts`「fails the call when MCP reports isError」钉住，未改。重建 `dist-cua-mcp/` 后重写声明样本 `packages/ui-mac/src/main/fixtures/office-mcp/tools.json` 与 `PROVENANCE.txt`：只有 `cua-mcp/server.js` 摘要变。
- **Major 6 缓存命中复核**：`packages/ui-mac/scripts/build-cua-runtime.ts` 戳记改为 JSON（归档钉住值 + 三个文件装入时的 sha256），命中时逐个比对磁盘字节，不符就从缓存归档重解；判据 `packages/ui-mac/src/main/build-cua-runtime.test.ts`（两平台：改一字节、改许可、旧文本戳记、换归档钉住值都不复用）。已知坏：去掉磁盘比对后两条红。本机已有构建目录的旧文本戳记会在下次构建时重解一次。
- **Major 7 Windows 打包阶段**：`packages/ui-mac/scripts/bundled-runtimes.ts` —— electron-builder 拷 extraResources 时就给 `.exe` 签名（早于 afterPack），所以 win32 的 afterPack 只核文件集合、PE 目标与零扩展，摘要留给 `finalizeCuaSignatures` 之后的 afterSign；mac 的 afterPack 照旧比摘要。判据 `packages/ui-mac/src/main/bundled-runtimes.manifest.test.ts`（win32：拷贝时签名 → afterPack 过 → 未封口的 afterSign 红 → 封口后过；mac：签名前 afterPack 过、改字节后红）。已知坏：换回 HEAD 的条件，win32 afterPack 报摘要不符。观察（读码，未实跑）：视频运行时（`checkVideoRuntime` 比 `runtime.json` 里含 `helpers/*.exe` 的摘要）与启动器（`checkLauncherBundle`）在 win32 afterPack 也比摘要，CI 签名的 Windows 包会遇到同一先后次序；它们早于 #2010，本轮未改，交编排器。
- **Minor 1 对齐扫描面**：`packages/ui-mac/src/main/websearch-prompt-tool-parity.test.ts` 读每个种子包 `skills/` 树下的全部 `.md`（含 `references/*.md`），第 1 层加入第一方声明里桌面操控工具的说明。扩面后点出 `package:office` 的 `WORKFLOW.md` 写的 `codepuppy_office.OfficeExcel`：它是 Office 脚本导入的 Python 类，与已豁免的 `from codepuppy_office import` 同一模块，按该写法加入 `NOT_TOOL_FORMS` 并在判官自检里钉住；调用式的 `codepuppy_office` 仍会被点名。上文「风险（切片 B）」里「`references/*.md` 不在该测试的读取面」从此不再成立。
- `scripts/module-size-ratchet.tsv`：`packages/ui-mac/src/main` 一行 68063 → 68158（+95：`cua-daemon-host.ts` +81、`plugin-session-lifecycle.ts` +13、`server.ts` +1）。

2026-12-14 · PR 门修复（8,524 条里 2 条红，均由本分支引起）：
- `packages/ext/src/plugin.ts`：`execute.before` 钩子里 `assertWebSearchToolAllowed` 回到第一句，`computerUse.beforeExecute` 排在它之后（`packages/ui-mac/src/main/websearch-copies.test.ts`「云侧最终闸是 ext 执行钩子的第一句」要求闸前只有注释）。两者互不依赖：前者只对搜网工具抛出，后者只处理桌面操控工具。
- 线上 `https://codepuppy.cn/catalog/v2/` 已发 `2026-12-14.2`（26 个包，新增随包 `package:computer-use`）。`bun scripts/sync-catalog-snapshot.mjs` 验签后重写离线快照 `packages/ui-mac/resources/catalog-v2/snapshot.json` 与 `packages/ui-mac/src/renderer/extensions/codepuppy-catalog.snapshot.json`；`packages/ui-mac/src/main/remote-catalog.test.ts` 的包数 25 → 26，非随包（加 office-mcp）的 22 不变 —— `package:computer-use` 是 `bundled`、定位符 `cua-mcp`。


2026-12-14 · PR 门第 2 批修复（合入 `origin/alpha` 之后首次跑到的两条）：
- `packages/ui-mac/src/main/keychain-boot-order.test.ts`：变异副本的锚点跟上 `index.ts` 现在的 electron 导入行（切片 A 为缺权引导加了 `systemPreferences`）。
- `packages/ui-mac/src/main/bootstrap-launch-parity.engine.cases.ts` 与 `packages/ui-mac/src/main/bootstrap-launch-parity.record.json`：按文件头已有的「产品改动另记出处」写法记下 `#2010`（impharaon/alpha-work:SPEC-computer-use BR-04，owner U-04「确认」），记录文件由生产启动实跑一次重写（临时写入行已删）。diff 只有新增、没有删改：只读档一条 `mcp:codepuppy-computer-use:*` deny，以及 19 个只读观察工具在各档的身份放行与 `tool-policy-default` 免问条目，没有别的动作。