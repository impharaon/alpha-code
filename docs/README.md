# alpha-code documents

<!-- documentation-contract: v4 -->

Active work is owned only by [alpha-code Issues](https://github.com/impharaon/alpha-code/issues)
and [Alpha Delivery](https://github.com/users/impharaon/projects/2). Current
runtime behavior comes from code, tests, schemas, packaged resources, and
accepted contracts. Follow the [Code Puppy Documentation Contract](https://github.com/impharaon/alpha-work/blob/main/governance/documentation-standard.md).

| 目录 | 放什么 | 从哪里读起 |
| --- | --- | --- |
| [`architecture/`](architecture/) | 系统形状、模块边界、约束与已知偏离，以及按日期保存的勘破记录 | [总览](architecture/overview.md) · [模块地图](architecture/modules.md) · [约束](architecture/constraints.md) · [上游集成](architecture/upstream-integration.md) · [质量门与环境](architecture/quality-gate-environments.md) |
| [`decisions/`](decisions/) | 本仓文档化的 ADR；运行期加载的 ADR 在受保护的 `.claude/rules/adrs/` | [ADR-040](decisions/ADR-040-host-code-amendment.md) |
| [`contracts/`](contracts/) | 其他系统或仓依赖的接口、记录与发版信任 | 见下方索引 contracts 节 |
| [`runbooks/`](runbooks/) | 构建、分发、门、卸载、恢复等操作步骤 | [门与排查](runbooks/ci.md) · [分发](runbooks/distribution.md) |
| [`design/`](design/) | 界面与视觉设计稿、设计系统，以及早期放在这里的方案基线 | [设计稿模型](design/README.md) · [页面地图](design/PAGE-MAP.md) |
| [`specs/`](specs/) | 每个功能一份 `spec.md` / `design.md` / `plan.md` | 见下方索引 specs 节 |
| [`audits/`](audits/) | 按时间点的审计与截图，不可变 | [audits/README.md](audits/README.md) |
| [`verification/`](verification/) | 验收取证记录，不可变 | 见下方索引 verification 节 |
| [`retrospectives/`](retrospectives/) | 复盘与教训 | 见下方索引 |
| [`archive/`](archive/) | 已退役开发文档的唯一台账 | [DEPRECATED.md](archive/DEPRECATED.md) |
| 根目录 | 用户可见的已发布变更 | [CHANGELOG.md](../CHANGELOG.md) |

Runtime-loaded decisions remain in the protected `.claude/rules/adrs/`
namespace. They are rule/decision assets and are not copied into docs. The old
backlog, requirements, plans, Sprints, process handbook, and implementation
plans were removed after their valid conclusions and delivery identities were
promoted. Do not recreate role aliases, `latest`, `done`, or local work-state
trackers.

Within `architecture/`, `overview.md` and `upstream-integration.md` are current
authority. `understanding.md`, `extension-seams.md`, and the diagram corpus are
protected point-in-time cartography/knowledge assets; use them for provenance,
not for current package versions, synchronization rules, or implementation
status.

## 文档索引

意图统一在 [Alpha intents](https://github.com/impharaon/alpha-work/blob/a4b8beeac0196f02780a8c26364529b07e313acb/docs/intents/README.md)；本仓能力规格见 [specs/](specs/)。规格保留已交付事实和验收边界；当前开发状态仍看 Issues / Project。

<!-- docs-index:start -->

<!-- 由 docs_index.py 从各文件 frontmatter 生成,不要手改;改文件的 summary 后重跑 --write。 -->

### architecture

| id | 文件 | 做什么 | 状态 |
| --- | --- | --- | --- |
| `ARCH-alpha-code-2026-08-10-catalog-readiness-signals` | [architecture/2026-08-10-catalog-readiness-signals.md](architecture/2026-08-10-catalog-readiness-signals.md) | 目录目录就绪有哪些信号（勘破） | active |
| `ARCH-alpha-code-2026-08-10-packaged-first-launch-catalog-cost` | [architecture/2026-08-10-packaged-first-launch-catalog-cost.md](architecture/2026-08-10-packaged-first-launch-catalog-cost.md) | 打包首启 sidecar-ready 之后的目录就绪成本（归因） | active |
| `ARCH-alpha-code-2026-08-23-codex-harness-comparison` | [architecture/2026-08-23-codex-harness-comparison.md](architecture/2026-08-23-codex-harness-comparison.md) | openai/codex 与本仓 harness 的对照(哪些机制值得吸收,哪些结构上不能换) | active |
| `ARCH-alpha-code-2026-08-23-network-timeout-recon` | [architecture/2026-08-23-network-timeout-recon.md](architecture/2026-08-23-network-timeout-recon.md) | 两处网络等待形态到底会挂多久（勘破） | active |
| `ARCH-shell-sandbox-evidence-pointer` | [architecture/2026-08-23-shell-sandbox-seam.md](architecture/2026-08-23-shell-sandbox-seam.md) | 为不可变验收记录保留旧路径，指向归档原件与现役整进程围栏。 | active |
| `ARCH-alpha-code-2026-08-25-network-egress-seam` | [architecture/2026-08-25-network-egress-seam.md](architecture/2026-08-25-network-egress-seam.md) | 本机出网要在哪一层拦住(勘破) | active |
| `ARCH-alpha-code-2026-09-03-electron-pdf-viewer-session` | [architecture/2026-09-03-electron-pdf-viewer-session.md](architecture/2026-09-03-electron-pdf-viewer-session.md) | Chromium 内置 PDF viewer 在 Electron 隔离 session 里的真实行为 | active |
| `ARCH-alpha-code-2026-09-03-office-layout-isolation` | [architecture/2026-09-03-office-layout-isolation.md](architecture/2026-09-03-office-layout-isolation.md) | Office 版式渲染:在既有隔离载体里跑第三方渲染库 | active |
| `ARCH-alpha-code-2026-09-06-external-skills-inheritance-decision` | [architecture/2026-09-06-external-skills-inheritance-decision.md](architecture/2026-09-06-external-skills-inheritance-decision.md) | 外部技能目录(~/.claude/skills 等)维持关闭 —— 勘破与裁决 | active |
| `ARCH-alpha-code-2026-09-06-model-variant-reachability` | [architecture/2026-09-06-model-variant-reachability.md](architecture/2026-09-06-model-variant-reachability.md) | 推理档位(`variant`)的可达面:谁能设、设错了会不会被告知 | active |
| `ARCH-alpha-code-2026-09-08-context-injection-registry` | [architecture/2026-09-08-context-injection-registry.md](architecture/2026-09-08-context-injection-registry.md) | Code Puppy 注入模型上下文的登记簿与咽喉(REQ-157) | active |
| `ARCH-alpha-code-2026-09-08-derived-process-spawn-paths` | [architecture/2026-09-08-derived-process-spawn-paths.md](architecture/2026-09-08-derived-process-spawn-paths.md) | 引擎到底从哪些地方派生出会落盘的进程(勘破) | active |
| `ARCH-alpha-code-2026-09-08-managed-policy-and-hook-abort-decision` | [architecture/2026-09-08-managed-policy-and-hook-abort-decision.md](architecture/2026-09-08-managed-policy-and-hook-abort-decision.md) | 托管层与「失败即中止」—— 两样都已经在跑,缺的是租户身份;托管 hook 暂不做 | active |
| `ARCH-alpha-code-2026-09-08-permission-prompt-classification-seam` | [architecture/2026-09-08-permission-prompt-classification-seam.md](architecture/2026-09-08-permission-prompt-classification-seam.md) | 风险分类挂在哪个接缝上(勘破)—— 真正弹到用户面前的那一问,不是执行咽喉发起的那一问 | active |
| `ARCH-alpha-code-2026-09-09-multi-workspace-fence-decision` | [architecture/2026-09-09-multi-workspace-fence-decision.md](architecture/2026-09-09-multi-workspace-fence-decision.md) | REQ-159 U2 裁决:一个被围栏的引擎怎么服务多个工作区 | active |
| `ARCH-alpha-code-2026-09-09-req159-process-fence` | [architecture/2026-09-09-req159-process-fence.md](architecture/2026-09-09-req159-process-fence.md) | 引擎进程围栏:sidecar 自打 seatbelt 的落地形状(REQ-159) | active |
| `ARCH-alpha-code-2026-09-09-req159-u1-native-addon-signed-load` | [architecture/2026-09-09-req159-u1-native-addon-signed-load.md](architecture/2026-09-09-req159-u1-native-addon-signed-load.md) | REQ-159 U1 决定书:自己写的原生模块在签名后的正式包里加载得了 | accepted |
| `ARCH-alpha-code-2026-09-10-network-egress-on-process-fence` | [architecture/2026-09-10-network-egress-on-process-fence.md](architecture/2026-09-10-network-egress-on-process-fence.md) | 网络轴在整进程围栏上重勘破:老裁决的那两行会让引擎起不来 | active |
| `ARCH-alpha-code-2026-09-17-memory-injection-seam` | [architecture/2026-09-17-memory-injection-seam.md](architecture/2026-09-17-memory-injection-seam.md) | 长期记忆怎样进入对话:v1 引擎上的注入接缝勘破(alpha-code#427) | active |
| `ARCH-alpha-code-2026-09-17-tool-policy-transport-seam` | [architecture/2026-09-17-tool-policy-transport-seam.md](architecture/2026-09-17-tool-policy-transport-seam.md) | 引擎 tool policy 面走出引擎进程的接缝(REQ-131 / | active |
| `ARCH-alpha-code-2026-09-23-bun-electron-mock-link-abort` | [architecture/2026-09-23-bun-electron-mock-link-abort.md](architecture/2026-09-23-bun-electron-mock-link-abort.md) | 整份测试文件在链接期夭折 —— bun 的 electron mock 与「没有名字的失败」(`#1423`) | active |
| `ARCH-alpha-code-2026-09-23-native-tool-gate-inventory` | [architecture/2026-09-23-native-tool-gate-inventory.md](architecture/2026-09-23-native-tool-gate-inventory.md) | 引擎原生工具的全表:每一个今天在出货桌面端里能不能用,被哪一道挡住(`#1414`) | active |
| `ARCH-alpha-code-2026-09-23-runtime-permission-tiers` | [architecture/2026-09-23-runtime-permission-tiers.md](architecture/2026-09-23-runtime-permission-tiers.md) | 运行权限档位的地面真相(`alpha-code#1413` 勘破) | active |
| `ARCH-alpha-code-2026-09-23-web-tools-account-routing-recon` | [architecture/2026-09-23-web-tools-account-routing-recon.md](architecture/2026-09-23-web-tools-account-routing-recon.md) | 本地腿与云腿、按账户选路:今天的地面真相(`#1414` 只读勘破) | active |
| `ARCH-alpha-code-2026-09-23-webfetch-egress-decision-chain` | [architecture/2026-09-23-webfetch-egress-decision-chain.md](architecture/2026-09-23-webfetch-egress-decision-chain.md) | 一次网页抓取到底经过哪几道判定,在哪一道被拒(`#1412`) | active |
| `ARCH-alpha-code-2026-09-24-cloud-vision-client-seam` | [architecture/2026-09-24-cloud-vision-client-seam.md](architecture/2026-09-24-cloud-vision-client-seam.md) | 云端识图的客户端半场:凭据从哪来、图走哪条钩子、看不了图的模型怎么被喂(REQ-228 `#1419`) | active |
| `ARCH-alpha-code-2026-09-24-exa-mcp-failure-signal-recon` | [architecture/2026-09-24-exa-mcp-failure-signal-recon.md](architecture/2026-09-24-exa-mcp-failure-signal-recon.md) | Exa MCP 的失败信号 —— 实读(2026-09-24) | active |
| `ARCH-alpha-code-2026-09-27-exa-entry-shape-fail-open-recon` | [architecture/2026-09-27-exa-entry-shape-fail-open-recon.md](architecture/2026-09-27-exa-entry-shape-fail-open-recon.md) | Exa 条目形状 × fail-open —— 认得出才说一句,认不出一律放行(2026-09-27) | active |
| `⚠️ 缺 id` | [architecture/2026-11-09-1662-l1-engine-host-spike.md](architecture/2026-11-09-1662-l1-engine-host-spike.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [architecture/2026-11-09-1662-permission-reply-measurements.md](architecture/2026-11-09-1662-permission-reply-measurements.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [architecture/2026-11-12-1662-takeover-candidates.md](architecture/2026-11-12-1662-takeover-candidates.md) | ⚠️ 缺 summary | ? |
| `ARCH-codepuppy-2026-11-13-project-config-command-surface` | [architecture/2026-11-13-project-config-command-surface.md](architecture/2026-11-13-project-config-command-surface.md) | 陌生仓库的 opencode.json / .opencode/ 在 Code Puppy 里能让哪些命令执行、在什么时点:本地 MCP 一打开就跑;formatter、shell、斜杠命令插值在模型写文件 / 跑 shell / 用户敲命令时跑项目选的程序;模型级 package 在第一轮把项目里的 JS 装进引擎进程;都在围栏内,但围栏放行写 codepuppy.jsonc 与 ~/.opencode。逐键现有门、修复位置与回归用例 | active |
| `ARCH-codepuppy-2026-11-13-project-extension-trust-record` | [architecture/2026-11-13-project-extension-trust-record.md](architecture/2026-11-13-project-extension-trust-record.md) | 项目插件、项目 MCP 与项目 agent 的控制字段只在用户于确认框里同意后加载;记录在 Code Puppy 的状态目录,按规范目录 + inode 认项目,项目目录里的文件不算 | active |
| `ARCH-alpha-code-claude-plugin-corpus-component-scale` | [architecture/claude-plugin-corpus-component-scale.md](architecture/claude-plugin-corpus-component-scale.md) | 真实 Claude 插件语料的组件规模(勘破) | active |
| `ARCH-alpha-code-codepuppy-connection-lifetime` | [architecture/codepuppy-connection-lifetime.md](architecture/codepuppy-connection-lifetime.md) | Code Puppy Connection record lifetime | active |
| `ARCH-alpha-code-constraints` | [architecture/constraints.md](architecture/constraints.md) | Architecture constraints and known deviations | active |
| `ARCH-alpha-code-engine-command-and-event-surface` | [architecture/engine-command-and-event-surface.md](architecture/engine-command-and-event-surface.md) | 引擎的 command 与事件面（勘破） | active |
| `ARCH-alpha-code-extension-seams` | [architecture/extension-seams.md](architecture/extension-seams.md) | opencode 扩展接缝操作手册 | active |
| `ARCH-alpha-code-frontend-surfaces` | [architecture/frontend-surfaces.md](architecture/frontend-surfaces.md) | Frontend surface composition | active |
| `ARCH-alpha-code-host-extension-package-contract-boundary` | [architecture/host-extension-package-contract-boundary.md](architecture/host-extension-package-contract-boundary.md) | Host extension package contract boundary | superseded |
| `ARCH-modules` | [architecture/modules.md](architecture/modules.md) | 标明桌面宿主、引擎、共享契约和上游工作区包的边界。 | active |
| `ARCH-alpha-code-overview` | [architecture/overview.md](architecture/overview.md) | Code Puppy architecture overview | active |
| `ARCH-alpha-code-package-mcp-oauth-boundary` | [architecture/package-mcp-oauth-boundary.md](architecture/package-mcp-oauth-boundary.md) | Package MCP OAuth ownership boundary | active |
| `ARCH-alpha-code-quality-gate-environments` | [architecture/quality-gate-environments.md](architecture/quality-gate-environments.md) | 质量门 × 运行环境 —— 每道门在每个环境里的真实状态 | active |
| `ARCH-alpha-code-understanding` | [architecture/understanding.md](architecture/understanding.md) | 理解 opencode(为 alpha-code 制图) | active |
| `ARCH-alpha-code-upstream-integration` | [architecture/upstream-integration.md](architecture/upstream-integration.md) | Code Puppy upstream integration | active |

### audits

| id | 文件 | 做什么 | 状态 |
| --- | --- | --- | --- |
| `⚠️ 缺 id` | [audits/2026-06-28-timeline-overhaul.md](audits/2026-06-28-timeline-overhaul.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-02-register-verification.md](audits/2026-07-02-register-verification.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-02-startup-perf-audit.md](audits/2026-07-02-startup-perf-audit.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-03-b3-cloud-loop.md](audits/2026-07-03-b3-cloud-loop.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-03-frontend-reskin-regression.md](audits/2026-07-03-frontend-reskin-regression.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-03-realmachine-verify.md](audits/2026-07-03-realmachine-verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-03-req002-proxy-e2e.md](audits/2026-07-03-req002-proxy-e2e.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-03-req003-sse-robustness.md](audits/2026-07-03-req003-sse-robustness.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-03-req004-alpha-bridge-spike.md](audits/2026-07-03-req004-alpha-bridge-spike.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-04-c14-coupling-convergence.md](audits/2026-07-04-c14-coupling-convergence.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-04-s11-ship-visual-verify.md](audits/2026-07-04-s11-ship-visual-verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-04-s12-ext-hub-m1-verify.md](audits/2026-07-04-s12-ext-hub-m1-verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-04-s13-acceptance.md](audits/2026-07-04-s13-acceptance.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-04-s13-t1t2-visual-verify/verify.md](audits/2026-07-04-s13-t1t2-visual-verify/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-04-s13-t3-visual-verify/verify.md](audits/2026-07-04-s13-t3-visual-verify/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-04-s13-t4-t5-visual-verify/verify.md](audits/2026-07-04-s13-t4-t5-visual-verify/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-04-s13-t6-visual-verify/verify.md](audits/2026-07-04-s13-t6-visual-verify/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-04-s13-t7-t9-visual-verify/verify.md](audits/2026-07-04-s13-t7-t9-visual-verify/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-04-silent-failure-rescan.md](audits/2026-07-04-silent-failure-rescan.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-05-req016-realmachine-batch/verify.md](audits/2026-07-05-req016-realmachine-batch/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-05-s17-t4-c28/verify.md](audits/2026-07-05-s17-t4-c28/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-05-s18-t1-req038/verify.md](audits/2026-07-05-s18-t1-req038/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-05-s18-t10-req032/verify.md](audits/2026-07-05-s18-t10-req032/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-05-s18-t2-req036/verify.md](audits/2026-07-05-s18-t2-req036/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-05-s18-t3-req037/verify.md](audits/2026-07-05-s18-t3-req037/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-05-s18-t7-req028/verify.md](audits/2026-07-05-s18-t7-req028/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-06-realmachine-vnext3/req024-run-report.md](audits/2026-07-06-realmachine-vnext3/req024-run-report.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-06-realmachine-vnext3/verify.md](audits/2026-07-06-realmachine-vnext3/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-06-s20-realmachine-vnext/verify.md](audits/2026-07-06-s20-realmachine-vnext/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-06-s21-realmachine-vnext2-challenge.md](audits/2026-07-06-s21-realmachine-vnext2-challenge.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-06-s21-realmachine-vnext2/verify.md](audits/2026-07-06-s21-realmachine-vnext2/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-07-b21-byok-realkey/verify.md](audits/2026-07-07-b21-byok-realkey/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-07-inperson-batch/verify.md](audits/2026-07-07-inperson-batch/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-07-req053-home-instance-loop.md](audits/2026-07-07-req053-home-instance-loop.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-07-req055-dev-verify/verify.md](audits/2026-07-07-req055-dev-verify/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-07-req059-060-t0-spike/verify.md](audits/2026-07-07-req059-060-t0-spike/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-07-req059-t1t3-realmachine/verify.md](audits/2026-07-07-req059-t1t3-realmachine/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-07-req060-confighook-spike/verify.md](audits/2026-07-07-req060-confighook-spike/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-07-req060-fanout-realmachine/verify.md](audits/2026-07-07-req060-fanout-realmachine/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-07-s29-verify/verify.md](audits/2026-07-07-s29-verify/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-08-g6-realmachine-batch/verify.md](audits/2026-07-08-g6-realmachine-batch/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-08-s30-req060-realmachine/verify.md](audits/2026-07-08-s30-req060-realmachine/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-08-shipped-verify-batch/verify.md](audits/2026-07-08-shipped-verify-batch/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-09-s33-realmachine/verify.md](audits/2026-07-09-s33-realmachine/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-09-s34-realmachine/verify.md](audits/2026-07-09-s34-realmachine/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-09-s37-req078/verify.md](audits/2026-07-09-s37-req078/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-09-s38-supply-baseline/verify.md](audits/2026-07-09-s38-supply-baseline/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-09-windows-portability-audit.md](audits/2026-07-09-windows-portability-audit.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-10-s39-req083/verify.md](audits/2026-07-10-s39-req083/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-12-req005-legacy-baseline.md](audits/2026-07-12-req005-legacy-baseline.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-12-req087-legacy-session-adapter.md](audits/2026-07-12-req087-legacy-session-adapter.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-13-s48-req088-t2-session-workspace.md](audits/2026-07-13-s48-req088-t2-session-workspace.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-13-s48-req088-t3t4-live-adapter-comparison.md](audits/2026-07-13-s48-req088-t3t4-live-adapter-comparison.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-13-s48-req088-t6-takeover-coexistence.md](audits/2026-07-13-s48-req088-t6-takeover-coexistence.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-13-s49-req102a-cas-seed-gc.md](audits/2026-07-13-s49-req102a-cas-seed-gc.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-13-s50-req103-slice1-ownership-datamodel.md](audits/2026-07-13-s50-req103-slice1-ownership-datamodel.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-13-s50-req103-slice2a-governance-ipc-ac3-ac4.md](audits/2026-07-13-s50-req103-slice2a-governance-ipc-ac3-ac4.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-14-s50-rename-acceptance-o4-phantom-ledger.md](audits/2026-07-14-s50-rename-acceptance-o4-phantom-ledger.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [audits/2026-07-18-req395-engine-config-load.md](audits/2026-07-18-req395-engine-config-load.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [audits/2026-07-21-north-star-guard-upstream-delta.md](audits/2026-07-21-north-star-guard-upstream-delta.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [audits/2026-07-28-652-engine-generation-split-incident.md](audits/2026-07-28-652-engine-generation-split-incident.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [audits/2026-08-05-claude-plugin-agent-frontmatter-distribution.md](audits/2026-08-05-claude-plugin-agent-frontmatter-distribution.md) | ⚠️ 缺 summary | ? |

### contracts

| id | 文件 | 做什么 | 状态 |
| --- | --- | --- | --- |
| `CONTRACT-alpha-code-artifact-office-open-gate` | [contracts/artifact-office-open-gate.md](contracts/artifact-office-open-gate.md) | Artifact Office external-open gate | active |
| `CONTRACT-alpha-code-byok-availability` | [contracts/byok-availability.md](contracts/byok-availability.md) | BYOK selectability and executability (two predicates) | active |
| `CONTRACT-alpha-code-catalog-channel-consumption` | [contracts/catalog-channel-consumption.md](contracts/catalog-channel-consumption.md) | Catalog channel consumption (A-side routing & fallback) | active |
| `CONTRACT-alpha-code-desktop-release-manifest` | [contracts/desktop-release-manifest.md](contracts/desktop-release-manifest.md) | Desktop release manifest v1 (signed, machine-consumable) | active |
| `CONTRACT-alpha-code-engine-config-channels` | [contracts/engine-config-channels.md](contracts/engine-config-channels.md) | Engine config channels (v1/v2 dual-generation contract) | active |
| `CONTRACT-alpha-code-extension-capability-authorization` | [contracts/extension-capability-authorization.md](contracts/extension-capability-authorization.md) | Extension capability authorization (capability→authorize gate) | active |
| `CONTRACT-alpha-code-extension-cas-seed` | [contracts/extension-cas-seed.md](contracts/extension-cas-seed.md) | Extension CAS, packaged seed and GC (REQ-102 A-side) | active |
| `CONTRACT-alpha-code-extension-install-ledger` | [contracts/extension-install-ledger.md](contracts/extension-install-ledger.md) | Extension install ledger ownership and fail-closed commit | active |
| `CONTRACT-alpha-code-extension-package-lifecycle` | [contracts/extension-package-lifecycle.md](contracts/extension-package-lifecycle.md) | Extension package lifecycle — update, uninstall, and shared-child claims | active |
| `CONTRACT-alpha-code-host-extension-package-v1` | [contracts/host-extension-package-v1.md](contracts/host-extension-package-v1.md) | HostExtensionPackageV1 artifact index | superseded |
| `CONTRACT-alpha-code-permission-risk-classification` | [contracts/permission-risk-classification.md](contracts/permission-risk-classification.md) | 授权提示的风险分类(v1 `metadata.codepuppyRisk`) | active |
| `CONTRACT-alpha-code-platform-endpoint-discovery` | [contracts/platform-endpoint-discovery.md](contracts/platform-endpoint-discovery.md) | Code Puppy platform endpoint and model discovery | active |
| `CONTRACT-alpha-code-platform-integration` | [contracts/platform-integration.md](contracts/platform-integration.md) | Code Puppy platform integration | active |
| `CONTRACT-alpha-code-recovery-adapter` | [contracts/recovery-adapter.md](contracts/recovery-adapter.md) | Recovery adapter contract | active |
| `CONTRACT-alpha-code-session-permission` | [contracts/session-permission.md](contracts/session-permission.md) | Session permission contract | active |
| `CONTRACT-alpha-code-settings-and-extension-storage-adapters` | [contracts/settings-and-extension-storage-adapters.md](contracts/settings-and-extension-storage-adapters.md) | Settings and extension storage typed adapters | active |
| `CONTRACT-alpha-code-tool-policy` | [contracts/tool-policy.md](contracts/tool-policy.md) | Hierarchical tool policy contract (REQ-131) | active |

### decisions

| id | 文件 | 做什么 | 状态 |
| --- | --- | --- | --- |
| `ADR-040-host-code-amendment` | [decisions/ADR-040-host-code-amendment.md](decisions/ADR-040-host-code-amendment.md) | 待 owner 签署的精确替代条款；保留磁盘插件数组封口，以四道护栏准入唯一宿主代码例外。 | proposed |

### design

| id | 文件 | 做什么 | 状态 |
| --- | --- | --- | --- |
| `⚠️ 缺 id` | [design/2026-06-22-arch-extension-hub.md](design/2026-06-22-arch-extension-hub.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/2026-06-25-cool-graphite-visual-system.md](design/2026-06-25-cool-graphite-visual-system.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/2026-06-27-model-picker-redesign/spec.md](design/2026-06-27-model-picker-redesign/spec.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/2026-06-29-llm-auth-routing/design.md](design/2026-06-29-llm-auth-routing/design.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/2026-07-03-frontend-decoupling-options.md](design/2026-07-03-frontend-decoupling-options.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/2026-07-04-extension-hub-v3-universal.md](design/2026-07-04-extension-hub-v3-universal.md) | ⚠️ 缺 summary | approved-direction |
| `⚠️ 缺 id` | [design/2026-07-05-db-safety-belt.md](design/2026-07-05-db-safety-belt.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/2026-07-07-project-alpha-only-extensions.md](design/2026-07-07-project-alpha-only-extensions.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/2026-07-09-supply-baseline-curation-proposal.md](design/2026-07-09-supply-baseline-curation-proposal.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/2026-07-15-capability-authorize-dialog/design.md](design/2026-07-15-capability-authorize-dialog/design.md) | ⚠️ 缺 summary | accepted(2026-07-15 用户批准:Q1 场景化文案、Q2 首装必弹、Q3 bundle 全有或全无均接受;实现落 PR 见 |
| `⚠️ 缺 id` | [design/2026-07-21-req053-bootstrap-loop-hardening.md](design/2026-07-21-req053-bootstrap-loop-hardening.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/2026-07-22-c21-a11y-baseline/baseline.md](design/2026-07-22-c21-a11y-baseline/baseline.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/2026-07-22-e7-cloud-web-search-baseline.md](design/2026-07-22-e7-cloud-web-search-baseline.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/2026-07-22-req089-route-manifest-authority/baseline.md](design/2026-07-22-req089-route-manifest-authority/baseline.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/2026-07-22-upload-consent-ux/design.md](design/2026-07-22-upload-consent-ux/design.md) | ⚠️ 缺 summary | draft(等 owner 评审;实现票见 alpha-code#225 / 父需求 alpha-work#10) |
| `⚠️ 缺 id` | [design/2026-07-23-startup-availability-baseline.md](design/2026-07-23-startup-availability-baseline.md) | ⚠️ 缺 summary | approved |
| `⚠️ 缺 id` | [design/2026-07-24-session-seam-baseline.md](design/2026-07-24-session-seam-baseline.md) | ⚠️ 缺 summary | frozen |
| `⚠️ 缺 id` | [design/2026-07-28-req126-artifacts-cross-run.md](design/2026-07-28-req126-artifacts-cross-run.md) | ⚠️ 缺 summary | draft |
| `⚠️ 缺 id` | [design/2026-07-28-req126-shell-navigation-baseline.md](design/2026-07-28-req126-shell-navigation-baseline.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/2026-07-30-req128-extension-package-baseline.md](design/2026-07-30-req128-extension-package-baseline.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-07-31-tool-identity-baseline.md](design/2026-07-31-tool-identity-baseline.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-08-02-req128-phase3-local-claude-plugin-import.md](design/2026-08-02-req128-phase3-local-claude-plugin-import.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-08-03-req128-phase4-managed-npm-plugin.md](design/2026-08-03-req128-phase4-managed-npm-plugin.md) | ⚠️ 缺 summary | superseded |
| `⚠️ 缺 id` | [design/2026-08-04-external-package-adapter-baseline.md](design/2026-08-04-external-package-adapter-baseline.md) | ⚠️ 缺 summary | draft |
| `⚠️ 缺 id` | [design/2026-08-08-req125-tool-card-provenance/design.md](design/2026-08-08-req125-tool-card-provenance/design.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-08-25-req131-settings-tool-policy/design.md](design/2026-08-25-req131-settings-tool-policy/design.md) | ⚠️ 缺 summary | approved |
| `⚠️ 缺 id` | [design/2026-08-28-req108-rail-file-viewer/design.md](design/2026-08-28-req108-rail-file-viewer/design.md) | ⚠️ 缺 summary | proposed |
| `⚠️ 缺 id` | [design/2026-08-28-req140-rail-width/design.md](design/2026-08-28-req140-rail-width/design.md) | ⚠️ 缺 summary | proposed |
| `⚠️ 缺 id` | [design/2026-08-29-req123-office-extraction/baseline.md](design/2026-08-29-req123-office-extraction/baseline.md) | ⚠️ 缺 summary | proposed |
| `UI-req159-process-fence-baseline` | [design/2026-09-09-req159-process-fence-baseline.md](design/2026-09-09-req159-process-fence-baseline.md) | REQ-159 进程围栏基线与后续受控项目写扩展的不变量。 | accepted |
| `⚠️ 缺 id` | [design/2026-09-10-req159-sandbox-disclosure/design.md](design/2026-09-10-req159-sandbox-disclosure/design.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-09-11-req160-empty-turn-row/design.md](design/2026-09-11-req160-empty-turn-row/design.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-09-17-req226-custom-provider-keychain-baseline.md](design/2026-09-17-req226-custom-provider-keychain-baseline.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-09-19-req160-send-blocked-notice/design.md](design/2026-09-19-req160-send-blocked-notice/design.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-09-21-1383-custom-provider-address-truth-baseline.md](design/2026-09-21-1383-custom-provider-address-truth-baseline.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-09-22-1399-turn-running-indicator/design.md](design/2026-09-22-1399-turn-running-indicator/design.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-09-23-1414-web-tools-account-routing-baseline.md](design/2026-09-23-1414-web-tools-account-routing-baseline.md) | ⚠️ 缺 summary | proposed |
| `⚠️ 缺 id` | [design/2026-09-23-model-chosen-egress-baseline.md](design/2026-09-23-model-chosen-egress-baseline.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-09-29-req106-unsigned-windows-manual-distribution.md](design/2026-09-29-req106-unsigned-windows-manual-distribution.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-10-10-timeline-process-fold/design.md](design/2026-10-10-timeline-process-fold/design.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/2026-10-14-req234-hub-agent-install-baseline.md](design/2026-10-14-req234-hub-agent-install-baseline.md) | ⚠️ 缺 summary | proposed |
| `⚠️ 缺 id` | [design/2026-10-14-req235-cloud-capability-profile-baseline.md](design/2026-10-14-req235-cloud-capability-profile-baseline.md) | ⚠️ 缺 summary | proposed |
| `⚠️ 缺 id` | [design/2026-10-30-req236-permission-cards/notes.md](design/2026-10-30-req236-permission-cards/notes.md) | ⚠️ 缺 summary | draft |
| `⚠️ 缺 id` | [design/2026-10-30-req236-ux-config-pages/audit.md](design/2026-10-30-req236-ux-config-pages/audit.md) | ⚠️ 缺 summary | draft |
| `⚠️ 缺 id` | [design/2026-10-30-req236-ux-core-pages/audit.md](design/2026-10-30-req236-ux-core-pages/audit.md) | ⚠️ 缺 summary | draft |
| `⚠️ 缺 id` | [design/2026-11-08-1662-opencode2-capability-inventory.md](design/2026-11-08-1662-opencode2-capability-inventory.md) | ⚠️ 缺 summary | proposed |
| `⚠️ 缺 id` | [design/2026-11-08-1662-opencode2-generation-switch-baseline.md](design/2026-11-08-1662-opencode2-generation-switch-baseline.md) | ⚠️ 缺 summary | proposed |
| `⚠️ 缺 id` | [design/2026-11-08-1662-opencode2-rulings.md](design/2026-11-08-1662-opencode2-rulings.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/2026-11-09-1662-lane-seams.md](design/2026-11-09-1662-lane-seams.md) | ⚠️ 缺 summary | proposed |
| `⚠️ 缺 id` | [design/2026-11-09-1668-l6-engine-dependency-inventory.md](design/2026-11-09-1668-l6-engine-dependency-inventory.md) | ⚠️ 缺 summary | proposed |
| `⚠️ 缺 id` | [design/2026-11-09-1668-l6-ui-stays-alpha.md](design/2026-11-09-1668-l6-ui-stays-alpha.md) | ⚠️ 缺 summary | proposed |
| `⚠️ 缺 id` | [design/2026-11-18-ui-refresh/audit.md](design/2026-11-18-ui-refresh/audit.md) | ⚠️ 缺 summary | draft |
| `UI-2026-12-04-ux-v2-samples-self-check` | [design/2026-12-04-ux-v2-samples/self-check.md](design/2026-12-04-ux-v2-samples/self-check.md) | 42 单元组件画廊与核心界面样张的渲染自检、能力保留矩阵、红线审计,以及跨模型审计后的增量修正。 | approved |
| `UI-2026-12-07-1994-ux-convergence-self-check` | [design/2026-12-07-1994-ux-convergence/self-check.md](design/2026-12-07-1994-ux-convergence/self-check.md) | 排队消息单一菜单、扩展安装与授权流程、统一三键审批与「工具与网络」设置、外壳滚动与纯净预览四组样张的渲染自检、组件映射、能力保留与待 owner 判断项。 | approved |
| `UI-2026-12-10-037-ux-frames-self-check` | [design/2026-12-10-037-ux-frames/self-check.md](design/2026-12-10-037-ux-frames/self-check.md) | 多连接器扩展包详情（头部 + 唯一一排页签：连接器、工具、技能、助手、调用记录）、定制中心技能 / 助手频道列表与技能 / 助手详情、启动页、右栏代码/Markdown/图片预览的渲染自检、组件映射、状态覆盖与待 owner 判断项；r1 统一扩展包信息层级与权限下拉几何，r2 把技能、助手两个频道与详情纳入同一套写法。 | approved |
| `⚠️ 缺 id` | [design/PAGE-MAP.md](design/PAGE-MAP.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/codepuppy-runtime-authority.md](design/codepuppy-runtime-authority.md) | ⚠️ 缺 summary | draft |
| `⚠️ 缺 id` | [design/consume-alpha-contracts-v1.plan.md](design/consume-alpha-contracts-v1.plan.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/create-upload-manifest-v1.plan.md](design/create-upload-manifest-v1.plan.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/current/artifact-workbench/components.md](design/current/artifact-workbench/components.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/current/assemble-popup/components.md](design/current/assemble-popup/components.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/current/automations/components.md](design/current/automations/components.md) | ⚠️ 缺 summary | active |
| `UI-composer-components` | [design/current/composer/components.md](design/current/composer/components.md) | 会话输入框组件的设计增量、批准版本与实现入口。 | active |
| `⚠️ 缺 id` | [design/current/conversation-timeline/components.md](design/current/conversation-timeline/components.md) | ⚠️ 缺 summary | active |
| `UI-customization-center-components` | [design/current/customization-center/components.md](design/current/customization-center/components.md) | 定制中心组件的设计增量、批准依据与实现入口。 | active |
| `⚠️ 缺 id` | [design/current/model-picker/components.md](design/current/model-picker/components.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/current/onboarding/components.md](design/current/onboarding/components.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/current/session-search/components.md](design/current/session-search/components.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/current/session-workspace/components.md](design/current/session-workspace/components.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/current/settings/components.md](design/current/settings/components.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/current/shell-sidebar/components.md](design/current/shell-sidebar/components.md) | ⚠️ 缺 summary | active |
| `DESIGN-data-sovereignty-migration-i45` | [design/data-sovereignty-migration-i45.md](design/data-sovereignty-migration-i45.md) | 独立桌面目录、引擎数据与配置根，首次启动只复制并保留来源；冻结启动同步/异步分段、凭据引用改写与旧根 C1、WAL 快照、G4 由 main 写、与四层布局的边界、最小 L3 接缝及降级与清空的数据语义。 | approved |
| `⚠️ 缺 id` | [design/debates/2026-07-05-c28-honest-controls-brief.md](design/debates/2026-07-05-c28-honest-controls-brief.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/debates/2026-07-05-req008-positioning-briefs.md](design/debates/2026-07-05-req008-positioning-briefs.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/extension-hub.md](design/extension-hub.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/req-133-office-four-format-hub.md](design/req-133-office-four-format-hub.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/req-134-mcp-workspace-follows-instance.md](design/req-134-mcp-workspace-follows-instance.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/req-135-retire-community-excel.md](design/req-135-retire-community-excel.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/req-136-project-mcp-install.md](design/req-136-project-mcp-install.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/req-144-login-minted-mcp-access.md](design/req-144-login-minted-mcp-access.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/req-153-output-capability.md](design/req-153-output-capability.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/req-155-office-connector-follows-instance.md](design/req-155-office-connector-follows-instance.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [design/req236-catalog-and-model.md](design/req236-catalog-and-model.md) | ⚠️ 缺 summary | draft |
| `⚠️ 缺 id` | [design/req236-engine-lifecycle.md](design/req236-engine-lifecycle.md) | ⚠️ 缺 summary | draft |
| `⚠️ 缺 id` | [design/req236-network-diagnosis.md](design/req236-network-diagnosis.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [design/req236-permissions-and-provenance.md](design/req236-permissions-and-provenance.md) | ⚠️ 缺 summary | draft |
| `⚠️ 缺 id` | [design/req236-results-and-attachments.md](design/req236-results-and-attachments.md) | ⚠️ 缺 summary | draft |
| `DESIGN-safety-4tier-scheme-b` | [design/safety-4tier-scheme-b.md](design/safety-4tier-scheme-b.md) | 引擎进程不再给自己套 Seatbelt；改为在引擎进程里装一层「派生地板」，凡是从引擎进程派生的子进程默认以 `sandbox-exec -p <当前 profile>`（profile 只走参数，不落任何可写盘）套上与今天同一份引擎围栏；只有「全部批准（无沙盒）」会话里白名单内置交互工具（shell/read/write/edit/patch/glob/grep）的执行，经主进程确认后才不套。执行来源以调用级作用域显式传给这几个工具，跨过 Promise 插件包装时由不可伪造句柄恢复，其余工具与内部钩子一律清空。受围栏档的内置文件操作与引擎进程里一切按路径读写盘的 FSUtil 调用交给受围栏文件工作进程（内核判定，不写 TypeScript 路径替身）。第三方扩展子进程在类型上只能受围栏；无人值守自动化由主进程拒绝。新增一处上游接管（core environment.ts 的驱动分派），扩展三处既有接管（core tool.ts、core shell.ts、plugin promise/adapter.ts），新增一处构建期模块替换（FSUtil，L1）。 | approved |
| `⚠️ 缺 id` | [design/system/color.md](design/system/color.md) | ⚠️ 缺 summary | active |
| `UI-component-library` | [design/system/components.md](design/system/components.md) | Code Puppy component sources, variants and states | active |
| `UI-design-contributing` | [design/system/contributing.md](design/system/contributing.md) | 自有前端设计贡献规则，对齐 ADR-056～058 与统一规格和样张。 | active |
| `⚠️ 缺 id` | [design/system/patterns.md](design/system/patterns.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/system/principles.md](design/system/principles.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/system/replacing-opencode.md](design/system/replacing-opencode.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [design/system/tokens.md](design/system/tokens.md) | ⚠️ 缺 summary | active |

### retrospectives

| id | 文件 | 做什么 | 状态 |
| --- | --- | --- | --- |
| `⚠️ 缺 id` | [retrospectives/2026-07-02-upstream-sync-546.md](retrospectives/2026-07-02-upstream-sync-546.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [retrospectives/2026-07-05-s12-s17-arc.md](retrospectives/2026-07-05-s12-s17-arc.md) | ⚠️ 缺 summary | ? |

### runbooks

| id | 文件 | 做什么 | 状态 |
| --- | --- | --- | --- |
| `RUNBOOK-alpha-code-artifact-quota-reservation-recovery` | [runbooks/artifact-quota-reservation-recovery.md](runbooks/artifact-quota-reservation-recovery.md) | Artifact quota reservation recovery | active |
| `RUNBOOK-alpha-code-ci` | [runbooks/ci.md](runbooks/ci.md) | CI 规范（Code Puppy） | active |
| `RUNBOOK-alpha-code-distribution` | [runbooks/distribution.md](runbooks/distribution.md) | Mac release runbook (signing, notarization, auto-update) | active |
| `RUNBOOK-alpha-code-extension-tx-journal` | [runbooks/extension-tx-journal.md](runbooks/extension-tx-journal.md) | Extension transaction journal diagnosis | active |
| `RUNBOOK-alpha-code-model-catalog-updates` | [runbooks/model-catalog-updates.md](runbooks/model-catalog-updates.md) | Model catalog updates (platform proxy & BYOK) | active |
| `RUNBOOK-alpha-code-naming-migration` | [runbooks/naming-migration.md](runbooks/naming-migration.md) | 升级到新名字:首次启动的数据迁移与回退 | superseded |
| `RUNBOOK-alpha-code-settings-storage-recovery` | [runbooks/settings-storage-recovery.md](runbooks/settings-storage-recovery.md) | Settings storage recovery | active |
| `RUNBOOK-alpha-code-uninstall` | [runbooks/uninstall.md](runbooks/uninstall.md) | 卸载 Code Puppy 与数据残留清单(C16) | active |
| `RUNBOOK-upstream-update` | [runbooks/upstream-update.md](runbooks/upstream-update.md) | 上游更新按权威登记与闭集能力准入保持 Code Puppy 唯一权威，包含内置技能、插件、工具命名空间的收纳蒸馏与项目配置复核 SOP | active |

### specs

| id | 文件 | 做什么 | 状态 |
| --- | --- | --- | --- |
| `DESIGN-1662-opencode2` | [specs/1662-opencode2/design.md](specs/1662-opencode2/design.md) | alpha-code#1662 各实施线需要冻结的技术决定,按决定分段;目前含「MCP OAuth on OpenCode 2」—— 远端 MCP 登录改走引擎 2.x 的集成 OAuth,围栏不开口,回调页沿用 ADR-042 接管 | draft |
| `PLAN-1662-opencode2-parity` | [specs/1662-opencode2/plan-parity.md](specs/1662-opencode2/plan-parity.md) | alpha-code#1662 对账遗留的九项行为(web search 失败诚实与「没搜 / 没搜到」、三档权限矩阵与两条委派入口、长期记忆接缝、云连接器凭据现读、平台凭据错误不重试、改名后的三条续写、停止释放待审批回合、web search 副本普查与账户态工具表合成)逐项在 2.x 上补证明或实测报告;外加六个仍指向已删 v1 引擎的测试移植到 2.x 宿主 | active |
| `PLAN-1662-opencode2-project-config` | [specs/1662-opencode2/plan-project-config.md](specs/1662-opencode2/plan-project-config.md) | alpha-code#1662 跟进(lane/1662-project-config)——项目 `.codepuppy/codepuppy.jsonc` 的四个缺陷:同意后项目 agent 的权限规则不生效、JSONC 读法改坏字符串、项目 MCP 字段丢失或形状不对、项目 agent 的旧 provider id 不改名 | active |
| `PLAN-1662-opencode2` | [specs/1662-opencode2/plan.md](specs/1662-opencode2/plan.md) | alpha-code#1662 各实施线的分段计划;目前含 L4(#1666)Unit B(具名失败原因到桌面)与 Unit C(MCP 与内置重名、子任务与附件、命令模型优先级、工具网络失败标记);以及整合 Unit 1(真策略进 ext、登记册握满、引擎开启回合的审阅 diff、接缝文档补记) | active |
| `SPEC-account-balance-presentation` | [specs/account-balance-presentation/spec.md](specs/account-balance-presentation/spec.md) | 账户面板按订阅与余额显示真实状态；付款或消耗之后不重新登录就显示当前值（v2）；按历史条文与实际证明登记范围。 | approved |
| `SPEC-agent-approved-extension-install` | [specs/agent-approved-extension-install/spec.md](specs/agent-approved-extension-install/spec.md) | 目录查询、授权确认、安装状态和当前会话中后续使用。 | approved |
| `SPEC-atomic-extension-lifecycle` | [specs/atomic-extension-lifecycle/spec.md](specs/atomic-extension-lifecycle/spec.md) | 扩展安装失败可恢复且不会留下半装状态，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-bounded-artifact-preview` | [specs/bounded-artifact-preview/spec.md](specs/bounded-artifact-preview/spec.md) | 常见产物按安全边界预览，超限有明确说明，保留历史条款、有效裁决和交付证据边界。 | approved |
| `PLAN-build-identity` | [specs/build-identity/plan.md](specs/build-identity/plan.md) | alpha-code#237 一段:账户浮层版本行可点复制一行构建身份,非正式发布包带标记 | active |
| `SPEC-build-identity` | [specs/build-identity/spec.md](specs/build-identity/spec.md) | 报问题时能复制准确的构建身份，验收边界来自原始需求。 | approved |
| `SPEC-byok-output-limits` | [specs/byok-output-limits/spec.md](specs/byok-output-limits/spec.md) | 自带密钥的模型按自己的实测上限输出，保留历史条款、有效裁决和交付证据边界。 | approved |
| `DESIGN-child-process-write-fence` | [specs/child-process-write-fence/design.md](specs/child-process-write-fence/design.md) | 保留既有围栏、Homebrew 与 Cargo 裁决；v4.2 将 Go 的 GOPATH/sumdb 缓存迁入应用数据，并固定原生 GOBIN，保持全局安装目标与校验语义；v4.4 让 Homebrew 节点只能由实际执行到的语法叶领取；v4.5 以 PID 加进程启动时间认定根 Shell，跨 exec 不变；v6 增量（SPEC v7，I-55）从命令报错里认出被拦的完整路径，经同一张 external_directory 卡与 R4 事后放行，R6 增 ineligible 与 realDirectory；R1 修订补上取消撤回、合并拒绝传递、后台完成路径与按完整调用键记录；v7 增量（SPEC v8，I-56）让直接位于主目录下、此刻还不存在的那一个路径经同一张卡获准：一份批准范围判定供 R6/R4/tracker/planner 共用，扩展直接签给不存在的路径（真 sandbox-exec 探针证实），不预建，换代以 subpath 携带；v8 增量（SPEC v9，I-58）让文档用的 LibreOffice 程序目录对整棵围栏树拒写：暂存副本挪进程序目录，一条 subpath 走既有的 main 自有程序身份通道（planProtectedLocations + renderConfigFence），R6 由此答 protected，两个入口都不出卡；作业目录照旧可写，真 sandbox-exec 与真 LibreOffice 探针证实。 | frozen |
| `PLAN-child-process-write-fence` | [specs/child-process-write-fence/plan.md](specs/child-process-write-fence/plan.md) | INT-safety 项目可写增量的文件、提交顺序、风险和 AC-05 至 AC-08 的正反验据。 | active |
| `SPEC-child-process-write-fence` | [specs/child-process-write-fence/spec.md](specs/child-process-write-fence/spec.md) | 连接器与语言服务的子进程也受写入范围约束；用户亲手打开的项目当场可写、不重启引擎（v2）；包管理器安装依赖、批准过的项目外文件夹、全局安装与用户级配置文件在围栏下可用（v4）；命令运行中被拦下、报错写出了被拦位置的写入，事后弹出同一张批准卡（v7）；直接在主目录下新建的那一个文件夹或文件可经同一张卡批准（v8）；文档用的 LibreOffice 运行时助手改不了（v9）；保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-cloud-job-desktop-notifications` | [specs/cloud-job-desktop-notifications/spec.md](specs/cloud-job-desktop-notifications/spec.md) | 用户能收到任务结果并在桌面设置里关闭通知。 | approved |
| `PLAN-cloud-job-form-preflight` | [specs/cloud-job-form-preflight/plan.md](specs/cloud-job-form-preflight/plan.md) | alpha-code#1686 一段:拷入 AccountStatusV1、主进程只读预检 IPC、组件库卡片与名称 — 值列表(账户弹层改用)、两种发送框的预检区与按钮行右移 | active |
| `PLAN-computer-use` | [specs/computer-use/plan.md](specs/computer-use/plan.md) | 本仓切片 A（内核 KR9、随包签名 cua-driver、桥接服务、CuaDaemonHost、三档权限、无图省截屏与四层感知面）与切片 B（屏蔽 install_ffmpeg、钉住含 package:computer-use 的五包预装种子、主进程模块体积基线）的文件、顺序、风险与证明。 | active |
| `DESIGN-connector-launchers` | [specs/connector-launchers/design.md](specs/connector-launchers/design.md) | 统一连接器启动器与固定文件准备；v2 接纳两平台文档 Node 读取及受管第一方 MCP 的运行期按 ID 准备，核验声明身份与逐调用进度归属。 | frozen |
| `PLAN-connector-launchers` | [specs/connector-launchers/plan.md](specs/connector-launchers/plan.md) | 固定文件下载、随包运行时、持久准备、连接器呈现和受管调用的分片计划与实施证据。 | active |
| `SPEC-connector-launchers` | [specs/connector-launchers/spec.md](specs/connector-launchers/spec.md) | 用户安装连接器后，不用自己装 Python、Node 或别的开发工具就能连上；连不上时应用先自己处理，处理不了的写明原因并给一个动作，或交给助手排查。 | approved |
| `DESIGN-connector-local-reach` | [specs/connector-local-reach/design.md](specs/connector-local-reach/design.md) | alpha-code#2000（0.3.6）——两类今天跑不起来的本机连接器：经随机端口、连接文件或本机套接字找应用的桥接（C4），与只发布容器镜像的连接器（C11）。内核 revision 7 新增 appEndpoints（按应用标识）与 container；C4 的授权 = 该应用（按 bundle identifier，排除 Code Puppy 自己的进程树）此刻开着的本机端点，启动与每次使用前各取一次原子快照核对；C11 不运行 docker 命令行，由 main 直接经 Docker Engine API 按钉住的安装计划建固定规格的容器、代理它的 stdio，出网经每次尝试一个的中继到既有策略代理；摘要经策略代理解析，安装计划保留钉住的包、提交时不再转换。 | approved |
| `SPEC-connector-workspace-following` | [specs/connector-workspace-following/spec.md](specs/connector-workspace-following/spec.md) | 连接器跟随当前会话所在项目目录，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-context-injection-budgets` | [specs/context-injection-budgets/spec.md](specs/context-injection-budgets/spec.md) | 应用注入的对话内容有明确大小上限，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-conversation-overlays` | [specs/conversation-overlays/spec.md](specs/conversation-overlays/spec.md) | 统一对话浮层交互，并让用户批准工具时还能翻看时间线。 | approved |
| `SPEC-conversation-process-fold` | [specs/conversation-process-fold/spec.md](specs/conversation-process-fold/spec.md) | 把回答前的工作步骤收成一行，用户可展开核对，回答和待处理操作保持可见。 | approved |
| `SPEC-current-turn-file-review` | [specs/current-turn-file-review/spec.md](specs/current-turn-file-review/spec.md) | 右栏审查显示本回合的真实文件修改，按历史条文与实际证明登记范围。 | draft |
| `SPEC-custom-provider-keychain` | [specs/custom-provider-keychain/spec.md](specs/custom-provider-keychain/spec.md) | 自定义模型密钥由系统安全存储保护，保留历史条款、有效裁决和交付证据边界。 | approved |
| `PLAN-data-sovereignty-migration-i45` | [specs/data-sovereignty-migration-i45/plan.md](specs/data-sovereignty-migration-i45/plan.md) | S14 A–D 的文件边界、原子接线顺序及身份、恢复、WAL、凭据、配置隔离和清空的正反证据。 | active |
| `SPEC-data-sovereignty-migration-i45` | [specs/data-sovereignty-migration-i45/spec.md](specs/data-sovereignty-migration-i45/spec.md) | Code Puppy 使用独立桌面、会话与配置根，一次复制保留既有对话和来源；与独立 OpenCode 共存，降级不覆盖两边数据。 | approved |
| `PLAN-desktop-cloud-standardization` | [specs/desktop-cloud-standardization/plan.md](specs/desktop-cloud-standardization/plan.md) | alpha-code 的桌面端云能力标准化实施切片。#1895 合入两份契约锁文件、分级解码与生成类型，建立主进程八域网关底座，并退役随包办公技能与 codepuppy_register 工具；#1896 把平台模型目录从 ModelCatalogV3 单路径硬切到 V4，真实窗口与输出上限进引擎，插件不再越过剩余窗口余量；#1897 把桌面云能力从云 MCP 切到 10 个原生 cloud_* 插件工具与主进程 HTTP，退役云连接器并加上四层感知对齐门；#1898 落三面代理、四市场中继、签名目录推进与模型目录热更新；跨仓规格与设计只给链接。 | active |
| `SPEC-desktop-navigation` | [specs/desktop-navigation/spec.md](specs/desktop-navigation/spec.md) | 新对话、项目切换和搜索入口真正可用，保留历史条款、有效裁决和交付证据边界。 | approved |
| `DESIGN-desktop-sole-authority-and-ux` | [specs/desktop-sole-authority-and-ux/design.md](specs/desktop-sole-authority-and-ux/design.md) | 将扩展操作与就绪投影分离，冻结唯一配置与能力蒸馏、快照索引、脱敏隔离、权限租约、收件箱及无标题预览的跨层契约。 | approved |
| `PLAN-desktop-sole-authority-and-ux` | [specs/desktop-sole-authority-and-ux/plan.md](specs/desktop-sole-authority-and-ux/plan.md) | 覆盖 | active |
| `SPEC-desktop-sole-authority-and-ux` | [specs/desktop-sole-authority-and-ux/spec.md](specs/desktop-sole-authority-and-ux/spec.md) | 用户与助手只通过 Code Puppy 管理连接器、技能、助手、规则与权限（对底层 opencode 完全无感），按统一标准流程完成扩展安装与授权、三键权限审批、单下拉排队操作及全栏滚动阅读，不再遭遇整场会话输出隐藏或快照重复解析卡顿。 | approved |
| `DESIGN-desktop-ux-standardization` | [specs/desktop-ux-standardization/design.md](specs/desktop-ux-standardization/design.md) | 冻结分层、组件门禁、原生视图协调、富块格式与 U-06 前后端领域接口契约，供 Slice 1～4 按 plan.md 分层实施。 | frozen |
| `PLAN-desktop-ux-standardization` | [specs/desktop-ux-standardization/plan.md](specs/desktop-ux-standardization/plan.md) | 四个交付切片:Slice 1 设计系统与机械门,Slice 2 运行时切换与旧包退役,Slice 3 三条并行界面车道,Slice 4 发版 v0.3.2 | active |
| `SPEC-desktop-ux-standardization` | [specs/desktop-ux-standardization/spec.md](specs/desktop-ux-standardization/spec.md) | 用户通过联动导航、自动保存设置、单一预览与丰富回答完成桌面任务，并保留已有能力。 | approved |
| `SPEC-document-authoring-guidance` | [specs/document-authoring-guidance/spec.md](specs/document-authoring-guidance/spec.md) | 文档任务使用完整的产出质量指导，保留历史条款、有效裁决和交付证据边界。 | approved |
| `DESIGN-document-output-quality` | [specs/document-output-quality/design.md](specs/document-output-quality/design.md) | 固定引入 Anthropic 技能并适配随包运行环境，以 LibreOffice、PDFium 和内置 Chromium 生成自检图；复用固定文件下载与云端识图，归并 Excel 操作，保留中文模板和离线成品。 | frozen |
| `PLAN-document-output-quality` | [specs/document-output-quality/plan.md](specs/document-output-quality/plan.md) | 列出八个交付切片，细化前三片的技能许可、制作环境与模板、LibreOffice 准备及固定文件接入。 | active |
| `SPEC-document-output-quality` | [specs/document-output-quality/spec.md](specs/document-output-quality/spec.md) | 用户让助手做 Word、Excel、PPT、PDF、网页或设计类成品，助手按成熟的做法生成，生成后自己看一遍成品并修一轮，交到用户手里的是版面完整、中文正常的文件。 | approved |
| `PLAN-domestic-cloud-connectivity` | [specs/domestic-cloud-connectivity/plan.md](specs/domestic-cloud-connectivity/plan.md) | alpha-work#159 的 alpha-code 桌面切片：改动顺序、相关检查、运行中故障与路线文件围栏的证据；跨仓规格和设计只链接。 | active |
| `SPEC-draft-to-session` | [specs/draft-to-session/spec.md](specs/draft-to-session/spec.md) | 未发送草稿可在正式路由里转成对话，保留历史条款、有效裁决和交付证据边界。 | approved |
| `DESIGN-engine-config-fence` | [specs/engine-config-fence/design.md](specs/engine-config-fence/design.md) | 围栏 profile 最末加一块只拒写的 CF(一张封闭清单:Code Puppy 状态根、合成的引擎配置目录、登录 shell 环境快照与密钥环境文件、端点钉选、连接记录、界面设置存储、引擎全局配置目录、整个 ~/.opencode、主目录级 opencode.json、工具策略文档),连同各自真实目标与每一级上级目录节点;运行期放行的解析器认得 CF,放行判定扣掉拒写位置;W2/W6/W10/W16/W19 行删掉;计划助手的计划目录改到引擎数据目录(接管上游 plan.ts 的路径一行,owner 2026-11-20 选定),谁都不再建 ~/.opencode;原来在围栏里写这些位置的写者(合成显式文件与模型底表、种子 codepuppy.jsonc、显式文件监听、ext 的工具策略写入)改在主进程,工具策略写入复用既有 codepuppy.* 窄消息;引擎库里三类会让授权或配置活过本回合的记录(已存批准、会话行上的放行规则、wellknown 缓存文档)在引擎装载时不再生效;用户无感 | approved |
| `PLAN-engine-config-fence` | [specs/engine-config-fence/plan.md](specs/engine-config-fence/plan.md) | 片 ①:引擎不再采用引擎库里的项目级已存批准、会话行上的 allow / ask 规则与 wellknown 缓存的配置文档(L1–L3),只改两个已接管的引擎文件;片 ②——受保护配置集渲染进围栏 profile 末尾，运行期放行认得拒写块，资格判定拦受保护位置之内，围栏内写者移到主进程；片 ④——计划文件移到引擎数据目录(接管上游 plan.ts 的路径一值)，`~/.opencode` 整个受保护、谁都不建，删 W16；片 ③——工具策略改写由主进程经既有窄消息执行，工具策略目录进受保护集(CF-11);其余各片另起一节。 | active |
| `SPEC-engine-config-fence` | [specs/engine-config-fence/spec.md](specs/engine-config-fence/spec.md) | 受围栏执行单元写不进决定「运行什么程序、哪些工具不问就放行、凭据交给谁」的配置位置；引擎不再采用引擎库里三类会让放行或配置活过本回合的记录；原来在围栏内写这些位置的写者改在主进程；用户自己的流程不变；计划文件改存到引擎数据目录。 | approved |
| `PLAN-error-message-lifetime` | [specs/error-message-lifetime/plan.md](specs/error-message-lifetime/plan.md) | alpha-code#1687 两段:弹出提示的去留与同因合并;未恢复问题入口与启动静默 | active |
| `SPEC-error-message-lifetime` | [specs/error-message-lifetime/spec.md](specs/error-message-lifetime/spec.md) | 桌面端用户看到的报错,恢复了就自己消失,没恢复的收进一个安静的入口,启动时不再冒出一堆 | approved |
| `SPEC-extension-environments` | [specs/extension-environments/spec.md](specs/extension-environments/spec.md) | 开发、测试与正式扩展状态相互隔离，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-extension-install-intents` | [specs/extension-install-intents/spec.md](specs/extension-install-intents/spec.md) | 扩展安装由主程序校验并按项目隔离，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-extension-ownership-and-grants` | [specs/extension-ownership-and-grants/spec.md](specs/extension-ownership-and-grants/spec.md) | 扩展来源与授权范围可准确判断和管控，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-extension-presentation-metadata` | [specs/extension-presentation-metadata/spec.md](specs/extension-presentation-metadata/spec.md) | 定制中心条目显示开发者与说明等来源信息，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-home-session-creation` | [specs/home-session-creation/spec.md](specs/home-session-creation/spec.md) | 用户从首页可靠开始新对话，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-isolated-html-preview` | [specs/isolated-html-preview/spec.md](specs/isolated-html-preview/spec.md) | 网页产物可静态查看且不能访问应用或网络，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-large-project-directories` | [specs/large-project-directories/spec.md](specs/large-project-directories/spec.md) | 打开巨大目录不会启动无界扫描，保留历史条款、有效裁决和交付证据边界。 | draft |
| `SPEC-local-cloud-task-routing` | [specs/local-cloud-task-routing/spec.md](specs/local-cloud-task-routing/spec.md) | 助手根据任务选择本机或云端处理，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-local-memory` | [specs/local-memory/spec.md](specs/local-memory/spec.md) | 本机记忆可查看、修改、删除并按项目用于对话，保留历史条款、有效裁决和交付证据边界。 | approved |
| `PLAN-local-plugin-install` | [specs/local-plugin-install/plan.md](specs/local-plugin-install/plan.md) | 片 1 桌面部分：目录包合并展示、整包启停、安装授权说明及装后凭据操作的改动顺序和行为证据 | active |
| `DESIGN-local-session-artifacts` | [specs/local-session-artifacts/design.md](specs/local-session-artifacts/design.md) | 右栏「产物」在云端任务结果之外，列出助手在本次对话(含子代理会话)里用第一方 Office 工具或引擎 write/patch 写成的文档;来源只读引擎已持久化的消息 part，不新建记录;打开走文件面板现成的查看器;文件挪走或删掉时如实显示「文件缺失」 | draft |
| `PLAN-local-session-artifacts` | [specs/local-session-artifacts/plan.md](specs/local-session-artifacts/plan.md) | 一段交付:右栏「产物 → 本次对话」列出助手在本对话(含子代理会话)里于本机写成的文档,和云端结果并列 | active |
| `SPEC-office-content-preview` | [specs/office-content-preview/spec.md](specs/office-content-preview/spec.md) | Office 文件内容可在应用内安全查看，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-office-layout-preview` | [specs/office-layout-preview/spec.md](specs/office-layout-preview/spec.md) | Office 文件在隔离预览里显示真实版式，按历史条文与实际证明登记范围。 | approved |
| `SPEC-opencode-generation-switch` | [specs/opencode-generation-switch/spec.md](specs/opencode-generation-switch/spec.md) | 升级引擎后保留当前桌面体验与整体撤回能力，保留历史条款、有效裁决和交付证据边界。 | approved |
| `DESIGN-opencode-js-runtime-plugins` | [specs/opencode-js-runtime-plugins/design.md](specs/opencode-js-runtime-plugins/design.md) | Option B 的宿主代码准入、独立自动化引擎、完整性绑定与进程外崩溃熔断；附实现分工和可证伪判据。 | approved |
| `SPEC-opencode-js-runtime-plugins` | [specs/opencode-js-runtime-plugins/spec.md](specs/opencode-js-runtime-plugins/spec.md) | 用户明确同意本地代码风险后安装和管理 OpenCode 运行时插件，异常时隔离恢复对话，后台自动化不加载这些代码。 | approved |
| `SPEC-owned-route-surfaces` | [specs/owned-route-surfaces/spec.md](specs/owned-route-surfaces/spec.md) | 应用页面通过受控入口接入导航，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-owned-session-page` | [specs/owned-session-page/spec.md](specs/owned-session-page/spec.md) | 会话页保持自己的完整交互与工具卡，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-owned-settings-and-dialogs` | [specs/owned-settings-and-dialogs/spec.md](specs/owned-settings-and-dialogs/spec.md) | 设置、模型选择、审批与恢复使用一致交互，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-permission-risk-classification` | [specs/permission-risk-classification/spec.md](specs/permission-risk-classification/spec.md) | 高风险动作在执行前先完成分类，保留历史条款、有效裁决和交付证据边界。 | approved |
| `PLAN-permission-risk-display` | [specs/permission-risk-display/plan.md](specs/permission-risk-display/plan.md) | #1314 的实施计划:风险标签组件进组件库,批准面板与能力授权框共用;只做呈现,分类器不动 | active |
| `SPEC-permission-risk-display` | [specs/permission-risk-display/spec.md](specs/permission-risk-display/spec.md) | 用户在授权时能看出动作的风险档位，保留历史条款、有效裁决和交付证据边界。 | approved |
| `PLAN-plugin-helper-and-hub` | [specs/plugin-helper-and-hub/plan.md](specs/plugin-helper-and-hub/plan.md) | 切片 A 的 Claude 来源、统一安装入口、对话安装与时间线证据，以及对切片 H 的接缝依赖 | active |
| `DESIGN-plugin-package-v2-and-config-4layer` | [specs/plugin-package-v2-and-config-4layer/design.md](specs/plugin-package-v2-and-config-4layer/design.md) | 桌面 userData 收成四层(settings.json / config.jsonc / credentials/ / state+cache+runtimes),凭据只进 credentials/ 且不再有明文登录令牌;21 套扩展存储收成主进程独占的一份 SQLite WAL 账本 state/packages.db 加按内容寻址的只读包目录,安装 / 更新 / 启停 / 卸载各是一次真事务;插件包格式 = 现有 PluginPackage 文法整体迁入 @codepuppy/kernel 并升为 PluginPackageV2,适配器随迁;alpha-web 只发一份按现有签名链签的 PluginPackageV2 目录,经 vendored 内核校验,不再钉 alpha-code 主进程源码 | approved |
| `SPEC-plugin-package-v2-and-config-4layer` | [specs/plugin-package-v2-and-config-4layer/spec.md](specs/plugin-package-v2-and-config-4layer/spec.md) | 用户通过一致的安装记录管理插件，配置与凭据分层保存；一次升级保留加密登录和 BYOK，旧扩展重新安装。 | approved |
| `PLAN-project-agent-fields` | [specs/project-agent-fields/plan.md](specs/project-agent-fields/plan.md) | alpha-code#1700 一段 —— 项目助手的 disable、temperature、top_p、steps(maxSteps)、hidden、color、variant 在 OpenCode 2 上生效,用不上的字段记一行日志,写坏的条目整条不装(tools 已由 | active |
| `SPEC-project-agent-fields` | [specs/project-agent-fields/spec.md](specs/project-agent-fields/spec.md) | 项目文档里给 agent 写的 disable、tools、temperature 等字段在新引擎上重新生效,用不上的字段有记录可查 | approved |
| `PLAN-project-consent-store` | [specs/project-consent-store/plan.md](specs/project-consent-store/plan.md) | #1709 一段:项目扩展的信任只认用户在确认框里的决定,记录存在 Code Puppy 自己的状态目录,项目目录里的任何文件都不再算数 | active |
| `DESIGN-project-engine-config-takeover` | [specs/project-engine-config-takeover/design.md](specs/project-engine-config-takeover/design.md) | 引擎照旧自己读项目 opencode.json 与 .opencode/;未经允许的项目,它带来的东西不运行程序、不加载代码、不换掉所用程序、不放宽 agent 权限或换模型——Code Puppy 在引擎配置装载与 agent / 命令 / 技能的 md 读取点按 | approved |
| `PLAN-project-engine-config-takeover` | [specs/project-engine-config-takeover/plan.md](specs/project-engine-config-takeover/plan.md) | #1713 六段:钉住今天的行为;配置装载闸;md 读取点(文件头、agent / 命令控制字段、命令插值);插件在允许后加载(退役 #1708 的先拒全部);确认框清单与主进程 ⇄ sidecar 视图消息;三个新接管的 ADR、权威登记册与升级检查 | active |
| `SPEC-project-engine-config-takeover` | [specs/project-engine-config-takeover/spec.md](specs/project-engine-config-takeover/spec.md) | 打开项目时,项目 opencode.json 与 .opencode/ 里的 AGENTS.md、技能、命令文字、agent 说明照常可用;会运行程序、加载代码、换掉所用程序、放宽 agent 权限或换模型的设置,在你于现有确认框里允许这个项目后才生效,允许后与在 OpenCode 里一样全部可用 | approved |
| `SPEC-project-mcp-installation` | [specs/project-mcp-installation/spec.md](specs/project-mcp-installation/spec.md) | 连接器可装到全局或当前项目并保持隔离，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-puppy-brand-icons` | [specs/puppy-brand-icons/spec.md](specs/puppy-brand-icons/spec.md) | 应用和各渠道使用一致的小狗标志，保留历史条款、有效裁决和交付证据边界。 | approved |
| `DESIGN-remote-database-connector` | [specs/remote-database-connector/design.md](specs/remote-database-connector/design.md) | 用户在连接器窗口填写并确认的「地址:端口」写进只有主进程能写的目标真源,作为动态半场的成员进入策略代理的放行集合;连接器进程里的隧道垫片把数据库驱动的 TCP 连接改走现有 CONNECT 代理,seatbelt 围栏一字不改;只读靠 DBHub 只读配置加只读事务,能约束整棵进程树的只有数据库账号权限;密码沿用官方连接器密钥保管;Windows/Linux 本期不交付 | draft |
| `SPEC-remote-database-connector` | [specs/remote-database-connector/spec.md](specs/remote-database-connector/spec.md) | 安全围栏默认拦住连接器的直接网络连接;用户在连接器窗口里明确放行的地址可以连上,其余照旧拦住。数据库连接器连用户自己的远程数据库是第一个用到它的场景 | approved |
| `SPEC-resident-project-watchers` | [specs/resident-project-watchers/spec.md](specs/resident-project-watchers/spec.md) | 长期使用项目时监听与内存保持受控，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-responsive-session-rail` | [specs/responsive-session-rail/spec.md](specs/responsive-session-rail/spec.md) | 右栏可以调宽并为聊天区保留空间，按历史条文与实际证明登记范围。 | approved |
| `SPEC-route-manifest-authority` | [specs/route-manifest-authority/spec.md](specs/route-manifest-authority/spec.md) | 应用导航由一份页面清单决定，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-safety-4tier-scheme-b` | [specs/safety-4tier-scheme-b/spec.md](specs/safety-4tier-scheme-b/spec.md) | 用户按会话选择只读、请求审批、自动或无沙盒执行，无需重启；自动化与扩展保持沙盒边界，密钥输出继续遮盖。 | approved |
| `DESIGN-secrets-usable-not-visible` | [specs/secrets-usable-not-visible/design.md](specs/secrets-usable-not-visible/design.md) | v3.6 冻结：消费规格 v7——应用登记过的平台凭据值取自引擎进程内凭据表，按 env 凭据名变量的同一单位并入 SecretFiles 的保留集合，读、命令输出（含实时段）、连接器结果、审批卡与记录同一处遮盖，读到的值保留至 Location 释放；主进程写入凭据存放点后发有回执的整表推送，回执即登记完成，连接器启用生效与保存返回各自等它、停用不等；两处匹配循环复用下一命中位置（R1 修订）。v3.5 冻结内容不变：命令里字面写出的项目外名单文件在 Shell create.before 登记、capture start 读出，第一段输出起遮盖；项目外按项目规则命中的名单文件经 match 认定、读过后计入采集；env 只取凭据名变量与值里内嵌的连接地址密码；值里凭据名键的 key=value 段同样只遮其值；写回按位置换回每个遮盖符。SC-01/SC-02 与两处引擎授权不变。 | frozen |
| `PLAN-secrets-usable-not-visible` | [specs/secrets-usable-not-visible/plan.md](specs/secrets-usable-not-visible/plan.md) | 五段实施；①②③及 SC-02 已核，④按 v3.3 接同一回调内流式发布与终态收口，⑤规划真引擎全部 AC。 | active |
| `SPEC-secrets-usable-not-visible` | [specs/secrets-usable-not-visible/spec.md](specs/secrets-usable-not-visible/spec.md) | 项目里和电脑上的密钥文件，程序照常使用；助手读不到其中的值，命令输出里出现时先遮盖；「自动（项目内沙盒）」档读项目外的文件不再询问；应用里登记过的凭据值出现在任何文件或输出里也遮盖（v7）。 | approved |
| `SPEC-session-results-workspace` | [specs/session-results-workspace/spec.md](specs/session-results-workspace/spec.md) | 会话右栏统一查看文件、产物和修改，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-startup-model-availability` | [specs/startup-model-availability/spec.md](specs/startup-model-availability/spec.md) | 启动时及时出现可用模型且不显示虚假失败，保留历史条款、有效裁决和交付证据边界。 | approved |
| `DESIGN-stored-credentials-fence` | [specs/stored-credentials-fence/design.md](specs/stored-credentials-fence/design.md) | 凭据文件留在原处;围栏对 Code Puppy 的凭据存放点与崩溃转储目录一律拒读拒写,连同它们的真实目标,并禁止改名其上的每一级目录(profile 最后的文件规则);引擎进程的值只来自主进程:启动消息带全表,续期后推全表,每次引擎配置装载各自向主进程拉全表再解析,只在一张封闭清单的凭据位置代入(内联文档 / 同名连接器条目);主进程不替别名读凭据;经可写引擎配置改变交付去向的一类残留由 INT-safety I-13 关闭;配置里的 {file:} 引用一字不变;用户无感;(2026-11-30 同步)连接器存放点写入后另有一种有回执的整表推送,供结果遮盖用,由 DESIGN-secrets-usable-not-visible v3.6 决定 | approved |
| `PLAN-stored-credentials-fence` | [specs/stored-credentials-fence/plan.md](specs/stored-credentials-fence/plan.md) | 三片，各自单独成 PR、各自留下可用的产品。片 ①——主进程直接应用连接器时不替别名读凭据(AC-04)；片 ②——引擎与 ext 只从主进程交来的内存表取凭据(启动种子、续期推送、装载前拉取、封闭位置代入，AC-02 功能部分、AC-05)；片 ③——围栏 profile 末尾加 C1，凭据存放点拒读拒写、上级目录拒写(AC-01、AC-03、AC-02 「不从盘读」、D11)。 | active |
| `SPEC-stored-credentials-fence` | [specs/stored-credentials-fence/spec.md](specs/stored-credentials-fence/spec.md) | 受围栏执行单元读不到、拷不走、挪不走、改不了 Code Puppy 存在本机的凭据文件；引擎只从主进程交来的内存表取值；模型、连接器、登录与运行中增删密钥照常；改写围栏内可写的引擎配置把凭据引到别处这一类不在本规格内，由 INT-safety I-13 关闭。 | approved |
| `SPEC-timeline-artifact-links` | [specs/timeline-artifact-links/spec.md](specs/timeline-artifact-links/spec.md) | 对话中的本地产物可以直接打开右栏预览，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-tool-card-provenance` | [specs/tool-card-provenance/spec.md](specs/tool-card-provenance/spec.md) | 工具卡按真实来源展示调用并保护敏感字段，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-tool-inventory-identity` | [specs/tool-inventory-identity/spec.md](specs/tool-inventory-identity/spec.md) | 工具清单和授权身份随实际来源变化，保留历史条款、有效裁决和交付证据边界。 | approved |
| `DESIGN-tool-network-egress` | [specs/tool-network-egress/design.md](specs/tool-network-egress/design.md) | 共享策略代理按运行工具集合投递对话卡片，由 main 判定档位、保管站点授权与放行记录，并按系统代理建立上游隧道。 | frozen |
| `PLAN-tool-network-egress` | [specs/tool-network-egress/plan.md](specs/tool-network-egress/plan.md) | 分两片交付对话联网增量；本轮展开卡片、站点记忆、即时撤销和模型说明的文件、顺序、风险与证明。 | active |
| `SPEC-tool-network-egress` | [specs/tool-network-egress/spec.md](specs/tool-network-egress/spec.md) | 本机工具只连接获准的网络目的地，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-tool-permission-policy` | [specs/tool-permission-policy/spec.md](specs/tool-permission-policy/spec.md) | 用户可按来源、服务和工具设置停用、询问或允许，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-tool-policy-settings` | [specs/tool-policy-settings/spec.md](specs/tool-policy-settings/spec.md) | 用户在设置里管理并保存工具权限，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-tool-write-fence` | [specs/tool-write-fence/spec.md](specs/tool-write-fence/spec.md) | 工具派生进程越界写文件时会失败，保留历史条款、有效裁决和交付证据边界。 | approved |
| `DESIGN-unattended-run-permissions` | [specs/unattended-run-permissions/design.md](specs/unattended-run-permissions/design.md) | 桌面主进程记着「此刻正在跑的无人值守会话」(本地自动化运行与一句话解析),每次变动把完整名单经既有的主进程↔引擎进程窄消息推给扩展,扩展确认装上(带随机回执)后主进程才发出任务;会话里出现运行之外的新 prompt 输入即退出名单,会话内 shell 命令及其输出不触发退出;扩展按本地名单同步裁决,在册会话按自动化载体档位当场决定(标准档放行未停用的工具,含「每次询问」;只读档与身份变化、已停用一律拒绝),其余询问一律立即拒绝;拒绝原因经结构化字段或引擎已记的拒绝类型由调度器写进运行记录,Code Mode 里的拒绝由扩展补到外层结果上;运行期间连接器的补充信息请求带项目目录立即取消;不改任何上游文件 | approved |
| `PLAN-unattended-run-permissions` | [specs/unattended-run-permissions/plan.md](specs/unattended-run-permissions/plan.md) | alpha-code#1699 用一个交付段闭合名单登记、工具即时裁决、失败记录与补充信息取消,列出提交顺序、并行合并风险和逐项验收证据 | active |
| `SPEC-unattended-run-permissions` | [specs/unattended-run-permissions/spec.md](specs/unattended-run-permissions/spec.md) | 自动化任务遇到需要批准的工具时立即按权限裁决,允许的直接执行,不允许的立即说明原因,不再等 300 秒后失败 | approved |
| `SPEC-untrusted-upstream-candidates` | [specs/untrusted-upstream-candidates/spec.md](specs/untrusted-upstream-candidates/spec.md) | 上游候选代码无法取得仓库推送凭据，保留历史条款、有效裁决和交付证据边界。 | approved |
| `DESIGN-upgrade-bootstrap-config` | [specs/upgrade-bootstrap-config/design.md](specs/upgrade-bootstrap-config/design.md) | 主进程今天经二十多个 CODEPUPPY_* 环境变量、启动命令、sidecar 进程内环境把决定交给 sidecar、引擎与 ext;收成一份有类型、有版本、每代 sidecar 一份、只在内存里的启动文档,环境变量只留给非 Code Puppy 的读者;最后一片给引擎换上 Code Puppy 自有的全局配置目录,首次切换时把独立 OpenCode 的全局内容复制一份过来 | approved |
| `PLAN-upgrade-bootstrap-config` | [specs/upgrade-bootstrap-config/plan.md](specs/upgrade-bootstrap-config/plan.md) | alpha-code#1698 的分段计划:段 0 先在今天的代码上钉住一次代表性启动的决定记录;G1–G3 按键组把主进程交给 sidecar / ext / 引擎的决定搬进启动文档(同一个 PR);G4 换上 Code Puppy 自有的引擎全局配置目录(单独一个 PR)。另附今天 alpha 上变量与读方的盘点 | active |
| `DESIGN-upgrade-extension-manifest` | [specs/upgrade-extension-manifest/design.md](specs/upgrade-extension-manifest/design.md) | Code Puppy 带进引擎的工具、MCP、插件、agent、技能、命令,今天经十条路径、五个读法、两套 v1→2.x 翻译进入引擎;收成一份 Code Puppy 自有的登记集合(内存里一个类型)、一份文档字段表与一个读取器、一张准入表和每类一个登记器;磁盘上的文件不改形状,用户文档照 I-07 G4 由引擎直接读,项目文档改用引擎自己的归一化读 | approved |
| `DESIGN-upgrade-fewer-takeovers` | [specs/upgrade-fewer-takeovers/design.md](specs/upgrade-fewer-takeovers/design.md) | 逐项裁定 12 个上游接管文件与文本级权宜做法的去留;「本次会话内允许」做进已接管的权限内核(连带只限本会话、不放行 Code Puppy 策略请求),读目录卡改由扩展从结构化结果生成;失败码保留文字前缀并统一读法;接管块形状与记录在案的上游基准、构建期改写登记与上游挂点需求清单 | approved |
| `PLAN-upgrade-fewer-takeovers` | [specs/upgrade-fewer-takeovers/plan.md](specs/upgrade-fewer-takeovers/plan.md) | I-05 本 lane 的三个切片:A「本次会话内允许」进已接管的权限内核(连带只限本会话、不放行 Code Puppy 策略请求,适配器删替身);C 失败码前缀的统一读法;B 读目录卡由扩展从结构化结果生成。切片 D 不在本 lane | active |
| `DESIGN-upgrade-ui-contract` | [specs/upgrade-ui-contract/design.md](specs/upgrade-ui-contract/design.md) | 界面与引擎之间的请求、事件、错误和形状定成 Code Puppy 自有的一份约定;引擎适配器拆成代际无关的约定与管道加每代一个翻译器;翻译器不再引冻结界面内部函数,Code Puppy 自有代码只经约定模块接触冻结的两个客户端包;冻结界面零字节改动 | approved |
| `PLAN-upgrade-ui-contract` | [specs/upgrade-ui-contract/plan.md](specs/upgrade-ui-contract/plan.md) | I-04 的十个交付切片:M1a 翻译器搬进 opencode2/;M1b 约定目录与管道分家(覆盖 a、完整 b);M2a 翻译器自有投影;M2b 约定类型落地(reply<K>);M3 回执账本归约定;M4 Code Puppy 界面只经约定(边界 f);M5a 夹具的引擎源码身份(e)与终端钉住;M5b 直通的消费字段(d);M5c / M5d 转换路由与事件的采样用例(c) | active |
| `PLAN-upstream-upgrade-readiness-i08` | [specs/upstream-upgrade-readiness/plan-i08.md](specs/upstream-upgrade-readiness/plan-i08.md) | INT-upstream-upgrade-readiness I-08 的隔离一半——ext、ui-mac 与 core / schema / plugin / ai 里的 Code Puppy 测试,在任何模块求值之前就把 HOME、XDG_*、OPENCODE_DB、TMPDIR 指进新建的临时根;每个包一条守卫测试 | active |
| `PLAN-upstream-upgrade-readiness-i09` | [specs/upstream-upgrade-readiness/plan-i09.md](specs/upstream-upgrade-readiness/plan-i09.md) | INT-upstream-upgrade-readiness I-09 的两段计划:旧名例外登记表改按内容定位(不再按行号);闸门文件登记簿的写回模式能处理已删文件,并把本分支的两道登记闸带回全绿 | active |
| `PLAN-upstream-upgrade-readiness` | [specs/upstream-upgrade-readiness/plan.md](specs/upstream-upgrade-readiness/plan.md) | INT-upstream-upgrade-readiness 先做批(I-02、I-03、I-08、I-09)的分段计划;目前含 I-03 上游行为探针 | active |
| `DESIGN-v033-core-reliability` | [specs/v033-core-reliability/design.md](specs/v033-core-reliability/design.md) | 冻结 Wave 0-A 三簇的跨层契约：引擎连接门不再因探活失败卸载工作台、每服务器单客户端单事件流、重载只发差集且仅用户「立即重载」可强制、声明式插件与连接器变更在 Location 内收敛不重启引擎、凭据拉取超时不再重启引擎；发送带客户端 messageID 幂等对账、普通发送一律排队、回合阶段投影与空回合判定；冷启动时 MCP 收敛不再扣住插件就绪闩；遮盖诊断零秘密、执行事实与正文分两层、失败写入接地。 | approved |
| `DESIGN-v033-plugins-preview-office` | [specs/v033-plugins-preview-office/design.md](specs/v033-plugins-preview-office/design.md) | 冻结 Wave 1 与 Wave 2 的跨层契约：窗口级待答请求投影（父会话汇总子会话提问与审批、未知表单走通用表单），出网批准按「谁在看」投影且拒绝分态；插件包安装前后同一份能力视图、云表单按输入契约生成、安装渠道与上游来源正交；视频可信准备关联三态、绝不静默发空；自动化运行记录区分本机会话与云作业；失败码保留主机名与平台登记码；交付集合合并本机写成与运行产物和云清单；首页与会话共用唯一预览、正文相对链接与生图卡进预览；PPTX 双引擎（原生补图表与字符引用、LibreOffice 就绪时转 PDF 并按内容哈希缓存）；Excel 重建透视时按值身份重映射切片器；审查行内评论进会话级状态并随发送序列化。 | approved |
| `DESIGN-v033-shell-layout-a11y` | [specs/v033-shell-layout-a11y/design.md](specs/v033-shell-layout-a11y/design.md) | 冻结 Wave 3 的跨层契约：根文档复位；定制中心与自动化页去掉 Portal 与 fixed，回到外壳主区的文档流，并由前端门禁新增两条规则防止复发；已安装列表与 ⌘K 统一按扩展包投影，不再显示包哈希，选中即进入该包管理页；右栏宽度统一记一份，预览可适合宽度与缩放；终端、侧栏、输入框工具条、卡片路径与时间输入的几何修正；离开对话时冻结时间线引擎窗口，阅读位置不丢；账户菜单与设置同源；命令面板按最佳匹配排组并把焦点交给输入框；开关可访问名、自动化行键盘可开、文档语言随界面；后台活动区分主动取消与失败、按次计时、弹层不越界、显示来源；首次引导「继续」打开模型选择；基准、更新日志与历史工具名三处收尾。 | approved |
| `PLAN-video-understanding` | [specs/video-understanding/plan.md](specs/video-understanding/plan.md) | alpha-code 的 D1–D5 交付切片，以及 D1 媒体附件、D2 完整本机处理与持久结果的文件、顺序、风险和证明。 | active |
| `SPEC-visible-update-state` | [specs/visible-update-state/spec.md](specs/visible-update-state/spec.md) | 检查更新的状态与重启安装入口可见，按历史条文与实际证明登记范围。 | approved |
| `SPEC-windows-renderer-origins` | [specs/windows-renderer-origins/spec.md](specs/windows-renderer-origins/spec.md) | Windows 界面只能读取受准许的服务来源，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-word-layout-and-typography` | [specs/word-layout-and-typography/spec.md](specs/word-layout-and-typography/spec.md) | 生成的 Word 有正确中文字体、标题与纸张设置，保留历史条款、有效裁决和交付证据边界。 | approved |
| `SPEC-workspace-file-preview` | [specs/workspace-file-preview/spec.md](specs/workspace-file-preview/spec.md) | 用户在会话右栏安全查看工作区文件，保留历史条款、有效裁决和交付证据边界。 | approved |

### verification

| id | 文件 | 做什么 | 状态 |
| --- | --- | --- | --- |
| `⚠️ 缺 id` | [verification/2026-07-06-realmachine-vnext3-plan.md](verification/2026-07-06-realmachine-vnext3-plan.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-07-07-shipped-verification-matrix.md](verification/2026-07-07-shipped-verification-matrix.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-07-17-packaged-macos-rc-smoke.md](verification/2026-07-17-packaged-macos-rc-smoke.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [verification/2026-07-22-d5-playwright-kernel/c1-c2-download-observations.md](verification/2026-07-22-d5-playwright-kernel/c1-c2-download-observations.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [verification/2026-07-22-d5-playwright-kernel/verify.md](verification/2026-07-22-d5-playwright-kernel/verify.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [verification/2026-07-22-e7-deploy-probe.md](verification/2026-07-22-e7-deploy-probe.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-07-22-req005-packaged-evidence-index.md](verification/2026-07-22-req005-packaged-evidence-index.md) | ⚠️ 缺 summary | superseded |
| `⚠️ 缺 id` | [verification/2026-07-24-req109-110-pr3-longrun.md](verification/2026-07-24-req109-110-pr3-longrun.md) | ⚠️ 缺 summary | final |
| `⚠️ 缺 id` | [verification/2026-07-24-req109-110-t7-matrix.md](verification/2026-07-24-req109-110-t7-matrix.md) | ⚠️ 缺 summary | partial |
| `⚠️ 缺 id` | [verification/2026-07-24-req109-t1-startup-timelines.md](verification/2026-07-24-req109-t1-startup-timelines.md) | ⚠️ 缺 summary | final |
| `⚠️ 缺 id` | [verification/2026-07-24-req109-t6-mcp-default-deny.md](verification/2026-07-24-req109-t6-mcp-default-deny.md) | ⚠️ 缺 summary | final |
| `⚠️ 缺 id` | [verification/2026-07-24-req125-session-visual/harness-plan.md](verification/2026-07-24-req125-session-visual/harness-plan.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [verification/2026-07-24-req125-session-visual/invariant-checks.md](verification/2026-07-24-req125-session-visual/invariant-checks.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [verification/2026-07-24-req125-session-visual/matrix.md](verification/2026-07-24-req125-session-visual/matrix.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [verification/2026-07-25-startup-availability-packaged-smoke.md](verification/2026-07-25-startup-availability-packaged-smoke.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-07-28-652-packaged-three-sends.md](verification/2026-07-28-652-packaged-three-sends.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-07-30-req679-pricing-visual/matrix.md](verification/2026-07-30-req679-pricing-visual/matrix.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [verification/2026-07-31-req128-package-detail/matrix.md](verification/2026-07-31-req128-package-detail/matrix.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [verification/2026-08-02-req128-phase3-gate-bypass-matrix.md](verification/2026-08-02-req128-phase3-gate-bypass-matrix.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-08-02-req128-phase3-packaged-l2.md](verification/2026-08-02-req128-phase3-packaged-l2.md) | ⚠️ 缺 summary | partial |
| `⚠️ 缺 id` | [verification/2026-08-02-req128-t2-gate-bypass-experiments.md](verification/2026-08-02-req128-t2-gate-bypass-experiments.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-08-02-req128-t4-gate-bypass-experiments.md](verification/2026-08-02-req128-t4-gate-bypass-experiments.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-08-05-844-gate-exact-registry/verify.md](verification/2026-08-05-844-gate-exact-registry/verify.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-08-11-detect-failure-required-checks.md](verification/2026-08-11-detect-failure-required-checks.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-10-13-hub-copy-review.md](verification/2026-10-13-hub-copy-review.md) | ⚠️ 缺 summary | accepted |
| `⚠️ 缺 id` | [verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15-real-report.md](verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15-real-report.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15-real-round2-report.md](verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15-real-round2-report.md) | ⚠️ 缺 summary | active |
| `⚠️ 缺 id` | [verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T10-01-09-000Z.md](verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T10-01-09-000Z.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T10-16-14-438Z.md](verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T10-16-14-438Z.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T10-23-48Z-real-sample.md](verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T10-23-48Z-real-sample.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T10-26-00Z-real-aborted.md](verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T10-26-00Z-real-aborted.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T10-41-11Z-real-full.md](verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T10-41-11Z-real-full.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T11-43-27Z-real-round2.md](verification/2026-10-15-req233-cloud-routing-eval/results-2026-10-15T11-43-27Z-real-round2.md) | ⚠️ 缺 summary | ? |
| `⚠️ 缺 id` | [verification/2026-11-09-1664-l2/upstream-workflows.md](verification/2026-11-09-1664-l2/upstream-workflows.md) | ⚠️ 缺 summary | active |
| `VERIFY-opencode-js-runtime-plugins` | [verification/opencode-js-runtime-plugins.md](verification/opencode-js-runtime-plugins.md) | S17 的实际引擎、持久隔离、授权与界面验证；明确区分已执行证据和发行包／硬件验证缺口。 | active |

<!-- docs-index:end -->
