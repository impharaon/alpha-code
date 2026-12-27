# CodePuppy 原生桌面架构检查

[四项判据与开发入口](../../AGENTS.md#codepuppy-native-desktop-boundaries) · [接管登记](../../docs/architecture/codepuppy-authority-registry.json)

在仓库根运行 `bun scripts/native-architecture/check.ts`。本仓 [bin/check](../../bin/check) 在静态、PR 和夜间检查中调用相同入口。PR 仍由本地 gate 签发 check。没有原生工程时检查全部 88 条生效接管登记、74 组跨边界契约、68 项路径归属和六层（五层职责 + 零 I/O `codepuppy-contracts` 叶节点）依赖约束，并明确报告缺少原生实现。此项不构成启动或验收迁移的授权。

| 条件 | 自动检查 | 还要验证的行为 |
|---|---|---|
| G1 统一配置 | `LAYER_LAYOUT` 全部 68 项路径归属、`state/ui` 退役、`state/cloud/` 游标收口、静态环境与限额契约、设置分区和初值、提交属主、双用途枚举。非 `codepuppy-storage` 原生源码禁止硬编码受控配置与状态路径字面量 | 两窗、并发、重启、用途隔离（含 `EngineStoragePaths` 隔离）、零副作用读盘、原子提交 |
| G2 唯一决定权 | 对照 10 项唯一权威矩阵与全部 88 条生效接管登记（含 `packages/ui-mac/` 11 条 100% 绑定 Rust 模块），检查角色交叉、重复归属、视图/契约层持写权限及 UI/Feature 混入上游品牌与计费文案 | 原执行边界、单次受控发送、订阅代次栅栏和副作用调用次数 |
| G3 契约标准化 | 按 [74 组契约索引](baseline/contracts.json) 以 TypeScript AST 双向核对 `CONTRACT_ROOTS` 全集零遗漏、`packages.db` 15 张 SQLite 表、4 组恢复表（含 `PreflightBlockReason`），并在 `codepuppy-contracts` 禁止无类型 `serde_json::Value` 与未包裹 `Redacted<T>` 的秘密字段。[wire.ts](wire.ts) 从 `CapabilityRulesDocument` 的 TypeScript 声明重新推导 Rust 类型并逐字节比对，再核对[共享黄金向量](wire/golden-vectors.json)：每个必填字段、封闭取值与未知字段都有样本，结果符合 `STRICT_CLOSED` 或 `POSTEL_READ`，坏帧、重复与乱序修订、本机 KEY 选择保留和歧义发送对账一条不少，TypeScript 的生产解码器结果一致，接受的文档读出后与输入结构相同。Rust 侧的向量测试已登记且默认运行，不得 `#[ignore]`、`#[should_panic]` 或按条件编译；每组向量都要有一条 `assert_eq!`，把向量写明的结果与生产代码的结果相比（[wire-proof.ts](wire-proof.ts)），只读取向量、拿向量比向量或换成同名替身都失败 | [wire.cases.ts](wire.cases.ts) 与 [wire_golden](../../codepuppy-desktop/tests/contracts/wire_golden/mod.rs) 各用本语言的生产代码跑同一份向量，管道帧的引擎一端由 [codepuppy-sidecar-messages.test.ts](../../packages/ui-mac/src/main/codepuppy-sidecar-messages.test.ts) 起真实 node 进程跑。真实调用、二进制流帧背压另行验证 |
| G4 依赖与健壮性检查 | 六层 23 包 DAG、单向 `engine -> [platform, storage]` 适配复用、`Cargo.lock` 传递闭包禁止 UI/Feature 带入 `opencode-kit/runtime/platform/rune-theme-opencode` 且禁止 `codepuppy-contracts` 带入 I/O 库、全部 23 个桌面成员（六层）的传递闭包禁止引擎专用库 `opencode-ai` 并报出最短依赖路径、Rune Git URL/rev 同源 Pin、非 `platform` 禁 `#[cfg(target_os)]`、非适配层禁 `std/tokio::{fs,net,process}` 与生产 `unsafe/unwrap/expect/panic!`、领域与契约层禁环境时钟与主目录直读 | Cargo 实际解析、条件组合、重导出、宏、间接调用、双端构建与虚拟时钟确定性回归 |
| G4 工程来源（ADR-061） | `codepuppy-desktop` 之外的每个 `Cargo.toml` 按（路径，包名）与固定上游 `pins.opencode` 的清单逐项核对：未知清单、上游路径改名、上游包名换路径、逃出工作区的桌面成员均失败并点名清单与包。`codepuppy-engine-native` 须已登记、路径与包名一致，并通过归属与加载方核对。清单见 [upstream-rust-inventory.json](upstream-rust-inventory.json) | 上游保护规则与实际加载方 |
| G5 公开接口与职责边界 | 业务域导出 `Snapshot/Command/DomainError/Ports` 且不互引，[端口目标](baseline/module-standards.json)由使用方定义，其他任何包（含整个 `apps/desktop/src` 与适配器）不另立同名 trait 或声明同一端口方法的 trait；bindings 只翻译快照、记录与动作：对 `codepuppy-storage` 只可引用纯记录类型（枚举、字段全公开的结构体），不得引用存储句柄与读写函数，也不得直接调用写端口；功能只暴露 `ViewProps/FeatureAction/view(&ViewProps) -> Node` 单一入口，公开子模块里的其他页面函数同样算另立入口；应用生产代码不按开发批次（`Wave*`）组织。页面 `ViewProps` 里与 `UserSettingsV1` 同名的开关须能沿局部变量、参数和调用处追到设置服务给出的快照，变量叫什么不作数；读取之前得到的每个值都算，分支、循环里的改写和借出去修改也算。写死的布尔值、默认值、追不到的来源和没人赋值都失败。`application/` 与 `bindings/` 都可以比较或询问领域裁决，都不得自己写出发送前检查、选择失效、恢复动作或设置冲突的裁决，也不得用 `match` 另立恢复表，起了 `type` 别名同样算。用哪个模型只由 `codepuppy-models` 裁决：其他桌面包不得从模型列表里自己取一个、把“新对话默认模型”当模型用，或自己写出一个模型标识。引擎的事件流只有一条：打开、加入和读取它的每个方法各只有一处使用，别处再请求 `api/event` 也算第二条 | 宏展开、动态分派与业务重复 |
| G6 生产装配与能力接线（[ADR-060#boundaries](../../docs/decisions/ADR-060-native-desktop-boundaries.md)） | 从 `bootstrap.rs` 的 `production_host` 出发，沿 `composition/**` 的调用关系逐步求值，直到 `DesktopHost::assemble`：全应用只有一处装配点且在 `composition/` 内，应用窗口只走 Production；[能力接线目标](baseline/capability-wiring.json)的 10 项能力、15 个端口都落到所声明适配包的真实实现。结果为 `None`、只会拒绝的替身、够不到适配器的自有类型或无法追踪的值，均按“文件:行号 + 能力编号”失败。按需启动的引擎处于休眠属正常；Offline、Development、Test 的替身不受此限。行为测试须已登记、不得跳过或按条件编译，且覆盖全部能力 | [production_composition_g6.rs](../../codepuppy-desktop/tests/integration/production_composition_g6.rs) 从真实入口逐项触发能力并核对效果与关联编号，缺陷装配按能力编号被拒；真实钥匙串、网络与引擎进程另行验证 |
| G7 运行时生命周期（[ADR-059#runtime](../../docs/decisions/ADR-059-native-runtime-lifecycle.md)） | 对每个状态、事件与标志求值 `step_runtime_state`，与 24 条状态转换双向核对；15 类资源的名称、共享与作用域，10 条失效轴的名称与处理分支，13 项每轮必须为零的计数，均与运行时输入逐项一致。生命周期测试须已登记、不得跳过或按条件编译，且能从测试函数追到每条轴、每项计数和三份清单 | [runtime_lifecycle_g7.rs](../../codepuppy-desktop/tests/integration/runtime_lifecycle_g7.rs) 用手动时钟与计数适配器决定每次交错：空闲插件零成本、单飞与租约、唯一等待者取消、停止超时隔离、账号切换与外部实例只断开；故意破坏的运行按项名被拒 |
| G8 产品入口（[ADR-063#entry](../../docs/decisions/ADR-063-agent-instructions-and-ownership.md)、[ADR-057#ui](../../docs/decisions/ADR-057-headless-design-system-and-ratchet-gate.md)） | 七个页面（账号、模型、对话、工作区、定制中心、自动化、设置）从控件到效果逐段核对：`view` 画出的每个命令都由本页 `intent_action` 接收，每个 `FeatureAction` 及其内嵌动作都有控件或按键提出，应用里有真正执行它的分支。空的 `Ok(())` 与 `HostError::NotConnected` 不算执行，动作里的选项同样如此；拒绝不属于本页的命令不受此限。每个 `Surface` 只画本页的 `view`，按下只交给本页的 `<area>_intent`。页面由带键的 `Node` 组成，文本框以 Rune 的 `text_input` 发布给读屏。每处可编辑的文本都接收字符键、输入法预编辑与上屏，途中不读写文件、不联网。测试目标须已登记并默认运行，不得跳过、按条件编译或在测试里提前 `return`。12 项证明（七个入口、中文输入法、键盘与读屏、窗口隔离、故障反馈、HC-05 完整流程）各有一个自带断言的测试：入口测试以 `the_<area>_entry_` 命名，打开并操作本页；HC-05 写在入口目标里，或写成已登记的场景 `hc05_full_journey`。没有入口的旧动作列在 `UNOFFERED`，重新启用时须移出。违反时按“文件:行号 + 规则”失败 | [c5_product_entrypoints_g8.rs](../../codepuppy-desktop/tests/integration/c5_product_entrypoints_g8.rs) 在 Production 装配与真实无界面窗口上走通七个入口，[hc05_full_journey.rs](../../codepuppy-desktop/tests/scenarios/hc05_full_journey.rs) 走通一次完整的用户流程。引擎、平台与目录由本机服务应答，真机窗口、系统读屏和真实账户另行验证 |
| G9 Rust 来源与模型出口（[ADR-061#rust](../../docs/decisions/ADR-061-rust-workspace-ownership.md)、[ADR-037#switch](../../docs/decisions/ADR-037-engine-generation-switch-is-its-own-change.md)） | OpenCode 与 Rune 各只有一个固定版本。每个 `Cargo.toml` 归入桌面、上游、引擎原生三类之一，23 个桌面包都不声明也不间接链接引擎专用库。桌面源码不按名加载动态库，非测试代码不出现模型调用路径。引擎原生模块只有登记的这一对路径与包名，归本仓所有，由受管引擎的一个文件打开，只经引擎构建脚本里的插件进入产物；未登记时它不得存在。[T12 回执](../../docs/verification/2026-12-24-t12-rust-ai-sdk-engine/t12-evidence.json)须由现在的适配层、crate 与脚本写成，三条线路的每个回合请求次数准确，六个切换轴都有反例，不含凭据，不得声称生产已切换。[rust-workspaces.json](baseline/rust-workspaces.json) 的每个反例都有失败样本 | 请求与取消由 [verify-t12.ts](../native-sdk-probe/verify-t12.ts) 在两份受管引擎上测量。运行时拼出的路径和 Windows 另行验证 |
| G10 候选包（[ADR-059#runtime](../../docs/decisions/ADR-059-native-runtime-lifecycle.md)、[ADR-060#boundaries](../../docs/decisions/ADR-060-native-desktop-boundaries.md)） | 打包测试目标已登记且默认运行，6 项证明各有自己的断言。[candidate.ts](../native-package/candidate.ts) 的规则拒绝 18 种 Electron、开发机、私钥与令牌或来历不明的内容，以及缺件、链接和不能在 arm64 上运行的程序，应用标识、数据根与引擎目录同原生代码一致。构建与校验脚本仍调用这些规则。已提交的发布清单、签名、更新源与 SBOM 逐字节核对，只被测试密钥接受。旧版升级的记录必须是同一个候选包，旧数据没有变化。平台结论只能依据本平台主机的事实，任何残留进程即失败，macOS 的结果不能用于 Windows | [prove-candidates.ts](../native-package/prove-candidates.ts) 一条命令构建、运行、升级和测量真实候选包，全部通过才更新记录。签名、公证、安装与 Windows 设备另行验证 |
| G11 决策引用（[ADR-062#governance](../../docs/decisions/ADR-062-decision-lifecycle.md)） | `codepuppy-desktop` 与 `scripts/native-*` 的全部文本文件，不分语言，以及 `docs/verification` 里当期的原生验证记录，其中每处决策编号都须对原生范围有效。记录按归属发现，与日期无关：front matter 写 `scope: native`（或 `shared`）就会被读取。内容提到原生源码、脚本或规格却没有写归属的，按名字报错；写了其他归属的照样读取。记录目录由它的 README.md 说明归属，没有 README.md 或只有旧 README.md 的目录里每个文件各自说明。说不清归属的按名字报错。`status: superseded` 的记录保留当时的引用，不作当前依据；原生桌面之前的旧文件（[封闭名单](records-before-native.json)，逐个文件列出）可以不说明归属，放到它们旁边的新文件不行，名单也由固定摘要锁住，不能再加。按 [登记表](../../docs/decisions/adr-registry.json) 拒绝已取代、提案、试验、已退役条款和未登记的外部编号。部分生效的决策要带条款键，其他范围的条款要写明范围，例如 `engine:ADR-045#injection`。判定与 `scripts/adr.py` 相同，测试逐条款比对两者结论 | 引用的条款是否真能支持所述约束 |
| 原生测试样本 | [samples.ts](samples.ts) 逐个核对 [tests/samples](../../codepuppy-desktop/tests/samples) 里取自别处的文件：`sources.json` 写明仓库、提交、路径和 SHA-256，多一个、少一个或内容不同都报错。原生源码与生成脚本里不得有指向旧端 `packages/ui-mac` 的路径 | 没有 `packages/ui-mac` 的树里，原生工程仍能编译全部测试，本目录的 `gates.fast.test.ts` 与 `gates.test.ts` 照常运行。与旧端的对照（T24、发送与选择规则、更新源）是旧端自己的测试 `packages/ui-mac/src/main/native-architecture.test.ts` |
| T08 共享插件包（AC-14、AC-17） | [t08-consumers.ts](t08-consumers.ts) 从语料重新读出[回执](../../docs/verification/2026-12-23-t08-shared-package-parity/README.md)的摘要、份数与差异，把三个消费者的结论分开：内核与 Rust 桌面核对整份语料，只有 10 处具名差异；引擎 `ext` 的快照读取器只核对 22 份有效定义和 6 份畸形定义，跳过 3 份、读入 3 份。结论是数据：回执的 `consumers` 与语料算出的逐项相同，说明页的结论一节由它生成并逐字核对。6 份畸形定义的名称与内容由检查自己固定，不取自回执。说明页和回执的其余文字不由词表判断，改动后须有人读过并更新 `READ_AS` 才能通过 | [t08-reader.cases.ts](t08-reader.cases.ts) 用真实的快照读取器重放那 28 份定义。另两者由各自的语料测试核对 |
| T24 能力对照（AC-17、AC-18、EP-14） | [t24-parity-manifest.json](t24-parity-manifest.json) 逐项说明旧端的每个页面、IPC 名称、菜单与快捷键、系统回调和 11 组上游组件在原生端由什么承担、缺什么，以及 88 项生效决定的原生证明。[verify-t24-parity.ts](verify-t24-parity.ts) 从现行源码读出全部分母，核对每个 Rust 符号和测试确实存在（TypeScript 测试由 [ts-tests.ts](ts-tests.ts) 按语法树读出实际注册的用例）。每一项用 `provenBy` 指明证明它的那一条测试，级别不得高于这条测试能证明的范围，同时引用的其他测试不能抬高级别。⑥、⑦ 必须由在候选包上的运行证明。条目所依据的用例（包括每项决定在登记册里的证明）要在这份候选包的记录里确实跑过并通过，才计入汇总；改名、被跳过或没有跑过即失败并点名。候选包的构建输入（[inputs.ts](../native-package/inputs.ts)，按内容比较）与当前源码有一处不同，或记录属于另一个构建，条目就读作 `not proven on this candidate`，不计入。各份运行回执、包内运行时清单和报告须在平台、引擎、构建标识、SDK 模式、提交和包摘要上完全一致，报告里重复的数字只取自 G10 核对的那一份测量。同一提交重新构建的包是另一个包，不沿用旧包的运行和测量。[t24-bindings.ts](t24-bindings.ts) 写明每一项由哪个动作承担、归定义这个动作的哪个 crate、证明它的测试里必须依次出现哪些语句、其他测试要说到什么词、有几个通道没有承接、必须给出哪些理由，清单与它不一致即失败；上游组件须由自己的清单文件证明。随后逐项删除或改坏清单，每次都必须失败并点名。产品源码在候选包之后继续前进不算错误，检查会打印有多少条目没有在这份候选包上证明。没有历史提交的浅克隆跳过与旧提交的比对，其余照常。不得引用已被取代的记录 | [t24-parity.cases.ts](t24-parity.cases.ts) 在测试门里运行同一批反例，并把同一类里任意两项的每个字段逐一对调，两项没有都被点名就算失败（只有所引的源码、符号和测试可能同时支持两项，点名一项即可）；还会清空每一项的每个必填列表，并逐级抬高每一项的级别。这些反例要读历史和源码，属于集成层。清单里写明的缺口仍是缺口，候选包本身由 [verify-t22-t25.ts](../native-package/verify-t22-t25.ts) 与 [verify-candidate.ts](../native-package/verify-candidate.ts) 运行，其余用例由 [verify-cases.ts](../native-package/verify-cases.ts) 运行 |

在仓库根执行 `python3 scripts/adr.py --scope native --scope engine`。需要精确判断时加 `--require ADR-060#boundaries`。按编号在[决定索引](../../docs/decisions/adr-registry.json)查源路径。执行 `bun scripts/native-architecture/impact.ts --port codepuppy-settings::Ports::commit_document --compact` 获取定义、调用、差异和测试命令。移除 `--compact` 能展开完整证据。模块、差异查询加该选项仅压缩 JSON 排版。

门禁不写死记录的日期或文件夹。T08、T12、候选包、T22、T24、T25 的回执由 [records.ts](records.ts) 按文件名查找，取唯一一份写着 `scope: native` 且没有被取代的记录。新记录接替旧记录时，旧的改为 `status: superseded`；两份同时有效、一份都没有或没写归属都失败。

G4 R5 负责包与基础 I/O 限制。G5 按 Rust 引用核对 `apps/desktop/src/application.rs` 及 `application/` 生产代码中的别名和直接引用，复用 G4 的 std、tokio 模块判据，按 architecture.json 的 io_only_external_crates 补查 reqwest、rusqlite 等外部库引用。保留端口调用、适配器数据类型和测试代码。[g5-policy.ts](g5-policy.ts) 按裁决类型的取值识别应用层与绑定层自行裁决，换用其他类型重写的同一业务规则仍须人工审查。[g5-host.ts](g5-host.ts) 按 `use_cases!` 清单核对宿主：整个 `HostCore` 不得交给任何回执、闭包、别名、辅助函数或重导出；一个用例的状态只能在它自己的模块里写。经锁共享的服务（例如扩展宿主）仍须人工审查。[g5-owners.ts](g5-owners.ts) 核对默认模型与事件流的唯一属主，按类型、端口、方法和请求路径识别，不看函数或文件叫什么；[rust-types.ts](rust-types.ts) 为它沿局部变量、闭包、辅助函数、别名、再导出、宏和条件编译推出值的类型。显示默认值、列出全部模型、按给定的模型或用户点中的行查找都不算自选。模型的来源或事件流的接收者推不出类型时按违反报告，属主的类型或方法改名后也会失败。`codepuppy-models` 与 `codepuppy-engine` 内部怎样选、怎样登记模型不在这条规则内，由各自的测试证明。

原生检查针对自有 `codepuppy-desktop`。工作区之外的 `Cargo.toml` 不再按目录前缀放行，只有与固定上游清单完全一致的（路径，包名）才能通过。G1–G11、T08 与 T24 随 `bun scripts/native-architecture/check.ts` 默认一并执行。其中 G9、G10 核对已提交的回执与证据，不会重跑探针或候选包。静态检查只识别声明、锁文件闭包、源码模式与 G6/G7 能追踪的取值，读不懂的写法按未证明处理并失败，无法单独证明运行路径均合规；后续样板与迁移任务仍须提交真实运行正反证据。

## 影响范围查询

按需从 Cargo 清单（有 cargo 时与 `cargo metadata --no-deps` 交叉核对）、Rust 源码（定义、导入、实现与调用）、`architecture.json`、`contracts.json`、`module-standards.json` 与 `capability-wiring.json` 派生，不维护手写的使用者清单：

```sh
bun scripts/native-architecture/impact.ts --port codepuppy-settings::Ports::commit_document
bun scripts/native-architecture/impact.ts --module codepuppy-settings
bun scripts/native-architecture/impact.ts --diff <git-ref>
```

`--port` 给出定义者、使用者、提供者与装配方、允许依赖、受影响契约与测试目标、回退验证范围和原始依据，并把登记目标与源码观测分开列出差异。经 `super::`/`crate::`、通配或其他包再导出的名字按定义处归属；文件没有写出端口名、只有同名方法调用时列入 `consumer.unresolved` 与差异 `consumer-unresolved`，供人工核对，不静默丢弃。`--diff` 判定私有重排（只需本包测试，无需架构决定）、公开接口变化或依赖图变化（需要架构决定）。`review` 与判定类别相互独立：有公开接口变化就列出使用者、错误分支与黄金样本，有依赖图变化就列出依赖图，两者可同时出现。输出均为 JSON，携带输入版本和源码位置。

## 更新基线

[锁文件](baseline/source.lock.json) 记录协调仓库的已合并提交和十二个文件的摘要：五个原始规则输入、四个运行时输入和三个架构输入（设计 §6.8）。baseline 只存来源快照。原始规则或接口变动时先核对业务依据和行为证据，更新来源，合并后从本地仓库导入。不要手改快照或删除反例。日常检查不依赖兄弟仓和网络。

```sh
bun scripts/native-architecture/snapshot.ts "$DOCS_REPO" "$MERGED_COMMIT"
git diff -- scripts/native-architecture/baseline
bun scripts/native-architecture/check.ts
bin/check --static
```

`CapabilityRulesDocument` 的 TypeScript 声明变化时运行 `bun scripts/native-architecture/wire.ts --write` 重新生成 Rust 类型，并为新增的字段和取值补上黄金向量。

`pins.opencode` 变化时用 `bun scripts/native-architecture/upstream-inventory.ts` 从固定上游提交重新生成清单。本地有该提交时，检查会重新派生并逐项比对，手改清单会失败。核对提交、快照及执行脚本的差异后再提交。运行时核对器使用 `--worktree` 读取候选文件，原版核对器默认读取固定历史提交。新增生产者 Wire Schema 或 `LAYER_LAYOUT` 路径必须同步在契约索引与归属表中登记，否则门禁直接失败关闭。

## G12 验收证据

静态入口执行 [G12](g12.ts) 的正反例。PR 测试另核对每次运行的文件与摘要。参见[采集与复验](../native-package/evidence/README.md)。不修改 G1–G11 和双端候选验收前置条件。
