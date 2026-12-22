# alpha-code (fork of anomalyco/opencode)

基于 opencode 的桌面编码 agent 产品(macOS 首发 + Windows,ADR-026)。入口说明见 `ALPHA.md`;本仓 `AGENTS.md` 保留上游说明，并有 CodePuppy 专用治理入口。开发流程按用户级 delivery-* 技能;Alpha 组合事实见 `impharaon/alpha-work` 的 `governance/delivery-standard.md`。

## Effective architecture decisions (G11)

Read [ADR-062](.claude/rules/adrs/ADR-062-decision-lifecycle.md) and the [decision table](.claude/rules/DECISIONS.md) before imposing a constraint. Use `python3 scripts/adr.py --scope native` for Rust + Rune and also check `--scope engine` for engine work. The takeover ledger records provenance only. Verify authority against ADR-048#sovereignty and the approved generation spec. The [registry](docs/decisions/adr-registry.json) is generated. Cite only active clauses within scope. Partial decisions require the exact live key. Never enforce proposals, expired clauses, retired decisions, or old UI and v1 mechanisms outside their scope. Trial rules need explicit trial authorization. Follow successors and verify the approved spec before resolving ambiguity. Report only the affected gap. Historical links and implementation evidence confer no approval.

## 硬约束(fork 北极星:每次 upstream sync 冲突文件数 = 0)
- Use official seams first. Protect upstream files under ADR-029, ADR-043, ADR-044 and ADR-048#sovereignty. Honor registered takeovers only. Preserve upstream Agent orchestration and the existing ban on upstream PRs.
- 按当前代次走官方客户端契约，原生桌面由 engine 独占适配;后端走 plugin/tool/MCP;新 HTTP 接口(`/api/*`)走 sidecar,不改 server。
- Apply Bun workspace and catalog rules to TypeScript packages. Follow ADR-061 for the Rust workspaces.
- 有意收编的上游文件只登记在 `scripts/north-star-guard.sh` 的 `UPSTREAM_EXCLUDES`(唯一真源),新增收编须自己的 ADR。
- 守卫(门第 1 步,基准 `origin/alpha`)只拦本 PR 新增的偏离;总偏离量由第 13 步 `scripts/north-star-drift-metrics.sh` 只量不拦。守卫绿 ≠ 没有偏离。
- 详细规则:`.claude/rules/{POSITIONING,GOALS,NON_GOALS,ARCHITECTURE,DECISIONS,GLOSSARY}.md` 与 `.claude/rules/adrs/`。

## 分支与同步(ADR-005)
- `dev` = `anomalyco/opencode:dev` 只读镜像(永远 fast-forward);`alpha` = `dev` + 自有新增,是默认分支,自有代码只在这里。
- 自动:`.github/workflows/sync-upstream.yml` 原每天同步 dev → merge 进 alpha,现已手动停用(`disabled_manually`)。手动:`gh repo sync impharaon/alpha-code --branch dev` → `git checkout alpha && git merge dev`。

## 界面
- For legacy UI work, read  `docs/design/PAGE-MAP.md`(各面状态、代码入口、当前稿)与 `docs/design/system/`;契约见 `docs/design/system/contributing.md`,稿件模型见 `docs/design/README.md`。
- 原生桌面先查 ADR-059、ADR-060、ADR-061。旧客户端及继承原则查 `.claude/rules/adrs/ADR-056-frontend-sovereignty-and-module-graph.md`、`ADR-057-headless-design-system-and-ratchet-gate.md`、`ADR-058-native-view-coordinator-and-rich-blocks.md`；规格为 `docs/specs/desktop-ux-standardization/spec.md`（approved v1，2026-12-04 批准）。不再以 AppInterface/overlay/reskin 限制自有 UI；上游源码守卫继续有效。
- Legacy ui-mac only. Token 只用 `--a-*`，目标唯一声明源为 `packages/ui-mac/src/renderer/design-system/tokens.css`；不得在其他 CSS 重声明。旧 `codepuppy-ui/`（含现有 tokens/providers）在 Layer 2～5 迁移前保留，不提前卸载仍被借用的运行时。新增页面使用无头标准组件并遵守四层单向模块图、四级状态所有权与单一预览协调。

## 跑起来与门
```
bun install
ALPHA_ENV=prod bun run --cwd packages/ui-mac dev
bash scripts/codepuppy-check.sh   # PR 门(14 步,测试用 affected-tests 选择;--full 跑三层);git push 时经 .githooks/pre-push → gate 自动跑并签 `check`
bin/check --static                # 快门(约 20 秒):lane 交回前、整合器每合一路后跑
```
- `bin/check --static` 是 lane 交回前的检查,也是 lane 唯一可跑的 `bin/check` 写法:确定性静态步(北极星守卫用本地 origin 引用不 fetch、NUL、typecheck、契约锁、前端设计系统、种子资源、文档链接、注入库存、模块体积)+ 跨包普查测试(权威登记簿、执行文件读点、旧名扫描、北极星守卫);不跑 affected-tests、不起引擎与浏览器。相关测试照旧自己跑。
- 新 checkout / worktree 先跑 `bin/setup`(`bun install` + Electron 二进制 + 围栏 addon,幂等;`wt-new` 自动调用);缺围栏 addon 时 `process-fence-*` / `network-egress-fence` 三个测试文件恒红。
- 门的规范与排查:`docs/runbooks/ci.md`;门的环境清单:`docs/architecture/quality-gate-environments.md`。
- GitHub Actions 不判 PR:`codepuppy-ci` 已禁用。改名 workflow 文件会生成一个新的、启用的 workflow,改名后用 `gh workflow list --all` 核对。

## 文档
- 架构:`docs/architecture/understanding.md`;扩展接缝:`docs/architecture/extension-seams.md`;code-graph:`docs/architecture/diagrams/opencode-codegraph.svg`。
