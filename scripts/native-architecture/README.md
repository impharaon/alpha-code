# CodePuppy 原生桌面架构检查

[四项判据与开发入口](../../AGENTS.md#codepuppy-native-desktop-boundaries) · [接管登记](../../docs/architecture/codepuppy-authority-registry.json)

在仓库根运行 `bun scripts/native-architecture/check.ts`。本仓 [bin/check](../../bin/check) 在静态、PR 和夜间检查中调用相同入口。PR 仍由本地 gate 签发 check。没有原生工程时检查全部 88 条生效接管登记、74 组跨边界契约、68 项路径归属和六层（五层职责 + 零 I/O `codepuppy-contracts` 叶节点）依赖约束，并明确报告缺少原生实现。此项不构成启动或验收迁移的授权。

| 条件 | 自动检查 | 还要验证的行为 |
|---|---|---|
| G1 统一配置 | `LAYER_LAYOUT` 全部 68 项路径归属、`state/ui` 退役、`state/cloud/` 游标收口、静态环境与限额契约、设置分区和初值、提交属主、双用途枚举。非 `codepuppy-storage` 原生源码禁止硬编码受控配置与状态路径字面量 | 两窗、并发、重启、用途隔离（含 `EngineStoragePaths` 隔离）、零副作用读盘、原子提交 |
| G2 唯一决定权 | 对照 10 项唯一权威矩阵与全部 88 条生效接管登记（含 `packages/ui-mac/` 11 条 100% 绑定 Rust 模块），检查角色交叉、重复归属、视图/契约层持写权限及 UI/Feature 混入上游品牌与计费文案 | 原执行边界、单次受控发送、订阅代次栅栏和副作用调用次数 |
| G3 契约标准化 | 按 [74 组契约索引](baseline/contracts.json) 以 TypeScript AST 双向核对 `CONTRACT_ROOTS` 全集零遗漏、`packages.db` 15 张 SQLite 表、4 组恢复表（含 `PreflightBlockReason`），并在 `codepuppy-contracts` 禁止无类型 `serde_json::Value` 与未包裹 `Redacted<T>` 的秘密字段 | 真实调用、共享黄金向量编解码、二进制流帧背压、错误与恢复的行为等价 |
| G4 依赖与健壮性检查 | 六层 23 包 DAG、单向 `engine -> [platform, storage]` 适配复用、零仓库外漏检 `Cargo.toml`、`Cargo.lock` 传递闭包禁止 UI/Feature 带入 `opencode-kit/runtime/platform/rune-theme-opencode` 且禁止 `codepuppy-contracts` 带入 I/O 库、Rune Git URL/rev 同源 Pin、非 `platform` 禁 `#[cfg(target_os)]`、非适配层禁 `std/tokio::{fs,net,process}` 与生产 `unsafe/unwrap/expect/panic!`、领域与契约层禁环境时钟与主目录直读 | Cargo 实际解析、条件组合、重导出、宏、间接调用、双端构建与虚拟时钟确定性回归 |

原生检查针对自有 `codepuppy-desktop`，并对仓库内白名单（`packages/desktop/`、`packages/process-daemon/`）之外的任何新增 `Cargo.toml` 失败关闭。静态检查只识别声明、锁文件闭包与源码模式，无法单独证明运行路径均合规；后续样板与迁移任务仍须提交真实运行正反证据。

## 更新基线

[锁文件](baseline/source.lock.json) 记录协调仓库的已合并提交和五个文件的摘要。baseline 只存来源快照。原始规则或接口变动时先核对业务依据和行为证据，更新来源，合并后从本地仓库导入。不要手改快照或删除反例。日常检查不依赖兄弟仓和网络。

```sh
bun scripts/native-architecture/snapshot.ts "$DOCS_REPO" "$MERGED_COMMIT"
git diff -- scripts/native-architecture/baseline
bun scripts/native-architecture/check.ts
bin/check --static
```

核对提交、快照及执行脚本的差异后再提交。运行时核对器使用 `--worktree` 读取候选文件，原版核对器默认读取固定历史提交。新增生产者 Wire Schema 或 `LAYER_LAYOUT` 路径必须同步在契约索引与归属表中登记，否则门禁直接失败关闭。
