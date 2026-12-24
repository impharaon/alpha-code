---
id: VERIFY-2026-12-23-t06-opencode-267-port
title: "T06：OpenCode 2.6.7 接管移植与受管嵌入实测"
kind: verification
status: active
summary: "在隔离分支把 Code Puppy 接管面移植到 OpenCode 2.6.7，并在 Node 22.22.3 与 Electron Node 24.15.0 实跑受管引擎；列出 ADR-037 / ADR-022 仍待 owner 决定的事项。"
owners: [owner]
last_reviewed: 2026-12-23
---

# T06：OpenCode 2.6.7 接管移植与受管嵌入实测

日期 2026-12-23，Refs impharaon/alpha-work#366。全部工作只在本地分支 `spike/t06-opencode-267-port`：没有推送，没有并入 `alpha`，生产引擎仍是 2.2.5。机器可读证据见 [t06-evidence.json](t06-evidence.json)。

| 输入 | 值 |
| --- | --- |
| 基线 | `6901d04a065630197b3fbd5612fdaffb2a9570f6`（= `origin/alpha`） |
| 目标上游 | OpenCode v2.6.7 `adc701182843aa571988547015c31c3117d3b82f` |
| 原上游父 | `33f94fce967367888bd3108682b22d557c119102`，引擎 2.2.5 |
| 实测引擎 | `packages/ui-mac/dist-engine/engine.mjs`，sha256 `b52b065a844f…`，由 `123fa68432` 的源码构建；其后的提交只改登记表与文档 |

## 结论

**移植可用，但还不能并入 `alpha`。**

- 2.6.7 引擎连同 `@codepuppy/ext` 在产品实际使用的 Electron 42.3.3（Node 24.15.0）上 26 项全过。
- 同一份引擎在 Node 22.22.3 上 24/26：2.6.7 需要 Node 24 以上。
- Rust `codepuppy-desktop` 的受管引擎握手通过，桌面侧一行未改。它连的是本树从源码起的引擎，不是打包后的 `engine.mjs`。
- 91 条 Code Puppy 权威登记全部守住（判据 `packages/ext/src/policy/authority-registry.test.ts`，5 过 0 败）。
- north-star 守卫与 `bin/check --static` 为红。原因是这次移植没有合并提交，见「红项」。
- 切换仍需 owner 按 ADR-037#switch 单独授权，见「仍被挡住的事」。

## 实测

探针只起一次沙箱，再用两个 Node 分别驱动构建好的引擎。

```bash
(cd packages/ui-mac && bun scripts/build-engine.ts) && (cd packages/ext && bun scripts/build.ts)
bun docs/verification/2026-12-23-t06-opencode-267-port/probe/run.ts out.json
```

| 观察 | Electron Node 24.15.0 | Node 22.22.3 |
| --- | --- | --- |
| 通过 | 26 / 26 | 24 / 26 |
| `/api/info` 版本 | 2.6.7 | 2.6.7 |
| 起监听用时 | 978 ms | 2117 ms |
| 插件 | 59 个，全部 active，含 `codepuppy.ext` | 同左 |
| 口令：无 / 错 / 对 | 401 / 401 / 200 | 同左 |
| 已允许项目的 `.codepuppy` 连接器（ADR-049） | 启动并连上 | 同左 |
| 未允许项目的同一连接器（ADR-049） | 不列出，也不启动 | 同左 |
| 项目自带的 `opencode.json` | 不读 | 不读 |
| 写文件：允许一次 / 拒绝 | 写入 / 不写入，调用以错误结束 | 同左 |
| shell 与终端 | 都在执行围栏内（ADR-051） | 同左 |
| 在非登记位置引用平台密钥（I-20） | 读到空值 | 同左 |
| 上游自动化接口（`automations: false`） | 403 | 403 |
| 审批未答时关引擎 | 退出码 0，约 2 秒，无残留进程 | 同左 |
| 重启后被打断的调用 | 不会自己执行 | 同左 |
| AI SDK 适配器的一轮对话 | 正常 | **失败** |
| 经 Code Mode 调连接器 | 正常 | **失败** |

Rust 握手：在 `codepuppy-desktop` 下运行 `CODEPUPPY_TEST_FULL_ENGINE=1 cargo test --offline --locked -p codepuppy-engine the_engine_of_this_repository -- --nocapture`，1 过 0 败，2.42 秒。

### Node 22 与 24 的差别（P0-01）

1. **Code Mode 的程序全部失败**：`Cannot read properties of undefined (reading 'BYTES_PER_ELEMENT')`。`packages/codemode/package.json:32` 依赖 `psychoscript 0.20.0`，它声明 Node ≥ 24 并使用 `Float16Array`。2.2.5 在 Node 22 上正常。
2. **经 AI SDK 适配器的对话全部失败**：`Promise.try is not a function`，见 `packages/core/src/aisdk.ts:290`、`:291`。`packages/core/src/mcp/socket-client.ts:64` 也用它，2.2.5 时就有。
3. 只有 Node 22 打印 SQLite 实验性提示。两边 SQLite 都是 3.51.3。

没有为 Node 22 打补丁。产品宿主是 Electron 的 Node 24，不受影响；凡是用系统 Node 22 起引擎的开发或 CI 路径，切换前要先升级。

## 接管清点

接管清单 62 条（移植前 64）：`environment/environment.ts` 随上游改到 `environment/index.ts`；`core/test/mcp.test.ts` 与 `mcp-oauth.test.ts` 被上游删除，Code Puppy 的用例移到 `packages/core/test/codepuppy-mcp-client.test.ts` 与 `codepuppy-mcp-oauth.test.ts`。完整清单在 [`scripts/north-star-guard.sh`](../../../scripts/north-star-guard.sh) 的 `UPSTREAM_EXCLUDES`。

`bash docs/verification/2026-12-23-t06-opencode-267-port/probe/takeover-diff.sh` 用守卫自己的规则对照 2.6.7：62 条接管、117 个自有文件，**没有未登记的上游文件被改或删**。脚本仍退出 1，因为有 14 个新增的测试样本没带自有标记；它们早已在 `origin/alpha` 上。

### 移植中修掉的真实缺陷

这些都是照搬 2.6.7 会让用户碰到的退步，已在 Code Puppy 一侧修好并有用例守住：

| 现象 | 修法 |
| --- | --- |
| 首次下载较慢的连接器：可等时间从约 60 秒缩到约 35 秒 | `packages/core/src/mcp/client.ts:772` 把缩短的探测时间还给握手 |
| 引擎刚起或项目刚重载时，工具策略、文档预览、扩展状态、助手与技能读到空或失败（上游 `bcaf561d94` 起服务端不再等插件） | 调用方等待：`packages/ui-mac/src/shared/engine-plugins-loaded.ts` |
| 被扩展包钩子拦下的技能改动，再也不会重新询问 | `packages/core/src/config/codepuppy-plugin-config-change.ts:11` |
| Code Mode 子调用编号对不上，审批卡住或拒绝丢失 | `packages/core/src/tool.ts:480` 起 |
| 模型超时丢失原因；非登录类服务的 401 误报需要登录；旧协议握手丢掉 MCP Apps 声明；会话不存在的错误改名后识别不到；`patch` 后没有语言诊断；扩展包子任务的轮数上限提示丢失；`provider/model#variant` 不识别 | 见分支提交 |

ADR-051 的引擎直接读写点普查（`scripts/execution-file-sites.tsv`）新登记 56 处、删去 16 处搬走的。新增的都是引擎固定位置、只读元数据，或已在文件工作进程之后；没有发现由模型给路径而绕过围栏的。

## ADR-037 能力清点

| 轴 | 2.6.7 的答案 | 依据 |
| --- | --- | --- |
| 凭证面 | 有。内存凭据表照常供给；131 个供应商入口在缺凭据时零放行；续期热应用、401/403/503 各自具名 | `packages/ai/src/route/auth.ts:83`、`packages/core/src/mcp/client.ts:893`；探针 I-20 项；`stored-credentials`、`token-hot-apply`、`platform-credential-error` 用例 |
| 工具运行时 | 有。MCP、Code Mode、shell、终端都实跑；Node 22 不可用 | `packages/core/src/mcp/index.ts:562`、`packages/core/src/tool.ts:480` |
| 插件钩子挂载点 | 有。旧钩子都在；新增的 3 个已归类 | `packages/ext/src/context-injection.ts:942` 起；`plugin-host` 144 过 0 败 |
| 事件 / 投影面 | 有。旧事件一个不少；新增 `experimental.job.updated`、`project.updated`、`session.step.first-token` | `packages/ui-mac/src/renderer/services/engine-events.ts:356` |
| 持久化面 | **缺项。** 新库可用，重开会话历史完整。2.6.7 多 20 个数据库迁移（59 → 79），**没有拿 2.2.5 用过的真实数据库验证升级**，也没有验证升级后能否退回 2.2.5 | `packages/core/src/database/migration/` |
| 审批 / 权限面 | 有。四档权限、会话内允许、审批超时、拒绝都实跑 | `packages/core/src/permission.ts:254`、`:285`、`:429`；`composer-tier-matrix`、`permission-ask-timeout` 用例 |

按 ADR-037 决策 3，持久化一格目前算缺项，补齐前不能切换。决策 4 要求的「从用户入口驱动、改回去必须转红」的专用行为闸，本次也没有做。

## ADR-022 自动化

- 注入 `automations: false`（`packages/ui-mac/src/main/codepuppy-config-injection.ts:259`），并移除 `opencode.tool.automation`。
- 2.6.7 启动时仍会拉起 `Automation.Service.run`（`packages/server/src/process.ts:205`）；接口实测 403，模型也看不到自动化工具。
- 本地定时任务仍只由桌面调度；重启后被打断的调用不会自己执行。

## 仍被挡住的事

以下都需要 owner 明确授权，本次没有取得，也没有代为决定：

1. **ADR-037#switch**：把 2.6.7 并入 `origin/alpha` 需要独立 Issue、独立 PR 和独立 ADR，并先补齐持久化一格与行为闸。
2. **ADR-022#schedule**：确认切换后引擎自带的自动化继续关闭、定时只归桌面。
3. **ADR-048#sovereignty**：2.6.7 新增能力默认被挡在外面，逐项等 owner 决定。名单见 `packages/ui-mac/src/main/codepuppy-config-injection.ts:141` 的 `HELD_UPSTREAM_PLUGINS`（16 项）。
   - 其中跨会话工具有安全问题：`packages/core/src/tool/plugin/cross-session.ts:131` 的 `session.prompt` 没有权限检查，可以借别的会话的权限档执行，绕过 ADR-051。建议保持关闭。
   - 另有 MCP 连接共享、MCP Apps 与事件、连接器自带技能、项目覆盖配置、机器配对、身份标识等实验开关，均为关。
   - `full_codemode` 必须保持关：它的持久路径仍用子调用编号，会让审批对不上。
4. **正式合并**：本分支按文件树移植，没有 2.6.7 的祖先关系（合并命令不在本次授权内）。真正合入要走受审的上游合并。

## 红项

| 检查 | 结果 | 原因与等价核对 |
| --- | --- | --- |
| `bash scripts/north-star-guard.sh` | 退出 1 | 没有合并提交，守卫把整棵 2.6.7 当成本地改动。等价核对见 `takeover-diff.sh` |
| `bin/check --static` | 退出 1，12 步中 4 步红 | 第 1、3、8 步同因：上游父仍被认作 2.2.5。第 3 步扫上游二进制，535 秒未完，由执行方手动停掉。普查步是真缺口，已修并复跑通过 |
| 第 3 步，上游父改为 2.6.7 | 退出 0，0.6 秒 | 4751 个文件无 NUL |
| 第 8 步，只看与 2.6.7 不同的文档 | 退出 0 | 70 条坏链接全在 OpenCode 自己的文档里 |
| `python3 scripts/adr.py --check` | 退出 0 | 60 条 ADR，51 条有效条款 |
| `bun scripts/native-architecture/check.ts` | 退出 0 | |

没有放宽任何一条检查。

上游自带的用例里有一批按 Code Puppy 的既定决定就该红：项目级保存的审批与会话行放行不生效（I-05、I-13）、不加载远程配置（I-13 L3）、会话所选模型优先于命令（#1560）。其中 `permission.test.ts`、`tool-shell.test.ts` 与 `permission-saved.test.ts` 的已逐条钉在 `packages/ext/src/policy/session-grant-upstream-reds.cases.ts`；`environments`、`session-permission-decline`、`command`、`command-subagent` 里的没有钉。

`affected-tests --list` 判为「全部测试」，因此改按依赖关系逐个点名相关文件。各组结果见证据文件；没有跑整包测试，也没有跑 PR 门。

## 其他要知道的变化

- **子任务总在后台跑**，扩展包里的 `background: false` 不再起作用；子任务默认可再派一层（深度 1 → 2）。
- 扩展包子任务的轮数上限提示改放在主会话的系统内容里，只存内存，重启即失。
- 解析不了的 shell 命令现在会询问，以前直接失败。
- 引擎升级后，已登记过的 OAuth 客户端下次登录会重新登记一次。
- 写文件被拒后模型会多跑两轮。这是扩展侧的旧问题，2.2.5 相同：`packages/ext/src/secret-mask.ts:191` 起。未在本次修改。
- 模型底表要写成 `export const bundled = "{}"`（`packages/ui-mac/scripts/build-engine.ts:61`）；任务书里的字面量 `{}` 会让引擎起不来。
- 引擎包里带着 `@anthropic-ai/claude-agent-sdk` 和第二份 ripgrep。插件运行时已移除，体积未处理。
- 上游 OpenCode / Report 技能文本改动较大，Code Puppy 据其整理的技能可能要重新核对。
- Rust 桌面读助手、模型等列表时，2.6.7 冷启动会先答空列表。握手测试没有覆盖这一点，切换前要核对。
- ADR-047、ADR-051 正文仍写旧路径 `environment/environment.ts`，作为历史没有改写。
