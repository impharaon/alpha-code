# CodePuppy 原生桌面架构检查

[四项判据与开发入口](../../AGENTS.md#codepuppy-native-desktop-boundaries) · [接管登记](../../docs/architecture/codepuppy-authority-registry.json)

在仓库根运行 `bun scripts/native-architecture/check.ts`。本仓 [bin/check](../../bin/check) 在静态、PR 和夜间检查中调用相同入口。PR 仍由本地 gate 签发 check。没有原生工程时检查登记、现有契约和五层依赖约束，并明确报告缺少原生实现。此项不构成启动或验收迁移的授权。

| 条件 | 自动检查 | 还要验证的行为 |
|---|---|---|
| G1 统一配置 | 候选树路径、设置分区和初值、提交属主、用途枚举。原生模块中的直接配置路径字面量限于存储层 | 两窗、并发、重启、用途隔离、原子提交。既有 default.dat 分歧见设计 §4.7 |
| G2 唯一决定权 | 对照接管登记的生效 ID、机制与测试，检查角色交叉、重复归属和页面持有共享写权限 | 检查原执行边界、订阅和副作用调用次数 |
| G3 契约标准化 | 按 [契约索引](baseline/contracts.json) 核对生产者锁、分级、导出、测试入口和三组恢复分支 | 真实调用、编解码、错误与恢复的行为等价 |
| G4 依赖检查 | 五层可达性、环及允许边。发现 Cargo 清单后按包名、位置及声明检查直接依赖，含改名、工作区继承、目标、可选和构建依赖 | Cargo 实际解析、条件组合、重导出、宏、间接调用与双端构建 |

原生检查针对自有 codepuppy-desktop，也核对目录外的同名包。既有 Electron、上游 packages/desktop 与无关 Rust 工程保持各自边界。外部候选表只约束受管库，普通第三方依赖沿用原有评估流程。静态检查只识别声明与字面量，无法证明所有运行路径均合规。后续样板仍需提交四项正反证据。

## 更新基线

[锁文件](baseline/source.lock.json) 记录协调仓库的已合并提交和五个文件的摘要。baseline 只存来源快照。原始规则或接口变动时先核对业务依据和行为证据，更新来源，合并后从本地仓库导入。不要手改快照或删除反例。日常检查不依赖兄弟仓和网络。

```sh
bun scripts/native-architecture/snapshot.ts "$DOCS_REPO" "$MERGED_COMMIT"
git diff -- scripts/native-architecture/baseline
bun scripts/native-architecture/check.ts
bin/check --static
```

核对提交、快照及执行脚本的差异后再提交。运行时核对器使用 `--worktree` 读取候选文件，原版核对器默认读取固定历史提交。新增决定优先查阅现有登记及原始测试，缺映射时查明来源，不能推断交给上游。
