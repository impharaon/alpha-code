---
id: PLAN-document-output-quality
title: 文档产出质量实施计划
summary: 列出八个交付切片，细化前三片的技能许可、制作环境与模板、LibreOffice 准备及固定文件接入。
kind: plan
status: active
spec: SPEC-document-output-quality
design: DESIGN-document-output-quality
owners: [owner]
last_reviewed: 2026-11-27
---

# PLAN-document-output-quality｜文档产出质量实施计划

本计划消费 [spec v1](spec.md) 和 [frozen design](design.md)，实施归属 [#1761](https://github.com/impharaon/alpha-code/issues/1761)。起草轮为 PLAN，只细化首片；后续切片在实施前追加各自的文件、顺序、风险与证明。这里的 AC 是切片贡献范围，不表示该片单独完成整条验收。

## 交付切片

| 顺序 | 切片名称 | AC / 设计落点 | 前序与集成依赖 |
| --- | --- | --- | --- |
| 1 | 固定技能快照与许可资产 | AC-01..04、14 的技能基础；§4.1、§6 R1/R6 | 可独立准备；详细计划见下节 |
| 2 | 随包制作环境、中文字体与模板 | AC-01..04、08、09、12、14、15；§4.1/4.2、R2/R6 | 消费片 1；消费 #1760 的 DOC-NODE-v2；包含 Office Python 的 win32-x64 构建与入口 |
| 3 | LibreOffice 准备与固定文件接入 | AC-06、08、09、10、13、14、15；§4.3、R3 | 消费片 2 的字体及 #1760 的固定文件端口；真实发布资产与香港入口是集成依赖 |
| 4 | 文档渲染、共享回执与产物面板 | AC-04、05、06、08、10、13；§4.4/4.8、R4/R5/R12 | 消费片 2/3；Excel 的重算接线随片 5 完成；覆盖工作根、watcher 与现有预览隔离的共用权威 |
| 5 | Excel 操作、保真重算与透视刷新 | AC-03、07、11；§4.6/4.7、R9..R11 | 消费片 2/3/4；同一 OfficeExcel 模块同时服务技能脚本与连接器 |
| 6 | 逐页自检、一轮修正与就绪补查 | AC-05、06、09、10、13；§4.5/4.8、R7/R8 | 消费片 4/5、现有 Read/云识图和 session.synthetic；含跨桥 admission 与恢复证据 |
| 7 | 默认制作入口、旧 writer 消费者与目录集成 | AC-01..05、09、11、12、14；§4.1/4.8、R12 | 消费片 1..6；同步 office-docs 总入口、工具文案、构建烟测及旧行为测试；目录快照等待 alpha-web 生产者 |
| 8 | 真引擎与双平台安装包验收 | AC-01..15；§1、§5、§8、§10 | 消费前七片及真实目录/发行资产；darwin-arm64 先验，win32-x64 在其发布前补齐，不能以 mac 结果代证 |

以上是同一仓库内的实施顺序，不建立新的跨仓 Task 或本地状态清单。第一片先准备可追溯的技能材料；默认制作入口及四个 writer 的消费者在片 7 一起切换，最终状态按设计验收，不添加旧 writer 别名或兼容路径。

### 外部及其它拥有者的交付依赖

| 拥有者 | 消费内容 / 版本 | 依赖边界 |
| --- | --- | --- |
| #1760 启动器 | [connector-launchers frozen design](../connector-launchers/design.md) @ `f7424aa45225a6d02d1958f4b4f72d247f99acc4`，DOC-NODE-v2 与固定文件公共口；继承文档设计 §1/§8 的回执 | 文档只消费现有两平台的 Node、bootstrap 读取面、固定文件获取及失败呈现。冻结设计不代表运行实现已经交付；片 2/3 集成时核对实际符号，不另带 Node 或下载器 |
| #1760 retry 集成 | A3：现有 `runtime.retry()` → #1760 生产 retry action | 拥有者 #1760；本票 retry 已接受，生产 action 接线随 #1760 集成交付，不新增本票接口 |
| alpha-web catalog-src 生产者 | 文档设计 §8 的四条 Office tools/描述、Excel 新字节 re-intake、artifactDigest 与 guard 锚点 | 本仓交付新 server/来源材料后由该仓发布；片 7 只运行既有同步器消费生成快照与锁。本轮及后续本仓实施都不改另一仓源，不手编桌面快照 |
| LibreOffice 发行资产生产者、国内固定文件入口拥有者 | 文档设计 §4.3/§8 的实际原字节副本、源码/许可材料、完整 pin 与对应 relay 快照 | 发布和部署由调度方安排；片 3 不能虚构可取 URL、复制下载机制或临时绕过固定清单。AC-09 的北京/本机下载证据在真实入口就绪后取得 |
| 调度方 / 受保护规则拥有者 | 文档设计 §4.1/§10 指出的 ADR-014 决策 5 精确修订 | 该已知冲突沿原保护资产流程处理；第一片不改 `.claude/rules/`，不扩展到相邻规则维护 |

AC-01..03 的九次默认模型测量沿 spec「待决」中已有的总额 50 元授权，在片 8 的执行交接中记录实际费用和独立成品；本轮没有付费调用。真实样例、对照臂和逐项核对材料沿设计 §1 的 pilot 来源复用，不手造另一套“等效需求”。其它真引擎、断网截图、卡死/断流及真包测量也留给片 8 或相应片的明确执行 brief，不进入普通 PR 测试层。

## 切片一：固定技能快照与许可资产

- 依据：[spec v1](spec.md) @ `31cd182e09710b603721c6f44d471b01289dd951`，AC-01..04 的技能来源与 AC-14 的 Anthropic 许可/排除部分；[design](design.md) @ `7d1c4fdb55cc388af1fc7069249ec3d449641a60` §4.1、§6 R1/R6、§10 R1-5 及许可处置；Issue #1761。其余字体、npm/Python、PDFium、社区 Excel 和 LO 的许可随各自资产片补齐。
- 核对：`439a730bcc` · Claude Opus 5.5（orchestrator）· 通过。恢复 brief `Phase: IMPLEMENT` 接受八片及其 AC/外部依赖，首片以真实打包路径发现、许可/排除材料及删除后变红证明；冻结决定未变。ADR-014 决策 5 修订仍归调度方。

### 改动

以下路径均相对仓库根；`<skill>` 在本表只指 docx、xlsx、pptx、pdf、frontend-design、canvas-design、theme-factory 七个来源目录。技能名、运行入口和许可边界直接引用设计 §4.1，不另定义一份。

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/resources/factory-skills/office-docs/<skill>/SKILL.md`（新增） | 从固定源逐份适配制作指导及相互引用；保留制作知识，按设计接到 DocumentEnvironment、OfficeExcel、document.render/check 与现有 Read/识图，去掉不适用的安装/运行假设。正文按仓库 agent-facing 约定用英文，用户说明沿现有中文文案 |
| `packages/ui-mac/resources/factory-skills/office-docs/<skill>/**`（新增的参考、必要脚本及 `LICENSE.txt`/已有 NOTICE） | 仅纳入实际制作/编辑路径需要且许可明确的文件；关联脚本同步适配。被排除的 XSD、字体和演示文件不进入任何随包副本；保留的检查入口做实际支持的结构检查，不误报 XSD 校验成功。所有改编文件注明来源、日期及修改 |
| `packages/ui-mac/resources/factory-skills/office-docs/WORKFLOW.md`（新增） | 七份技能共同引用的应用执行指引；集中记录冻结入口的使用方法，避免七份正文各维护一套运行/自检说明 |
| `packages/ui-mac/resources/factory-skills/office-docs/document-skills.lock.json`（新增） | 本组固定材料的来源记录：源 SHA、源路径/摘要、产出路径/摘要、适配说明及排除原因。由固定 Git tree 与实际文件计算，不从工作目录的未跟踪缓存取样，不生成虚构摘要；它不是另一套技能发现表 |
| `packages/ui-mac/resources/NOTICE.txt` | 在既有随包署名清单中增加这七份技能的来源、Apache-2.0 许可位置和适配说明 |
| `packages/ui-mac/src/main/factory-skills.test.ts` | 在已有真实 SkillScan 和打包资源复制用例旁补本组嵌套技能的 dev/packaged 发现、名称唯一性、来源摘要与许可/排除文件的资产验证；复用 setup，不新建票号测试文件 |
| `docs/specs/document-output-quality/plan.md` | 首个实施提交填核对回执；必要偏离与对应实现同提交记录 |

现有 `factorySkillSources` 已含 office-docs，`reconcileFactorySkills` 已收集嵌套入口，`electron-builder.config.ts` 已整目录复制 factory-skills 和 NOTICE；本片通过真实复制/扫描验证这些路径，不新增技能注册机制或无必要的打包配置改动。父级 `office-docs/SKILL.md` 的总路由与绑定旧 writer 的测试到片 7 同步替换。

### 顺序

1. **来源与分发资产提交**：从设计 F-03 的 Git 提交 `e4bb5d960d87126ff3b3a8af1a104b7db67560ba` 读取 tracked files。可复用本机 pilot clone，但先核对对象 SHA；若需重取，仅在临时目录取该固定源。逐文件生成来源记录、保留许可证、写署名；不把原始整仓或被排除文件拷入 resources。先核实际分发文件及摘要，再提交资产和 NOTICE。
2. **技能适配与装载证明提交**：完成七份正文、被调用参考/脚本和内部路径适配，同步产出摘要。用现有 `getConfig(...).extraResources` 规则复制到临时 resources，再走 `factorySkillSources → reconcileFactorySkills → SkillScan`；验证七个设计规定的名字都可被引擎发现，且没有覆盖目录技能原名。被引用的本地资源逐一核实；没有随包支持的上游工具引用改到设计已指定的入口，不引入额外依赖。
3. **一次收尾核验**：先针对新增用例名迭代，再把 `factory-skills.test.ts` 全文件跑一次；返回前只跑下面列出的较宽相关集合一次。检视 diff、来源/分发目录和文档链接，提交所有本片变更及偏离。若第 1 步已改到同一测试文件，其步末也按该步的变更跑一次；不为纯资产复制增加文案/标题计数测试。

相关命令均从 `packages/ui-mac` 执行：

```sh
bun test src/main/factory-skills.test.ts -t 'document skill assets'
bun test src/main/factory-skills.test.ts
bun test src/main/codepuppy-factory-skill-hygiene.test.ts src/main/codepuppy-skill-packaging-census.test.ts src/main/old-name-scan.test.ts
```

新增用例组采用上面的 `document skill assets` 名字。较宽集合来源是对 factory-skills/office-docs 的实际文件消费者搜索；本片不改生产 TS 导出。若修改了测试 TS，补 `bun typecheck`，不直接跑 tsc。不改不适用于本片的旧 writer 断言；到片 7 替换行为时与实现一同变更。上述均为文件级相关检查，不调用包级 `bun test`、`bin/check` 或 gate。

### 风险

- **固定源里包含不能分发或不能执行的材料**：以 Git tree 而非工作目录遍历为起点。PLAN 只读盘点为 282 个 tracked 文件，按设计的三类排除后最多 83 个候选、730,936 B，尚未裁去不使用的脚本；这只是工作量依据，不是文件数/体积限制。来源记录逐项解释最终选取，检查暂存包里也没有排除文件。
- **适配删掉了必要链接或隐藏运行假设**：除了解析 SKILL frontmatter，人工核对每种格式的制作/编辑路径和实际本地引用；使用的脚本必须同步适配。第一片只能证明材料与装载，生成和视觉质量仍由后续真引擎验收，不能以关键词断言代证。
- **嵌套发现与可安装同名技能冲突**：沿设计 §10 R1-5 的命名，在临时 dev/packaged 树调用真实 SkillScan；不新增顶层 FACTORY_SKILL_IDS 或覆盖用户安装内容。涉及字体/模板的实际资源、Word 图表导出和 Excel 共用编辑入口，要等片 2/4/5 的能力就绪后在片 7 接通。
- **依赖尚未交付**：第一片不创建 DocumentHost 的替身实现，也不宣称 #1760/LO 已可运行。后续接线发现冻结端口不足时，按 brief 返回 `SEAM-CHANGE-NEEDED`；不在本片重设计。

### 证明

| AC / 本片范围 | 测试/证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| AC-01..04：技能可以从正式随包路径装载 | `factory-skills.test.ts` 的 `document skill assets` 用例，经 dev 与真实 extraResources 复制树调用 SkillScan；逐一核对解析出的固定技能名与文件 | 少一份资源、嵌套路径漏注入或 frontmatter 名冲突时，真实发现结果缺项/冲突；这不证明默认模型的分数或生成成品质量 |
| AC-14：Anthropic 许可、署名及排除边界 | 同组资产用例从复制后的资源树读许可证并核对来源记录的实际产出摘要、NOTICE 指向和排除文件缺席；一次性将来源摘要与固定上游 Git blobs 比对，记录命令/输出 | 删除许可/署名、遗漏适配文件或夹入任一被排除标准文件会失败；源摘要与真实固定源不符也会被一次比对发现。LO 等许可及最终安装包清单在对应后续片验 |
| AC-01..04、14：材料完整且不引入原名冲突 | 一次性检查七份正文及引用资源的实际文件；`python3 scripts/check-doc-links.py` 显式传入新增/修改 Markdown（在仓库根运行），加现有技能 hygiene/census 检查 | 引用缺文件、许可链接悬空或发现路径不可达会报错；语义适配以人工逐份检查记录，不能以标题/词句计数宣称能力通过 |

PLAN 起草轮只做文档合同、链接和 diff 检查，并按当轮“commit only plan.md”的范围把索引同步交调度方。本次仅实施切片一；AC-01..15 的整条运行/安装包验收仍属后续切片。

切片一实施核验（2026-11-26，Codex / GPT-6）：`factory-skills.test.ts -t "document skill assets"` 为 2 PASS，文件级收尾为 27 PASS；计划列出的 hygiene/census/旧名三个文件合跑 48 PASS；`bun typecheck` exit 0。五项一次性删除/注入反例各令定向两用例变红（exit 1）：缺 docx 技能、缺 docx 许可证、移除新署名、夹入固定源的 `schemas/mce/mc.xsd`、移除生产 `nestedSkillDirs` 注入；逐项恢复后才跑上述最终绿色检查。命令/失败输出在本轮工具回执，临时驱动和日志为 `/tmp/alpha-1761-removal-arms.py` 与 `/tmp/alpha-1761-arm-*.log`，不加入常驻套件。

固定 Git tree 的 282 个 blob 经 `git show e4bb5d960d87126ff3b3a8af1a104b7db67560ba:<sourcePath>` 逐项比对锁中 SHA-256：25 个保留并适配、257 个逐项排除；七份 LICENSE 原字节不变。一次性 `node /tmp/alpha-1761-theme-probe/probe.cjs <repo-root>` 使用实际 PptxGenJS 4.0.1 输出验证主题脚本：12 个色槽及中文/XML转义名称正确，其它 ZIP parts 原样保留，非法主题拒绝且文件摘要不变（3 项通过）；产物 `/tmp/alpha-1761-theme-probe/themed.pptx` SHA-256 `eb4b113ad1763cf1a9c9227ef1f9e4276f88286ff1e980286e86291aae8c0537`。这些检查不代表模型质量或视觉自检已通过。

### 偏离记录

2026-11-26 · 步骤 1/2 的材料与适配合为首个资产提交，再提交发现/分发验证；避免把原名冲突、安装假设或悬空 helper 引用的原稿暴露给嵌套发现。新增同目录 `WORKFLOW.md` 集中七技能的共用执行指引；保留脚本仅为适配后的 `pptx/scripts/apply_theme.cjs`，其余按实际未使用路径逐文件记录排除。无冻结契约变更。资产提交 `91aabeab39`。

## 切片二：随包制作环境、中文字体与模板

- 依据：[spec v1](spec.md) @ `31cd182e09710b603721c6f44d471b01289dd951`，AC-01..04、08、09、12、14、15 的资源/制作基础；[design](design.md) @ `7d1c4fdb55cc388af1fc7069249ec3d449641a60` §4.1/4.2、§6 R2/R6、§8/§10；[connector-launchers frozen design](../connector-launchers/design.md) @ `f7424aa45225a6d02d1958f4b4f72d247f99acc4` 的 v2 §4.1 / DOC-NODE-v2。切片一 `91aabeab39`、`7c739dc021` 已由 Claude Opus 5.5（orchestrator）接受；继承其来源、许可与发现结论。
- 核对：`7569b9dfe8` · Claude Opus 5.5（orchestrator）· 通过。恢复 brief `Phase: IMPLEMENT` 接受文件、顺序、风险与逐 AC 证明；#1760 接线、Windows 实机和 LO 字体渲染继续 pending。Node 接收启动器提供的入口，v2.1 token 细节留集成，不另造路径约定。

本片交付可供制作使用的资源树、构建来源与资源路径解析，不接通默认生成/自检流程。实际依据为当前 `build-office-runtime.ts` 的 mac-only 安装/验证、`office-runtime.lock` 的 CPython 3.11.15 与两份 mac 架构锁、`electron-builder.config.ts` 的 darwin-only Office 复制规则。沿用这些构建与打包拥有者补 Windows，不新建 Office Python 或 Node 的平行环境。既有普通读工具在本片仍可使用，旧 writer 删除及其烟测转换仍在片 7 同步完成。

### 改动

所有路径相对仓库根。新构建资源归 ui-mac 随包资产；新增路径解析文件归已有 main 资源责任，不让 util/ext 反向依赖 main。

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/resources/office-runtime/requirements.in`、`office-runtime.lock`、`requirements-arm64.lock`；新增 `requirements-win32-x64.lock` | 在原有 Python 锁中补设计指定的 PDFium、Pydantic 及真实依赖闭包；Office CPython 仍为 3.11.15，补 win32-x64 官方发行身份。依赖边按对应目标的实际 METADATA/marker 生成，不能把 mac 的图当 Windows 的图 |
| `packages/ui-mac/resources/office-runtime/requirements-x64.lock` | 移除不再属于发行范围的 Intel Mac 锁及 Office 构建中的引用；不改其它功能使用的通用 x64 架构解析 |
| `packages/ui-mac/scripts/build-office-runtime.ts` | 扩充现有构建入口的目标选择、归档布局、解释器/stdlib/site-packages 定位、安装/裁剪/校验及 Windows `.pyd` 导入；保留原锁闭包、版本、哈希、实际导入与四格式读回证据。制作阶段新增能力的烟测不依赖未实现的 OfficeExcel，不提前删旧 writer |
| `packages/ui-mac/resources/document-assets/package.json`、`package-lock.json`（新增） | 仅 docx 9.16.0、pptxgenjs 4.0.1 及其实际 npm 闭包的构建锁；由真实 npm 元数据生成 integrity，不改根工作区依赖或引入在线执行链 |
| `packages/ui-mac/resources/document-assets/fonts.lock.json`、`build-requirements.in`、`build-requirements.lock`（新增） | 官方 noto-cjk 源提交/两套变量 TTF 的路径、原字节摘要与 OFL/版权对应；记录 400/700 实例、FontTools 构建版本/哈希、生成字体摘要及命名说明。值从实际来源和构建取得，不复制设计里的示例值作锁 |
| `packages/ui-mac/scripts/build-document-assets.ts`（新增） | 构建文档 npm 闭包、静态中文字体和模板，核对分发许可并生成实际资产清单。复用现有构建获取/校验能力和包管理器，新增代码不另实现下载、续传或回退器。产物进入忽略的 `native/document-assets/build/`；锁与生成来源入库，node_modules、字体二进制及构建缓存不入库 |
| `packages/ui-mac/scripts/build-document-templates.py`（新增） | 用随包 Office 库生成应用原创的中文报告 docx、分析 xlsx、汇报 pptx；分别写实际样式/页设置、数字格式/冻结/打印设置、主题/母版/布局及自定义来源/版本属性。生成后解析原生容器核实，模板不是固定业务内容的最终样例 |
| `packages/ui-mac/src/main/document-resources.ts`、`document-resources.test.ts`（新增） | 一个资源解析入口从 resourcesRoot、目标和实际资产清单给出 Office Python、nodeModules、skills、fonts、templates 的真实路径/身份；dev 与 packaged 共用。测试真实资源复制、解析和缺文件/摘要错误，不建立第二份 Node 资产表或假 DocumentHost |
| `packages/ui-mac/scripts/target-arch.ts`、`prebuild.ts`、`packages/ui-mac/electron-builder.config.ts`、`packages/ui-mac/.gitignore` | 在已有构建/包装链中接入文档资产，Office 复制扩到 win32-x64，验证解释器/PDFium 等原生文件的对应目标；保持 Node 签名与归档形态归 #1760。只增本片产物忽略路径，不改 gate |
| `packages/ui-mac/src/main/office-runtime-lock.test.ts`、`mac-target-arch.test.ts`、`factory-skills.test.ts` | 更新已被新事实替换的五个顶层包/两份 mac 锁/mac-only 复制断言；新增当前模块的闭包、目标和真实资源复制验证。第一片摘要锁仍只拥有技能来源，不把字体/npm 的另一个锁塞进去 |
| `packages/ui-mac/src/main/fixtures/document-assets/**`、`fixtures/office-python-*.header.bin`、`fixtures/office-python-LICENSE.txt`（新增） | 由实际产物取得的三模板、四份小型真实字体子集、npm 原始元数据/许可和解释器头部；provenance 记录原摘要、子集字符及生成器摘要。只供资源解析/哈希测试，不把头部或小子集计为完整执行/字形覆盖证明 |
| `packages/ui-mac/resources/NOTICE.txt` 与构建产物的许可目录/来源清单 | 保留实际分发的 npm、Python、PDFium 依赖及 OFL 原文/版权和字体修改说明；署名位置沿既有随包清单，不新增页面。LO 许可材料仍随片 3 的发行资产交付 |
| `docs/specs/document-output-quality/plan.md` | 填核对回执、实施证据与必要偏离；不改冻结 spec/design 或受保护 ADR-014 |

资源解析入口供片 4 的 DocumentHost.environment 消费；Windows 连接器命令/安全校验等现有消费者在片 7 接线时使用这同一结果，不在它们旁边新增第五份 `python.exe` 路径拼接，也不在本片重构全部命令历史逻辑。构建烟测在本片仍走原 reader 读回；片 7 删除 writer 时，沿 §4.8 改用制作库/OfficeExcel 生成再 stdio reader 读回。

### 顺序

1. **Python 两平台锁与构建提交**：先从官方发行/真实 wheels 取得 Windows CPython、PDFium 及新增依赖的锁实值，记录命令和来源；扩充原 builder 与其锁测试，再更新 Office 的目标校验/复制输入。当前 Mac 执行 darwin-arm64 构建和真实导入、四格式烟测；Windows 先核真实归档/wheel 的身份、布局和元数据，执行证据明确 pending。不能把 Mac 上读取 PE 文件或交叉求锁记成 Windows 启动成功。
2. **npm、字体与中文模板提交**：用真实 lock 构建随包 npm 目录，实例化两家族 regular/bold 字体并保留 OFL/修改记录，生成三份中文模板和资产清单。用固定库实际生成/读回 Office/PDF；核对模板 OOXML 样式、主题/母版、自定义属性及 TTF 的 sfnt/cmap/字轴。先在临时目录完成缺包、坏 integrity/哈希、缺字体、缺模板等失败臂，再验证真实 assets 复制规则。构建工具只以绝对入口执行，不启动应用或窗口。
3. **资源解析与打包消费提交**：接入 dev/packaged 的统一解析和 prebuild/extraResources，更新直接受影响的原断言与许可投影。用实际锁和暂存产物作测试输入；字体/模板不使用手写的二进制格式替身，新增 Windows 二进制夹具从锁定原文件提取所需字节并记来源。删除解释器、删传递依赖、拿错目标二进制、移除字体/模板复制各应让对应真实入口失败。
4. **一次收尾**：每步只迭代本步用例名，再把本步改变的测试文件全跑一次；返回前再跑较宽相关集合一次。记录实际构建体积、原生目标、许可文件和模板/npm/font 摘要；保留 Windows/#1760/渲染验收的 pending 分类，不用跳过后的绿色结果冒称完成。

相关检查从 `packages/ui-mac` 执行；新增用例分别命名为 `document runtime locks`、`document resources`，迭代以 `-t` 选择：

```sh
bun test src/main/office-runtime-lock.test.ts -t 'document runtime locks'
bun test src/main/document-resources.test.ts -t 'document resources'
CODEPUPPY_TARGET_ARCH=arm64 bun ./scripts/build-office-runtime.ts
bun ./scripts/build-document-assets.ts
bun test src/main/office-runtime-lock.test.ts src/main/document-resources.test.ts
bun test src/main/mac-target-arch.test.ts src/main/factory-skills.test.ts
bun typecheck
```

最后两组文件级命令按实际步骤分配，各文件只在其改变行为后收尾一次。真实完整构建/字体生成与格式读回是本片一次性实施证据，不变成每个资源用例反复安装依赖的常驻测试；常驻测试复用构建产物或读取真实锁/容器所需的小样本。`build-document-assets` 的 npm 执行烟测若尚无 #1760 的实际 Node 资产，可在临时目录用其冻结官方归档做一次库探针并标明来源；该临时工具不打进产品，不作为 DOC-NODE-v2 已接通的证据。Windows 执行与完整图像检查不在上述 Mac 绿色计数中。

较宽相关集合由本片实际改动的 exports/磁盘资源消费者确定。当前已确认 `office-mcp.test.ts`、`attachment-read-roundtrip.test.ts`、`process-fence-wiring.test.ts` 直接 import 原 `buildOfficeRuntime`：前两个文件在已有构建产物上各跑一次；围栏文件只跑 `bun test src/main/process-fence-wiring.test.ts -t "the four bundled-runtime commands"`，它覆盖同一随包解释器在生产围栏内的制作/读回。该文件中另有空缓存联网安装与其它旅程，不在本片运行，也不为每个文件重装环境。`mac-target-arch.test.ts` 覆盖现有包装校验，`factory-skills.test.ts` 覆盖打包复制；已在步末覆盖者不重复跑。其余 consumers 若因实际接口变化需纳入，先用 `rg` 找出并记于本节，不扩成整个包测试。禁止执行完整 prebuild 链、app/窗口、包级测试、bin/check 或 gate；不因没有 #1760 而新建下载/安装路径。

### 风险

- **#1760 未开始实施**：消费 DOC-NODE-v2 的冻结签名与读取权限；Node 资产 ready 必须来自 `ConnectorLaunchHost.resolveAssets()` 的真实返回，而非 bootstrap 的目标路径。当前不修改 `CodePuppyBootstrap.launchers` 的生产者/解析器、不自建其接口或伪造 ready。`resolveAssets → DocumentHost.environment.node`、归档退路展开/签名、sidecar/ext 读取同代资产的真实集成断言标为 **pending（#1760 交付后，片 4 接线、片 8 真包验）**；这不是本片设计 blocker。
- **Windows 不能由当前 Mac 的结果代证**：两平台的解释器布局、wheel marker、PDFium DLL 和导入方式分别验证；Windows 的 isolated import、实际模板生成/读回与最终包执行标为 **pending（Windows 执行机及后续发布验证）**。不回落到系统 Python、不请求用户安装或关闭保护，也不恢复 Intel Mac 产物。
- **字体能打开不等于中文排版通过**：构建检查真实 TTF outlines/cmap、regular/bold 身份、OFL/RFN、ReportLab 可嵌入与中文 ToUnicode；整段替代、LO profile/fontconfig/Windows 私有字体发现和 PDF 内实际字体清单须片 3/4 才能证明。AC-08 的三字体对照臂标为 **pending（真实 LO 渲染）**，不以 fontTools 检查替代。
- **模板来源与成品沿用不同**：本片核模板实际样式和来源属性；用户 PPT 模板的母版/配色保留、默认模型是否确实选择模板，仍须片 7/8 走实际任务验证。不得把“模板文件存在”记成 AC-12 全过。
- **原构建闭包/许可证被裁剪失真**：继续核 installed METADATA、pip check、版本与哈希；npm 按 lock integrity 安装，PDFium 的 dependency licences 与字体原文均随产物检查。去掉构建工具/缓存前后验证实际导入和字体生成，不能只 import 一个顶层模块就宣布所有依赖就绪；不新增运行时包安装器。

### 证明

| AC / 本片范围 | 测试/证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| AC-01、02：Word/PPT 制作库与中文模板基础 | `document-resources.test.ts` 验实际打包复制和来源摘要；一次性用随包 Python、临时/已交付的固定 Node 与 docx/PptxGenJS 生成原生文件，再解析目录/页眉页脚页码、图片/表格、主题/母版、图表数据和备注等所生成要素 | npm 传递包缺失、模板遗漏、错误模块定位或空壳容器会让实际 require/制作/读回失败；此证据不代替每种三次默认模型质量分数 |
| AC-03：Excel 制作/模板基础 | 原 Office builder 的实际 openpyxl 生成/stdio reader 读回；一次性解析模板数字格式、冻结、打印范围/页眉页脚与来源属性 | 只有文件名或 import 成功、未带库/模板设置时，原生读回与属性核对失败。LO 重算、独立汇总值和对象保真属于片 5/8，当前 pending |
| AC-04：PDF 中文制作基础 | 随包解释器 + 静态 TTF 用 ReportLab 生成中文正文、图片、页眉页脚；pypdf 抽取原文、核字体/ToUnicode 与图片对象 | OTF/CFF 冒充 TTF、字体没进包、缺中文文本映射或只画了一张正文图片时失败；HTML/海报完整导出和断网截图仍归片 4/8 |
| AC-08：中文字体资源与替代输入 | `document-resources.test.ts` 检查实际四字体复制/摘要；一次性 fontTools/ReportLab 核字形覆盖与嵌入，删除任一家族/字重或改源摘要的反例变红 | 字体资源缺席、拿错实例/家族或 cmap 缺本例汉字会失败；LO 整段一致性、三指定字体与去配置对照仍 pending |
| AC-09：用户无须安装制作依赖 | `office-runtime-lock.test.ts` 的两平台完整闭包反例；在临时 cwd/收敛 PATH、固定绝对解释器下的实际四格式 smoke 和打包资源解析 | 删 CPython/原生库/传递包、遗漏复制或偷偷依赖系统包会在实际启动/import/制作失败。Node 宿主 ready 与国内 LO 下载/续传、整体离线流程分别依赖 #1760、片 3/8 |
| AC-12：模板实物与来源 | 用真实库读三份生成模板的 styles/sections、slideMaster/theme/关系、工作簿格式与 custom properties；`document-resources.test.ts` 删除模板或篡改摘要后失败 | 空模板、错样式或只有硬编码路径时失败；实际任务选择 bundled/user 并保留用户母版的证据在片 7/8 pending |
| AC-14：本片新增组件分发许可 | 真实 extraResources 复制后逐文件检查锁中 npm/Python/PDFium/OFL 许可、版权、字体修改记录及实际 hash；删除许可文件或只留占位清单后失败 | 漏带任一已分发依赖许可/字体来源时，清单与实际树不一致；沿用第一片的标准文件排除边界，LO 源码/许可义务留片 3 |
| AC-15：Windows 资源与执行边界 | 两目标锁/资源投影、真实 Windows 归档与 wheel 元数据、实际 PE 文件目标检查；在 Windows 主机运行同一构建/isolated import/四格式读回后补执行记录 | 错把 mac python 路径/原生库放进 Windows 时，布局/目标检查或实际启动失败。当前 Mac 不可完成的执行和 Windows 包上的 AC-01/02/03/08/09 均 pending，不计为本片已通过 |

### 偏离记录

2026-11-26 · 新增锁的可重生成输入 `build-requirements.in` 与上述真实小夹具（约 135 KB 加两个 4 KB 解释器头部/PSF 许可）；完整字体仍只进忽略的构建目录。`OFFICE_RUNTIME_BUILD_DIR` 移到纯资源解析拥有者并由原 target-arch 转出，消除本片路径复制。模板容器结构在真实构建脚本中读回核实，常驻测试只验证生产解析/校验，不另加“静态夹具的内容正确”测试。

npm 真实闭包中 `https@1.0.0` 只有 package.json，没有可执行入口；固定官方 Node 26.13.1 的 `require.resolve("https")` 实测返回内置 `https`。构建裁去该无执行内容的元数据目录，锁仍保留完整上游安装图；不带第二份实现。`isarray@1.0.0` 的完整 MIT 条款在其 README，保留原字节并纳入许可验证。没有新增冻结契约或 Node token/路径约定。

实施核验（Codex / GPT-6，2026-11-26）：Python 提交 `78969e73d2`，darwin-arm64 构建 126.3 MB、50 个 Mach-O、17 个顶层模块真实导入与四格式 stdio 写后读回通过；Python 每个发行包的原始许可文件按实际 RECORD 检查。两平台 16 个 wheel 的 METADATA 求值图一致，Windows 官方归档布局/摘要已核，另核 19 个真实 Windows wheel 原生文件为 AMD64 PE；不计作 Windows 执行成功。

文档资产构建 593 个已核摘要的文件、约 78.2 MiB、四字体与三模板。实际 extraResources 复制后的 `documentResources` 核验通过，接收临时解出的固定官方 Node 26.13.1；Word/PPT 原生制作与 reader 读回、Excel 公式保留、ReportLab 中文正文/图片/页眉页脚/ToUnicode 及 PDFium 栅格化通过。一次性驱动/回执为 `/tmp/alpha-1761-slice2/resource-probe.ts`、`packaged-receipt.json`、`node-probe.cjs`、`python-probe.py`；PDF 成品 `/tmp/alpha-1761-slice2/created.pdf` SHA-256 `67d2becb46281e2cecdedf02be012636f3210d65875205d9c5f55320fb5bb1b4`。

六个实际删除臂（字体、模板、OFL、docx 包、PDFium 原生库、解释器）均在同一暂存入口失败，随后恢复；另由 `guards.py` 移除生产摘要、OFL、npm 许可与 PE 目标校验，每项对应常驻测试均变红（exit 1），恢复后再做最终绿色检查。三类 pending 保持：#1760 resolveAssets/v2.1 token 的真实宿主接线与签名、Windows 实机执行、LO 整段字体及默认模型/完整质量验收。

切片二最终相关检查：`bun test src/main/mac-target-arch.test.ts src/main/document-resources.test.ts` 50 PASS；`office-runtime-lock.test.ts` 6 PASS；`factory-skills.test.ts` 27 PASS；`office-mcp.test.ts` 与 `attachment-read-roundtrip.test.ts` 15 PASS；围栏定向用例 1 PASS；旧名扫描 10 PASS；`bun typecheck`、8 个相对链接、diff 检查均通过。文档合同对本文 0 finding，仓级仍为既有 69 errors / 253 warnings。未跑全量、未启动应用/窗口、未付费调用或发布。

## 切片三：LibreOffice 准备与固定文件接入

- 依据：[spec v1](spec.md) @ `31cd182e09710b603721c6f44d471b01289dd951`，AC-06、08、09、10、13、14、15 的组件准备部分；[design](design.md) @ `7d1c4fdb55cc388af1fc7069249ec3d449641a60` §4.2/4.3、§4.4 的准备 verify 期限、§5、§6 R3、§8/§10；协调仓 impharaon/alpha-work 国内连接性设计切片四 §4.11/§10 @ `86a58c7bbdaad8b7c689d1c9c2845e3ce16db2a9`；[启动器冻结契约](../connector-launchers/design.md) @ `f7424aa45225a6d02d1958f4b4f72d247f99acc4` 的固定文件、失败事实及生命周期端口。切片二 `78969e73d2`、`351d991411` 已由 Claude Opus 5.5（orchestrator）接受，继承其资源、字体身份和许可回执。
- 核对：`2520f3de62` · Claude Opus 5.5（orchestrator）· 通过。恢复 brief `Phase: IMPLEMENT` 接受固定文件及 #1760 端口的准备方案；#1760 集成、自有 release/relay、Windows 真执行及真实 LO 渲染仍待验，不增加下载器，不上传、发布或部署。 r6 消费 `46f8580c95a47e4a03ea128d99b405edd3424e6e` 已合入的设计 §4.9/§10 固定验证任务，原执行接缝已由调度方明确解除；不 merge/rebase 本分支。

本片实现准备器、解包与私有配置、ready 的真实验证条件，以及供后续 DocumentHost 使用的状态；对话卡片/产物回执在片 4、持久补查与 session.synthetic 在片 6 接通。`USER_DATA_LAYOUT` 当前尚无 document-runtime；#1760 的清单/下载/失败端口尚未实现。下面明确区分可独立完成的组件与待集成证据，不把下载缓存、已展开目录或未接通的端口当 ready。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/resources/pinned-files.json`（#1760 拥有的共享清单，条件性追加） | 仅在发行者交付可取的自有 release URL、精确字节/摘要和对应许可/源码材料后，贡献设计 §4.3 的两条 LO entry；通过共享 readPinnedFiles 校验。不建 LO 专用清单，不填占位 URL、latest、空表或临时 TDF 退路；未交付时本项保持集成 pending |
| `packages/util/src/codepuppy-document.ts`、`codepuppy-document.test.ts`（新增） | 落地本票冻结的 DocumentRuntimeState 及必要的纯状态/通知数据校验；失败、固定文件 ID、delivery 和 LauncherPlatform 直接消费 #1760/共享契约的导出，不复制它们的类型或分类器。后续片在此继续落同一文档契约 |
| `packages/ui-mac/src/main/document-runtime.ts`、`document-runtime.test.ts`（新增） | 消费本平台清单条目、共享获取结果和原始失败事实；协调一次展开、verify、原子 ready 发布与查询/订阅。首次查询启动准备并立即给实际状态，进度来自真实阶段；同 pin 合并准备，复用共享下载取消/缓存规则，不建重试/下载引擎 |
| `packages/ui-mac/src/main/document-runtime-fonts.ts`、`document-runtime-fonts.test.ts`（新增） | 从片 2 的真实字体/摘要生成私有 fontconfig、LO profile 与字体替代配置，生成正确 file URI；mac 使用实际字体目录与私有缓存，Windows 使用 LO 私有字体目录。更新/扩展/宏/外链配置按实际 26.8.3 注册表键生成，解析 XML 验证，不写系统字体或用户 LO 设置 |
| `packages/ui-mac/resources/document-runtime/extract_msi.py`（新增） | 固定的随包 Python ctypes 适配：只读查询真实 MSI 表/流并用 Cabinet API 还原原目录，校验目标路径和关系；不执行 msiexec、安装序列、自定义 action 或系统注册，不下载外部 CAB，不提供任意命令入口 |
| `packages/ui-mac/resources/document-runtime/verify_runtime.py`（新增） | 固定的版本/最小转换验证任务及结果读回：使用独立 profile 和控制样本，检查新 PDF 非空、可解码、版本/页数真实；执行与终止接到现有 Location/权限面。只接受准备器派生的资源/工作路径，不接收模型脚本；不以 main 裸执行用户文档绕过执行权威 |
| `packages/ui-mac/src/main/user-data-layout.ts` | 增加 documentRuntime 目录名；下级 runtime、profiles、字体缓存及临时根从此派生。共享 pinned-files 缓存和文件名仍由 #1760 派生，本片只消费返回路径 |
| `packages/ui-mac/src/main/naming-migration-map.ts`、`naming-migration.ts`、`naming-migration-wiring.test.ts`、`naming-migration.test.ts` | 必要的同调用链登记同步：旧名表只约束/枚举真实存在的历史键，相关断言也只覆盖这些键。当前代码以 USER_DATA_LAYOUT 的全部键推导旧名，新增 documentRuntime 会产生 undefined；最小修正为从旧名表枚举。保留全部既有映射，不给新目录编造旧名、不添加迁移行为或兼容分支 |
| `packages/ui-mac/src/main/codepuppy-sidecar-messages.ts`、`codepuppy-sidecar-messages.test.ts` | 按 §4.8 承载本功能 runtime.changed 的窄通知并消费同一状态 schema；核对实际 generation/sequence，隔离停止或旧代回包。完整 DocumentHost 环境请求和卡片接线在片 4，不在此扩展其它生产发送路径 |
| `packages/ui-mac/src/main/document-resources.ts`、`document-resources.test.ts` | 复用既有四字体/模板身份、Office Python 与资源根供准备器使用；新增固定运行脚本/随包许可材料的实际路径验证。保留 Node 的显式输入接缝，不决定启动器 v2.1 token |
| `packages/ui-mac/scripts/build-document-licenses.ts`（新增）、`prebuild.ts`、`packages/ui-mac/electron-builder.config.ts`、`resources/NOTICE.txt` | 从同一已验 pin 实物提取/核对 LO 原始许可和署名，带入下载前可读的随包目录；复制固定运行脚本、许可及来源记录。构建也不另造 LO 获取通道；没有真实材料时不能把许可清单记为完成，不代替发行者发布源码/资产 |
| `packages/ui-mac/src/main/fixtures/document-runtime/**`（按需新增） | 仅从所选 DMG/MSI、真实 hdiutil/LO 输出、MSI 表/CAB 或现有真实控制文档提取小样本，记录来源 pin/摘要与提取方法；不提交整包，也不手写另一系统的表/文件格式。操作流程重放及完整平台测量保留一次性证据 |
| `docs/specs/document-output-quality/plan.md` | 填核对、证据和偏离，不修改冻结设计/其它规格或受保护规则 |

main 的生产装配、固定文件窄桥和执行面由 #1760 与片 4 的 DocumentHost 接线消费；本片不向 bootstrap 塞函数，不从 main import core/server，不新增 renderer 可传 URL/路径/命令的通道。材料准备与状态测试可先按冻结端口实现；端口尚无真实实现时，保持其导入/调用归原拥有者的集成依赖，不写同名临时实现或用构建期 downloader 代替。普通库与 reader 不 await LO。

### 顺序

1. **状态、路径与固定文件消费提交**：从冻结契约消费 pin 及失败类型，增加文档状态和目录布局；完成历史键枚举的必要同步。准备器只从共享清单选本平台 LO entry，版本/文件身份读取该 entry，不另放 URL/摘要常量。控制共享获取的等待与完成，证明查询不等待下载、并发只展开一次、下载字节与阶段真实、失败保留诊断。清单实值和真实 #1760 调用尚缺时，只记录对应集成 pending，不提交伪 entry 或生产 fallback。
2. **解包、字体与验证提交**：mac 消费共享口已验证的 DMG，以只读/no-browse/no-autoopen 方式挂载，保留原 app 字节/签名复制到私有暂存根并在 finally 卸载；Windows 以同一随包 Python 处理 MSI/CAB。依据真实材料处理目录映射、文件名和流，拒绝路径越界；不能从外链补附件。生成实际 fontconfig/profile/私有字体，运行固定 headless 最小转换并检查新 PDF；全部成功才原子发布 ready。verify 的执行/强制终止沿设计 §4.4，不给下载加总时限，不把实际转换超时记成下载失败。
3. **生命周期与随包材料提交**：完成取消、异常卸载/未发布目录、重启后重新确认有效 runtime、fonts/pin 身份变化时的私有配置重验，以及状态通知的代/序号。有效固定文件缓存由共享口重验；本片不设置 TTL、容量帽或清理用户目录。把实际 LO 许可/署名及源码取得说明带入包，核实际复制结果；ready 事件只供片 4/6 消费，不提前创建待查队列或额外助手服务。
4. **一次相关收尾**：每步迭代本步用例名，步末运行改变行为的测试文件一次；返回前跑较宽相关集合一次。完整 DMG/MSI 解包、headless 转换、执行超时/中止、出网记录和三字体对照用一次性命令/产物留证，不让普通测试重复下载约 300/376 MB 实物或反复做重型旅程。没有实物/平台/外部发布时明确列 pending，不以模拟成功代证。

新用例组采用 `document runtime` / `document runtime fonts`，从相应 package 目录执行：

```sh
# packages/util
bun test src/codepuppy-document.test.ts -t 'document runtime'
bun test src/codepuppy-document.test.ts
bun typecheck

# packages/ui-mac
bun test src/main/document-runtime.test.ts -t 'document runtime'
bun test src/main/document-runtime-fonts.test.ts -t 'document runtime fonts'
bun test src/main/document-runtime.test.ts src/main/document-runtime-fonts.test.ts
bun test src/main/document-resources.test.ts src/main/codepuppy-sidecar-messages.test.ts
bun test src/main/naming-migration-wiring.test.ts src/main/naming-migration.test.ts
bun typecheck
```

较宽相关集合至少包含 `codepuppy-sidecar-wiring.test.ts`（共享消息消费者）、`old-name-scan.test.ts`（布局/许可/文档）、片 2 的 `document-resources.test.ts`；已在步末跑过的文件不重复。新增状态导出/消息的真实 consumers 用 `rg` 搜索后补到本节。`naming-migration.test.ts` 只因必要历史键枚举修正纳入，不扩查或修复其它历史迁移问题。若实际验证需要修改既有进程生命周期拥有者，再列出直接文件及证据，不另造围栏/停止器；不跑整包、bin/check、gate，不启动 app/Electron/任何窗口。

### 风险

- **发行实物与清单不是代码可虚构的输入**：两份原字节副本的自有 release 发布、精确源档/许可材料和 relay 快照部署均归调度方/owner。没有可取 originUrl 就不新增可消费 entry；不得用 TDF provenanceUrl 下载、构建下载函数或另一白名单绕过。香港实网续传、改道、北京与 owner 下载核对为 **pending（资产及 relay 发布后，消费共享口实测）**。
- **#1760 端口尚未落地**：共享 readPinnedFiles/ensurePinnedFile、ConnectorLaunchHost/PinnedFileDelivery、失败分类和代生命周期沿其冻结定义消费。真实清单解析/缓存重验/失败事实/进度与 DocumentHost 首次查询的连接为 **pending（#1760 交付、片 4 装配后）**；不把私有受控测试函数记成生产端口已接通。
- **准备 verify 的执行归属**：实际 LO 进程必须沿当前 Location 的执行/权限面进入，不能为跑探针放宽围栏或绕过它；代码只准备固定 job 及检查真实结果，主进程不接收任意脚本。真实受限执行、178 s 取消/180 s 强制终结与无外网的联动证据在对应端口就绪后完成；接缝若实际不足，返回其具体事实与最小 seam 请求，不另开执行通道。
- **平台边界**：Windows MSI/CAB API、私有字体发现和正式包执行不能在 Mac 上冒称通过；取不到所选 MSI 的真实表/流也不能手写等效输入。Win32 API/目录关系或正式签名验证与实物矛盾时返回证据，不改用系统安装器、管理员权限或用户关闭保护。Windows 真执行为 **pending（Windows 实机及实际 pin）**；Mac 正式签名/Gatekeeper 归真包验证。
- **字体配置不等于成品证明**：XML/路径/四字体身份先用实际文件验证；三指定字体、无微软雅黑和去配置对照要求真实 LO PDF 的嵌入字体/逐段范围核对。不卸载 owner 字体以制造环境；条件不足转干净账户/机器验收。完整 Office 页图和模型 Read 覆盖在片 4/6/8，不能以控制文档一次转换替代 AC-06/08。
- **状态不能吞掉文件交付**：准备失败/停止/旧代消息不得把已制作成品抹掉，也不阻塞普通库和 reader；恢复只沿共享口/已有动作，不增加轮询服务、重试引擎、有效期或用户确认。持久补查和用户收到结果的 AC-10 证据仍归片 6。

### 证明

| AC / 本片范围 | 测试/证据 | 缺少行为为什么会失败 |
| --- | --- | --- |
| AC-06：真正可用的 LO 才 ready | `document-runtime.test.ts` 验 pending→extract→verify→ready 及失败/取消；实际选中 pin 的版本/最小转换输出由随包 PDFium 解码、记录真实页数与渲染来源 | 只下载/展开就发布 ready、复用旧同名 PDF、忽略非零退出/空 PDF 时失败；删除 verify/原子发布保护的反例须使测试变红。三格式全页图与助手看到的页数留片 4/6 |
| AC-08：私有字体配置与真实替代基础 | `document-runtime-fonts.test.ts` 解析生成 XML，核实际目录/缓存/file URI、四字体摘要及字体家族映射；真实 LO 三字体文档的 PDF 字体/字形与去配置对照 | 配置未指向随包字体、XML 特殊字符损坏、Windows 误用 fontconfig 或丢失整家族替代表时失败；成品单段一致必须由真实渲染证明，未取得则 pending |
| AC-09：后台准备、共享获取与离线复用 | 组件用例核共享 ID-only 调用、真实进度传递、一次展开、缓存/失败事实消费；在共享口发布后以安装包记录断流续传、HK 失效→同一 origin、缓存重验及离线启动 | 传 URL/第二下载器、硬编码缓存、丢进度/错误分类、每次都重下或用户须安装时无法通过；国内两地与真实入口证据在外部依赖就绪后补，不用本地假延迟代证 |
| AC-10：不等待下载且可通知 ready | 卡住获取完成的受控本功能用例：查询立即返回 preparing，现有制作资源/reader 可用；ready 状态通过同一消息 schema 只通知当前代、递增 sequence | 环境查询 await 整包、失败阻塞生成、旧代回包覆盖当前状态时失败；Word/Excel/PPT 先交付及原会话补查由片 4/6 真引擎验，当前不计整条通过 |
| AC-13：准备后的转换没有更新/外链出网 | 解析真实 profile 的更新/宏/外链配置；共享下载阶段与完成后的固定转换分别记录出网，后者不应新增连接 | 只检查配置文本而实际仍检查更新不能通过出网证据；去禁网/配置的对照须在真实执行入口体现。首次 pin 下载不混入“准备后渲染无外网”的计数 |
| AC-14：下载前可读许可及原包保留 | `build-document-licenses` 从实际 pin 解包树生成来源/许可材料；按真实 extraResources 复制后核 LICENSE/NOTICE/第三方署名与来源摘要，配套精确源码副本/说明由发行者交付 | 原包许可被裁剪、包里只有链接或占位清单、缺对应源档交接时不能记通过；删除已分发许可/摘要校验的反例变红，不上传或发布任何资产 |
| AC-15：同一逻辑的 Windows 分支 | 真实所选 MSI 表/CAB/PE 输入的路径/目录映射检查；Windows 主机执行只读解包→私有字体→headless 控制转换→ready | 假 MSI、错目录/入口、安装动作或误用 mac 字体机制无法通过真实执行。Mac 上只做可证的纯逻辑/真实样本解析，Windows 全流程及最终包 AC 保持 pending |

### 偏离记录

2026-11-26 · 本片在执行接缝核对时暂停，尚未修改生产代码；片 4 未启动。`SEAM-CHANGE-NEEDED: DocumentHost / runtime verify`：本节要求固定 `verify_runtime.py` 走 Location 执行面，真实最小转换成功后才发布 ready；冻结 [design §4.3](design.md#43-libreoffice-固定文件准备与状态) 的状态在 verify 阶段不携带可执行任务，§4.8 的 DocumentHost 只有 environment/chromiumRender/defer/recordCheck/subscribeReady（`design.md:357-366`），没有准备器向所属 Location 交付固定 verify 任务及收取完成/取消回执的契约。现有 `packages/plugin/src/promise/shell.ts:15-17` 只提供 hook；实际 `Environment.Service.spawner` 绑定于 Location（`packages/core/src/environment/environment.ts:11-40`）。`ConnectorLaunchHost.ensureFile`/`resolveAssets` 分别返回已验文件/启动器资产，也不承载此任务（`../connector-launchers/design.md:292-299,482`）。这项缺口独立于 #1760 实现和发行实物尚缺，不能以 pending 集成或受控回调成功代证。所需最小补齐：由设计拥有者明确一个固定准备验证任务及其完成/取消回执的执行契约，绑定本代、pin 与所属 Location，并使准备器能据真实结果原子发布 ready；不开放任意模型脚本或 URL 的 main 执行。本次只记录接缝证据，不决定新签名或修改冻结设计；由调度方处置后恢复本片。验证为只读契约/实际 API 核对；没有运行应用、LO、下载、行为测试或 removal arms，不计 AC 通过。

本轮文档证据：`python3 scripts/check-doc-links.py docs/specs/document-output-quality/plan.md` 为 12 links PASS；ui-mac 的 `bun test src/main/old-name-scan.test.ts` 为 10 PASS / 0 FAIL；`git diff --check` 为 exit 0。文档契约检查的本文件 findings 为 0，完整输出 `/tmp/alpha-1761-r5-docs-contract.json`；仓库原有 69 errors / 253 warnings 与片 3 PLAN 回执相同，继续归调度方，不扩修索引/其它文档。本轮只有核对与接缝记录，无实施或 AC 完成声明。


2026-11-26 · r6 接缝解除后的实施：新增 `packages/util/src/codepuppy-pinned-files.ts` 与 `codepuppy-connector-launch.ts` 的冻结共享数据定义，供本片从唯一导出消费；没有共享下载、清单解析、分类器或临时宿主实现。#1760 集成时须直接复用这两份声明，不能再复制定义。因 §4.9 新冻结任务，必要增加 `packages/ext/src/document-runtime-verify.ts`、`document-runtime-bridge.ts`，并扩展既有 `hub-bridge.ts/.test.ts` 的同一监听；回调只接本 Location/代的固定脚本任务，重复合并、取消排空，不占重载 handler 或 20 s 查询预算。以上是首版文件表外的必要同调用链文件。主进程/Location 的生产装配留给片 4 的 DocumentHost；#1760 实际入口仍 pending，不以受控组件回调当集成成功。

本片组件已实现 ID-only 获取、共享准备、私有暂存/原子 ready、真实 PDF 路径/摘要和任务身份守卫；mac 只读挂载/原 app 复制与卸载、Windows MSI/CAB 固定脚本、私有字体配置与固定真实转换任务。Windows 脚本只完成语法核对，未取得所选 MSI 表/CAB，不伪造样本；Windows Win32/真实包及正式签名/退出/围栏行为继续 pending。已写 `scripts/build-document-licenses.ts` 的原包许可提取函数，但真实发布 pin/源码材料尚缺，未接 prebuild、未写共享清单、未生成或冒称随包 LO 许可完成；这三项按外部发布依赖续交，不添加下载器或伪 entry。

命令证据：ui-mac 六个相关文件（runtime、fonts、resources、sidecar-messages、naming-migration-wiring、naming-migration）77 PASS；ext `bun test src/hub-bridge.test.ts` 14 PASS；util `bun test src/codepuppy-document.test.ts` 2 PASS。三个包各自 `bun typecheck` exit 0。`bun /tmp/alpha-1761-r6/probe.ts` 经实际公共 CrossSpawnSpawner 和随包 Office Python 调固定脚本，真实 LO 26.8.3.1（发行版 26.8.3）→PDF→PDFium 全页解码，exit 0，1 页，摘要 `900261aaf3d10bd6b4ecb892dbc64ec98409b2b7d2ab1457524d6da69fb99eb1`；回执 `/tmp/alpha-1761-r6/verify-receipt.json`。首次探针暴露 PDFium 5 的 PdfPage 不支持 context manager，修正为 finally/close 后复核通过；私有 XCU/fontconfig 均经 Python ElementTree 实际解析，两个固定 Python 脚本 AST 通过。本探针未运行于正式 app 围栏，也没有验证原始 DMG 摘要/发行下载；不计这些 pending 项通过。

执行偏离：一次误在仓库根运行 `bun typecheck`，触发 turbo 后约 1.7 s 已以 exit 2 结束（自身新类型错误及既有 codepuppy-ui 缺模块错误），没有运行测试；一次根目录 `bun test` 被 do-not-run-tests-from-root 守卫拒绝，exit 1，未运行用例。随后命令均显式限定包目录，只核本片新代码；未调查/修复其它包。该误操作已告知调度方，不记作相关验证 PASS。未运行 bin/check 或 gate。


移除臂：`python3 /tmp/alpha-1761-r6/removal.py` 的 pin 摘要、字体替代表、验证身份、PDF 摘要、重复任务合并、打包入口六臂均 exit 1（断言失败）；逐臂原字节恢复，结果 `/tmp/alpha-1761-r6/removal-results.json` 及各 `arm-*.log`。最初两个等待失败状态的反例暴露测试不应只等某一终态，现改为等待 ready/failed 任一终态再严格断言 failed，反例直接变红；中止并排空了原反例进程，未记其超时为通过。返回前 wider：sidecar-wiring 4 PASS、old-name-scan 10 PASS（新增来源注释先触发旧名守卫，改为引用契约名/提交后通过）；本片唯一用例总数 107 PASS，不累加迭代重跑。正式受围栏固定任务、共享端口/原始包许可与 Windows 的 pending 不变。

## 切片四：文档渲染、共享回执与产物面板

- 依据：spec v1 @ `31cd182e09`，AC-04、05、06、08、10、13 的渲染/回执贡献；冻结设计 @ `46f8580c95a47e4a03ea128d99b405edd3424e6e` §4.1、4.4、4.8、4.9、§6 R4/R5/R12；继承片 2/3。#1760 实际资产/固定文件连接仍为集成依赖，Excel 最终缓存重算在片 5，Read/vision/check 及持久补查 admission 在片 6。
- 核对：r6 brief 明确授权本片先写计划，未出现冻结设计未决问题即同轮实施；本轮 Codex / GPT-6 按既有契约自核文件与顺序，不冒称调度方另行审查或变更冻结决定。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/util/src/codepuppy-document.ts/.test.ts` | 在同一共享面增加 RenderRequest、环境/成品/页/渲染回执/结果、DocumentHost 发布口及纯数据验证；只消费已有 Location/Session ID。check/defer 数据按冻结形状交所属后片处理，不用空成功替代检查 |
| `packages/ui-mac/src/shared/document-resources.ts`、`document-runtime-fonts.ts`（新增）；main 的 `document-resources.ts`、`document-runtime-fonts.ts` 及现有测试 | 将本票已有资源身份/profile 函数移到 main/ext 都可合法消费的 Node 资源权威；原 main 入口消费同一实现。固定脚本/字体/模板来自发布投影，不让 ext import main，也不复制路径/字体/许可证逻辑 |
| `packages/ui-mac/resources/document-runtime/render_document.py`（新增） | 固定 Office/PDF 快照、格式核对、PDFium 全页 PNG/版本/尺寸/摘要；Office 先 LO PDF，独立 profile，不改原文档，拒旧 PDF 和源变更。XLSX 最终缓存重算调用位在 ext，由片 5 接入，不自造计算器 |
| `packages/ext/src/document-render.ts/.test.ts`、`document-tool.ts/.test.ts`（新增）、`document-runtime-verify.ts` | Location 绑定的固定执行与结果读回；校验业务参数先于 I/O、工作区真实路径、check/revision/源身份和实际文件，产生共享 metadata；复用公共进程实现/取消，不接任意程序、命令或 main URL。工具文案纳入现有登记簿 |
| `packages/ext/src/context-injection.ts`、`plugin.ts`、`hub-bridge.ts/.test.ts`；main 的 `codepuppy-sidecar-messages.ts/.test.ts`、既有宿主/sidecar/bootstrap 装配文件（仅必要同链） | 承载 DocumentHost 的 ID 请求/应答、verify 注册及 generation/sequence/停止终结；发布同代只读资源投影，在真实 Location setup 注册和 cleanup。#1760 未交付则保持显式装配依赖，不添加 Node 路径、下载实现或成功替身 |
| `packages/ui-mac/src/main/document-host.ts/.test.ts`（新增） | 组合环境/准备/Chromium、归属和文件核对；工作根初始化/gitignore；把 pending 的真实 artifact 交冻结 defer 端口，后续 admission/check 归片 6；不从 main 启动用户 Python |
| `packages/ui-mac/src/main/preview-isolation.ts/.test.ts`（新增）、`html-preview-host.ts`、`rail-preview-host.ts` 及已有测试 | 提取已有预览权限、请求和导航的共同不变量，三个载体消费同一份；保留原预览 UI/交互及 PDF 内置资源能力 |
| `packages/ui-mac/src/main/document-chromium.ts/.test.ts`（新增） | 固定当前 job 资源映射、离屏载体、无外网、字体/图片/two-rAF 时点、完整网页分片与完整设计 PNG；真实存在/摘要与超时销毁后才发布回执；Electron 用已有测试方式替换，不启动应用或窗口 |
| `packages/ui-mac/src/renderer/codepuppy-ui/session-rail/artifacts/local-artifacts.ts/.test.ts`、`shared/office-advisories.ts`、`engine-adapter/local-artifacts.engine.cases.ts` | 元数据为成品来源，保留 write/patch、子会话、目录/文档/stat 规则，排除工作根；删除旧 writer 映射/分支，替换编码旧行为的用例，真实引擎 scenario 只更新不在本轮运行 |
| `packages/core/src/filesystem/codepuppy-project-watch.ts` 及其现有相关测试 | 在唯一 FOLDERS 表忽略工作根，不另加 renderer watcher 排除表 |
| `docs/specs/document-output-quality/plan.md` | 本片实际文件、证据、偏离与 pending 续记；不改冻结设计、其它规格、ADR 或目录快照 |

### 顺序

1. 共享数据与 Node 资源/profile 权威；固定 Office/PDF renderer 和 Location 适配。先测参数/身份/格式/缺文件、所有真实 PDF 页和摘要，再用片 3 的实际 LO 控制样本做一次性三格式/直接 PDF 输出探针；不用 mock 成功声明真实渲染。运行 util 文档文件、ext 渲染文件和被移动资源的已有文件；必要 package typecheck。
2. 共用预览隔离和 Chromium 导出。用现有 Electron fake 验三个载体的实际策略、load/fonts/decode/two-rAF、长页最后一片/设计完整画布、外链诊断、超时/失败及缺输出；不启动 app/Electron/窗口。正式离线截图比对保留片 8，不能以 fake 像素代证。
3. 工具/宿主/桥/回执消费、工作根和 watcher。真实文件的 pending/失败回执不抹掉成品，修正身份不跨会话/Location；不存在的 PNG 不进 metadata。接入面板的同一 schema 并删除旧分支，更新旧行为断言。#1760 的真实 resolveAssets/清单/下载调用及正式 bootstrap 在其交付后核实际集成，不造宿主 fallback。
4. 每步只跑改变的用例/文件；最后一次跑实际依赖搜索选出的较宽相关文件与包 typecheck。至少含资源/sidecar 消费者、两个预览器既有测试、local-artifacts/office-advisories 的消费者及 watcher 忽略测试。移除身份/页循环/metadata/隔离保护的对应臂必须变红。普通检查不加入完整 LO 旅程或模型测量；不运行整个包、scenario、bin/check 或 gate。

### 风险

- 片 3 的共享获取/许可/Windows 真执行及正式围栏仍 pending；工厂级装配测试不代证安装包，缺真实 pin 不生成假清单或另下 LO。
- 实际源模板属性未知则 template=null；不据模型声称填 bundled。LO 域/目录内容问题在同一轮改稿与后续真引擎证明，不把转换成功当内容齐全。
- HTML 允许本地 JS，但资源路径和网络必须受同一 workspace/job 守卫；不能照搬用户预览的体积/页数帽。只给校验过的业务参数，主进程不执行模型命令。
- pending 持久 admission、实际逐页读图与 Excel 最终缓存是后片所有权；本片只调用既定端口、保留真实渲染事实，不报告“已检查/公式无错”。生产装配缺前片提供者的地方明确 pending，不用未注册端口回退执行。

### 证明

| AC / 本片贡献 | 命名证据 | 删除行为的失败判据 |
| --- | --- | --- |
| AC-04 PDF/HTML/design | 实际多页 PDFium、HTML 全 scrollHeight 分片和设计完整画布用例；一次性 LO/直接 PDF 输出与 PNG 尺寸/摘要检查 | 跳过末页、只截首屏、缺 PNG 或伪目标回执失败；离线版面/中文复制/海报溢出仍须真实成品验收 |
| AC-05 渲染与修正身份 | `document render` / `document tool` 的 checkId、revision、源变更及 metadata 用例 | 错会话/Location/源或迟到结果获接受即失败；实际发现并修一轮留片 6/8 |
| AC-06/08 来源/全页/字体 | 三 Office 固定转换→PDFium 的真实页数/来源、片 3 profile 共用及模板来源解析 | 替换成其它 Office 预览、丢页、无字体 profile 或口头模板回执失败；干净字体环境和 Windows 真包仍 pending |
| AC-10 先交付 | pending/失败的实际 artifact 经工具 part→scanLocalArtifacts 的用例 | 环境阻塞文件、丢 metadata、虚构 PNG 或检查失败抹掉文件即失败；持久补查与原会话回复片 6 |
| AC-13 无外网 | 共享预览隔离和 Chromium 固定资源映射/外链诊断用例 | 新载体未调用共用策略、外网未取消、导航/权限放行则变红；真实包出网记录片 8 |

### 偏离记录

暂无。依据冻结 R4/R5/R12 及 §4.9 选实现细节，没有新产品或跨模块设计取舍，按 r6 继续实施。

2026-11-26 · 切片四的真实 Word 字段反例（修正前证据）：片 2 的 `build-document-templates.py` 用空 `w:fldSimple instr="TOC ..."`；实际 LO 26.8.3.1 的固定刷新/转换仍只在 PDF 正文出现一次“正文”，没有目录条目。`.../office-runtime/build/arm64/bin/python3 -I -B` 的独立 PdfReader 核对在 `/tmp/alpha-1761-r6/word-fields-inspection.json` 记 `tocRendered=false`，断言 exit 1；固定脚本本身 exit 0 不作为目录已更新的证明。对照为锁定 docx 9.16.0 的 `TableOfContents` 实际产物 `/tmp/alpha-1761-r6/native-toc.docx`：原生 SDT/复杂域、书签和 PAGEREF，不能用空简单域替代。属同调用链模板缺陷，下一提交修正生成器/真实模板并重核实际 PDF；不因此变更设计或引入用户刷新步骤。这是一条一次性真实产物验证，不加入依赖 LO 的常规测试。

2026-11-26 · 原生目录修正的必要同调用链偏离：`build-document-assets.ts` 用已锁 docx 9.16.0 构建真实 TOC/heading 样本，`build-document-templates.py` 把原生 SDT/复杂域及配对书签纳入应用模板，其余样式/页眉页脚保留；Word 模板版本升为 2，fixture 只复制实际新字节并更新摘要/来源，不手造外部 XML 样本。实际 `bun scripts/build-document-assets.ts` exit 0，593 文件/四字体/三模板核验通过。固定 `update_fields.xba` 只在 app 私有 profile 执行字段/目录刷新，输入只有渲染副本；LO 自己创建原生 Basic catalogue，不开放模型宏/脚本。固定脚本仍输出原文件的空 TOC/PAGEREF 缓存诊断，不能用副本刷新掩盖原成品需在同一轮修正内补齐的缓存。

修正后 `bun /tmp/alpha-1761-r6/word-fields-probe.ts` exit 0，回执 `/tmp/alpha-1761-r6/word-native-receipt.json`；独立 PdfReader 的同一断言 exit 0，实际 PDF 出现“正文……1”目录条目及正文标题，`word-native-inspection.json` 的 `tocRendered=true`。原模板反例与新原生结构的真实渲染构成 red→green，不把单纯 XML 存在计作版面通过。该目录修正属于本片必要模板消费者，未改冻结设计或其它规格。


2026-11-26 · r6 切片四实施回执：共享 RenderRequest/Receipt/Result/metadata 与 DocumentHost/消息验证已在 util 同一处导出。固定 Office/PDF 脚本经 Location 公共 spawner 执行，读取源快照、所有实际 PNG/尺寸/摘要、转换版本和模板来源；HTML/design 使用同一预览隔离策略的离屏 Chromium，等待字体/图片/two-rAF，处理最后一次 scroll 被浏览器钳制，设计画布完整导出。每次渲染有独立 job/profile，178 s 取消及 180 s 主边界终结；实际文件以共享 metadata 投影到产物面板，pending/失败不抹成品，不把目标路径当文件。check/revision 绑定当前会话/Location；工作根由唯一常量排除于面板和既有 watcher。

实际文件偏离：新增 `ext/document-process.ts` 为 verify/render 复用同一固定公共执行边界；`document-register.ts`、`document-host-bridge.ts` 和 main `document-host-bridge.ts` 承载本 Location 注册/清理、现有 ID 桥、代与注册身份/取消。现有 `codepuppy-tools.ts` 真工具列表登记本工具，而非另建工具表；其说明登记使 `context-injection-inventory.snapshot.txt` 机械新增一行/总计。`plugin.ts` 未加入虚假的资产提供者。`shared/workspace-file.ts` 仅移出现有主进程真实路径守卫并提供实际成品/容器/PNG 核对，main 继续同一导出；`tool-card-model.ts` 必要复用持久化第一方 authority，防外部同名工具伪造回执。不新增 `preview-isolation.test.ts`：两个既有预览器与新 Chromium 的现有相关文件覆盖相同实际策略，避免重复测试。Word 模板生成器/fixture 的必要修正见前述 red→green；本次还补可见“目录”标题，未改其它模板版本。

生产集成边界明确 pending：#1760 的真实 `resolveAssets`、pinned 清单/获取/分类器尚未交付；实际 bootstrap/sidecar 收发必须组合 `createDocumentRuntime → createDocumentHost`（authorize 绑定既有 Location/权限与 generation 写权，不能自造 allowlist）、`createDocumentMainBridge`、ext `createDocumentHostBridge → publishDocumentHost → registerDocumentTools`，在 Location 释放/代停止时排空。当前提供组件及真实工具发现入口，缺投影时明确失败，没有猜 Node 路径、空 ready 或第二下载器。`defer`/`recordCheck`/`subscribeReady` 的持久记录、Read/vision 证明和 admission 仍归片 6，必须注入其真实实现；恢复时重建既有检查身份也由其与 renderer 对接，不把内存 Map 当持久完成记录。真实 app 围栏/退出/出网、离线浏览器像素及 Windows 正式执行、实际发布 pin/源码/许可与 relay 均保持 pending。

验证（只计唯一用例，不累加迭代）：本片相关集合 **361 PASS / 0 FAIL**。ext 的 `document-render.test.ts`、`document-tool.test.ts`、`hub-bridge.test.ts`、`context-injection.test.ts`、`plugin-host.test.ts` 共 116；ui-mac 的 `document-chromium`、`document-host`、`document-resources`、`document-runtime`、`local-artifacts`、`tool-card-model`、`tool-card-provenance-gates`、`office-advisories.fast` 共 153，另 `html-preview-host`、`rail-preview-host`、`workspace-file-service`、`document-runtime-fonts` 共 70，wider `codepuppy-sidecar-wiring`/`old-name-scan` 14；util 文档文件 5；core 既有 watcher 文件 3。命令均在对应 package 运行 `bun test <以上文件>`；详细分组日志 `/tmp/alpha-1761-r6/{ext-final,ext-restored,ui-fixture-final,ui-restored,ui-related,ui-wider,core-watch}.log`，143 个最初已绿用例与修正后重核的失败文件不重复计数。四包各自 `bun typecheck` exit 0，无包级 lint 命令。新增 tests 为 util/tool 的纯快速层、文件/bridge/Chromium facade 的有界集成层；依赖经实际 imports、资源测试的固定脚本 literal 和已有文件追踪；既有 engine cases 只更新为旧 writer 无回执的负对照，未运行 scenario，也未加重 nightly 旅程到 PR。

迭代中本次模板 fixture 的 provenance 更新曾漏同步 assets.json 摘要，使资源用例失败并令两个等待 verify 的用例超时；现已按实际字节重算 manifest，相关 21 用例绿。登记新增工具后库存快照先红，按实际 inventory 生成同步后相关文件绿；没有降低断言。新增字段诊断读取时曾复用 `kind` 局部变量，现改 `field_type`；`office-runtime/.../python3 -I -B /tmp/alpha-1761-r6/verify-writer-dispatch.py` 用实际 Word 原生域样本到固定 Writer 边界，exit 0，不启动 LO。三个 Python 固定脚本 AST exit 0。

一次性真实产物：`bun /tmp/alpha-1761-r6/render-probe.ts` 经公共 spawner、随包 Python 和实际 LO 26.8.3.1 对 Word/Excel/PPT 及直接 PDF 各输出 1 页真实 PNG，回执 `/tmp/alpha-1761-r6/render-receipts.json`；独立 pypdf 的 3 页 PDF 与全页 renderer 对应 3 页，`pages-proof.py` 删除页循环后只输出 1 页，独立断言 red，恢复后原字节一致（`page-proof/receipt.json`）。这些不能代证模型真的读取所有页、正式围栏或 Windows。Word 原生目录 red→green 实物在前两条回执；最后补可见标题后的重跑 `gate slot -- bun /tmp/alpha-1761-r6/word-fields-probe.ts` 因共享队列预计约 3 小时，尚未取得 slot 即 SIGINT 取消并确认 exit 130，没有启动子命令；不计最终标题版实际 LO 复核通过，不绕过队列。当前标题/原生域及其摘要已由实际 fixture/资源验证，最终版 LO 复核交后续真实产物验收。

移除臂：`python3 /tmp/alpha-1761-r6/removal4.py` 的工具 metadata、页摘要、末片 scroll、共享导航隔离、第一方回执身份、同代旧注册六臂均因命名断言 exit 1（不是超时）；加前述真实 PDF 全页臂，共 **7 个 red**。各臂已恢复原字节，相关文件复跑 21（ext）+15（ui）绿；结果 `/tmp/alpha-1761-r6/removal4-results.json` 与 `arm4-*.log`。

较宽选择器基线缺陷：工作树根 `affected-tests --list` exit 2，stderr 为 `No such file or directory: .../.gate-tests`，未产生 scope line；实际 `.gate-tests` 不在树中。记录为 gate 配置/调度方去向，不扩大为全量、增写选择器配置或假报 affected scope。原命令输出 `/tmp/alpha-1761-r6/affected-tests.scope`。未运行 bin/check/gate run、未启动 app/Electron/窗口、未上传发布部署；foreground 排空，hooksPath 保持 `.githooks`。

返回前文档核对：`python3 scripts/check-doc-links.py docs/specs/document-output-quality/plan.md` 为 12 links PASS；alpha profile 的文档契约检查本文件 findings=0（全仓既有 322 findings 不扩修），输出 `/tmp/alpha-1761-r6/docs-contract-final.json`；`git diff --check` exit 0。已核 Codex / GPT-6：上述本片组件证据成立，完整 AC 与正式生产集成仍按已列 pending 续交；没有变更冻结决定。


## 切片五：Excel 操作、保真重算与透视刷新

- 依据：spec v1 @ `31cd182e09`，AC-03、07、11；冻结设计 @ `46f8580c95` §4.6/4.7、§6 R9/R10/R11、§10 R1-4/R1-10；继承已验收片 2/3/4，不重开决定。r7 授权本片计划后同轮实施，但计划若揭示未决设计问题则停止。
- 核对：r8 IMPLEMENT — 按 brief 继续 `d3c2190fc8` 计划；Python 交接缺口由冻结设计增量 `7ef8b89b30` §4.10/R13 关闭，维持一参 API。调度方授权继续本片、随后计划/实施片 6；本轮已核 Codex / GPT-6，不另称独立审查。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/resources/office-excel/excel_mcp/**`、`LICENSE`、`sources.json`（新增） | 以试验实际 2.3.2 wheel 为输入，收纳选中 operation、calc、Workspace/package 及静态依赖最小闭包；逐文件记源/改编摘要及配额移除，不复制社区 MCP/HTTP/SSE/上传服务，不引入另一套解释器或目录项 |
| `packages/ui-mac/scripts/vendor-office-excel.py`（新增） | 重现固定源码选择和改编、生成来源清单，验证实际 wheel 版本/摘要/MIT；六个对象操作的函数注解和对应 InputModel 是 schema 唯一源，排除其它工具。仅构建期读已取得的固定输入，不做运行期下载 |
| `packages/ui-mac/resources/office-excel/codepuppy_office/__init__.py`、`excel.py`、`objects.py`（新增） | 导出同一 OfficeExcel；inspect/read/find/游标，sort/字面查替，共用 edit 保存；对象 schema/执行复用同一 Pydantic 模型。edit 计算实际变更源区域，在 package.prepare/apply 前重建可重建 pivot；当前 workbook 的 Engine 结果及 stale 标记进入同一 results 回调；不可重建者保留并返回具体诊断 |
| `packages/ui-mac/resources/office-excel/codepuppy_office/recalculate.py`、`cache.py`、`recalculate.xba`（新增） | 固定副本/私有 profile/LO calculateAll/store、进程退出与期限；按 sheet 身份和坐标合并原 ZIP 的缓存/类型及 chart cache，保留公式、扩展与非目标 part，源摘要一致才原子提交；运行环境消费口须先由下述接缝裁定，不在此自选路径/变量 |
| `packages/ui-mac/scripts/build-office-runtime.ts`、`src/main/office-runtime-lock.test.ts`、`document-resources.test.ts`（必要同链） | 将应用模块与选中源码/实际许可证装入两个目标的 Office Python site-packages，构建戳纳入实际源字节，`-I` 实际 import/能力读回并核许可；继续原锁闭包，不直接安装完整社区发行包，不增加未经设计允许的依赖。两平台目录消费现有路径权威 |
| `packages/ui-mac/resources/office-mcp/server.py`、`src/main/office-mcp.test.ts` | read_xlsx 增强和三类操作/重算工具仅委托 OfficeExcel，保留 workspace 授权；旧 read_xlsx 的公式文本断言按新行为调整。writer 移除仍归片 7，当前不提前改 Word/PPT/PDF 或连接器发布版本/描述 |
| `packages/ui-mac/src/main/office-excel.test.ts`（新增，模块此前无测试）、实际生成的 `fixtures/office-excel/**` | 最低层的同模块 API/ZIP/保真/桥接用例，fixture 来自真实 2.3.2、当前制作库及现有试验工作簿，注明来源；重算合并单元用例消费一次真实 LO 输出，不手写另一系统的 ZIP/对象结构 |
| `packages/ext/src/document-render.ts/.test.ts`、`document-process.ts`、`document-register.ts`（仅必要同链） | XLSX 在渲染前调用同一重算入口、消费结果与新源摘要，再生成同版图片；失败/公式错误/透视诊断保留可交付文件，不用转换中间本替代原工作簿。跨进程环境交接未定前不加运行时参数/空成功回调 |
| `packages/ui-mac/resources/factory-skills/office-docs/xlsx/SKILL.md` 及其来源清单 | 只随本片已实现入口同步 Excel 的共享保存/对象/读取/重算实际用法；全套技能流程接线仍归片 7，生成来源/改编摘要机械同步，不改上游锁版本 |
| `docs/specs/document-output-quality/plan.md` | 本片计划、实际文件/偏离、命令与 pending 证据；不改冻结设计、其它规格、gate、目录源或另一仓 |

### 顺序

1. 先补齐 Python 消费宿主实时运行环境的冻结接缝；本轮已定位的具体证据在偏离记录。它决定 recalculate 的启动及 pending 行为，不可用 PATH、固定安装目录、伪 ready 或只在测试注入的回调替代。确认后按实际试验 wheel/源码提取最小闭包、MIT 与 schema，构建 Office Python 并验证 `-I` import；不先实现一份临时保存/计算器。
2. 接 OfficeExcel 共用 edit 与 inspect/objects/apply_edit：先单个改变用例，步末跑模块文件；再用实际 pivot/slicer/sparkline 产物验证二次保存与修改源后 rebuild、不可重建诊断、当前公式数据回调，及游标版本绑定/字面替换/排序。schema 未知字段必须明确 invalid-input，不能只比 JSON 标题或上游工具数量。
3. 固定 LO 副本重算→原 ZIP 缓存/图表合并→原子提交；先用真实计算副本的合并层用例，再进行一次实际 LO 重算/连接器读回。独立求和、公式错误位置、字符串/布尔/空结果及共享/数组映射与等价性按真实样本核对，失败不提交半份结果。重算后接 XLSX 渲染同版摘要。需要共享 `gate slot` 的命令前台排队，按 r7 **等待并重试，不因排队取消**；期间只做不冲突的轻量工作。
4. 连接器只委托模块，相关 stdio 用例核真实返回及授权；步末跑对应文件。最后按 `rg` 实际 imports、工具枚举和资源引用选一次 wider，至少包含 office-mcp-tools-snapshot（若改动事实须与片 7/外仓发布边界核对，不能手编目录）、codepuppy-office-instance、Office 资源/锁及 ext renderer 消费者，四包中实际受影响包的 typecheck。运行 `affected-tests --list` 报真实 scope；既有缺 `.gate-tests` 不以全量兜底，不改 gate。

### 风险

- **Python 环境交接未决**：§4.1 的环境是 JS DocumentHost 的异步结果；§4.6 的 Python API 无环境/宿主参数，现有 stdio 命令只传 format/workspace。如何绑定当前 Location/代、取得实时 preparing/ready/failed、派生 profile/字体/job，以及重启后拒旧状态尚未定义。它不是 #1760 的共享下载实现尚缺，不能仅写 integration pending 来填一个空绑定。所需最小裁定见偏离记录；此问题未补齐，本片不进入实现。
- **配额不能换成“大数字”**：2.3.2 有 CellBudget/ZIP/text/operation/schema 多处限制；逐实际调用链移除与格式无关的限制，保留 OOXML/引用/对象合法性。若最小闭包实际要求未批准的新依赖，先给出模块/导入证据，不安装完整社区 server 或另造同义实现。
- **保真不由 openpyxl/LO 保证**：读取真实 extension、关系与 package 状态；原 ZIP 非目标 part 摘要及公式身份是证据。chart cache、共享/数组公式、命名源和不可重建 pivot 必须覆盖真实样本，未取得样本不手写替代、不冒称通过。Excel 创建/重刷来源的诊断不能只凭 can_rebuild mock 代证；单元边界可受控，Acceptance 留实际对象。
- **分片归属**：完整 AC-03 的默认模型三次成品、Windows/正式包在片 8；外仓目录 re-intake/发布与片 7 的快照/工具清单联动不是本片可手编替代的工作。AC-11 的默认关闭连接器条件不变，模块入口本身必须可用。正式 #1760/发行资产与围栏集成的既有 pending 不重复声明成通过。

### 证明

| AC / 本片范围 | 命名证据 | 层与时机 | 移除行为的失败判据 |
| --- | --- | --- | --- |
| AC-03：新鲜重算/汇总/保真 | `office-excel.test.ts` 的缓存合并与 source-changed；真实 LO 计算副本、原 ZIP 扩展/关系/公式与 chart cache 核对，独立合计实际销售数据 | 快速 XML/数据逻辑及真实文件集成为 affected PR/nightly；真实 LO/试验对照一次性命令记录；默认模型三次旅程片 8/nightly | 缓存缺失/公式不等价仍成功、整本 LO 回存、丢 chart/扩展、覆盖并发编辑均使相应断言失败；未跑模型旅程不记整条通过 |
| AC-07：读每个公式值与错误位置 | 既有 `office-mcp.test.ts` 的实际 stdio read_xlsx/excel_inspect；模块对 stored/community-evaluator/missing 的真实来源标记、分页/游标源变更 | 同一模块纯逻辑 fast、随包 Python/stdin/filesystem integration，affected PR/nightly；LO 输出真实样本一次性留证 | 只返回公式、把不支持当 Excel 错误、漏 #REF! 地址/跨版本翻页或静默截断会失败；删返回值/缓存来源/源摘要守卫的臂必须红 |
| AC-11：对象/排序查替与保存前刷新 | `office-excel.test.ts` 模块与原 ZIP、`office-mcp.test.ts` 委托；真实 200 行工作簿做 pivot/slicer/sort/replace 后 LO 打开，检查只一个既有 Excel ID | 模块/文件/stdin 为 integration affected PR/nightly；200 行多步/LO 为一次性 Acceptance，未来完整旅程仅 scenario/nightly，不加重每个 PR | 去掉 package.apply 会丢实际扩展；去 rebuild/changed-range/当前公式回调则汇总仍旧；去诊断会误报 Excel-made pivot 已刷新；六个 operation 任一未执行、字面替换错成正则/排序不动都会失败 |

### 偏离记录

2026-11-26 r7 · 开始核对时间 08:43:42 UTC（16:43:42 +08）。本轮只读了当前契约/直接调用链与实际 2.3.2 wheel 的 Workspace/pivot/schema/Engine 实现，没有改生产代码或启动 LO。**SEAM-CHANGE-NEEDED: OfficeExcel.recalculate / Python DocumentEnvironment handoff**：`design.md:312` 冻结 `recalculate(path)`；§4.7 要据实时 LO 状态返回 pending，且独立 profile/字体/固定宏由应用配置。现有 `main/document-host.ts:29-38` 只给 JS 调用返回环境，落盘仅 `.gitignore`；`ext/document-host-bridge.ts:33-37` 只返回 JS 对象；`util/codepuppy-document.ts:86-95` 的发布槽为进程内 Symbol，不可由 Python `-I` 读取。stdio server 当前 `main()` 只接 format/workspace（`resources/office-mcp/server.py:49-74`），且 `shared/office-advisories.ts:149-151` 的既有连接器环境权限不提供文档环境通道。设计没有定义 Python 模块取得宿主投影的入口、身份/时效、私有资源路径及 pending 的归属；仅实现 #1760 的 ensureFile/Node 不会使这个 Python 入口自动成立。

所需最小补齐由设计拥有者定义：在保留一参 OfficeExcel API 与不新增引擎 API 的前提下，明确默认脚本及 stdio 连接器共用的、绑定已授权 Location/本代的运行环境读取契约（状态、LO 入口、应用生成 profile/字体/工作目录和失效/缺投影行为），并给出生产者/消费者归属；若选择另一签名则显式修订原权威。实施者不自行选环境变量、工作区 JSON、用户数据路径约定或另开 RPC，不给测试专用 configure 成功替身。r7 明确允许计划暴露未决问题即停；本轮只提交本节，等待该具体契约后恢复同轮实施工作。没有运行行为测试/移除臂或提交实现，AC-03/07/11 不计通过；没有把共享执行槽等待取消，本轮尚未派发 LO 命令。

本轮文档证据：`python3 scripts/check-doc-links.py docs/specs/document-output-quality/plan.md` 12 links PASS；`git diff --check` exit 0。`affected-tests --list` exit 2，缺 `.gate-tests`、没有 scope line，与已记录基线相同（`/tmp/alpha-1761-r7-affected.scope`），未更改 gate 或运行全量。文档契约本文件 findings 为 0；输出 `/tmp/alpha-1761-r7-docs-contract.json`。已核 Codex / GPT-6：计划文件/顺序/证据已列，唯一需先回设计的事项为上述 Python 环境交接；其它冻结决定沿用。

2026-11-26 r8 · 09:25:29 UTC 开始。本片原接缝由 `7ef8b89b30` 的 §4.10/R13 解除，读取远端设计，未 merge/rebase。实际 2.3.2 wheel SHA-256 `d0201d55d64d52a4cb1f0be25565631ab803e55dfc2eff286b1bc40a4a0e256c` 提取 160 个 Python 文件及一个实际 JSON 数据文件；MIT、源/产出摘要与改编说明均进入同一资源目录。没有装完整 MCP 发行包或新增 pip 依赖。应用模块经同一个 Office builder 安装到真实 site-packages，`-I` import 与 inspect/edit/schema/排序字面替换、并发源保护/游标版本、缺投影失败的 5 个模块集成用例通过。源码选择器首次遗漏运行期 JSON，已按实际依赖补齐；一次写文件命令工作目录错误，未写入，修正后继续。

必要同链问题已定位：实际 openpyxl+lxml 生成的 workbook 在 sheet 局部声明关系前缀；2.3.2 的 `package.scan.rel_id` 只看根声明，首次添加 slicer 进入 package.apply 时 KeyError。该真实输入的 regression 将先单独提交 red，再补最小局部 namespace 消费修正，不改保存权威、不降为裸 openpyxl.save。当前提交仅为共用模块/来源和已绿子集，R13 投影、LO 实物、对象完整保真仍在本片后续，不宣称整条 AC 通过。

保存回归 red：`cd packages/ui-mac && bun test src/main/office-excel.test.ts -t "saving edited pivot"` exit 1，`package.restore.sheet_parts → scan.rel_id` 返回空关系 ID，KeyError；日志 `/tmp/alpha-1761-r8/preservation-red.log`。fixture 为测试中实际 openpyxl 生成的工作簿，经真实 2.3.2 操作创建 pivot/slicer，Source 使用实际上游模型的 sheet/name；不是手写 OOXML。此提交只加入该回归和证据，下一提交修正解析。

保存回归 green：相同测试断言未改，namespace 修正消费 tag 上实际 xmlns 声明；同时移除 reader 的配额记账减法（非扩大数值），当前公式 results 对齐上游真实 `dict[address,value]` 契约。`bun test src/main/office-excel.test.ts` 6 PASS/0 FAIL，日志 `/tmp/alpha-1761-r8/operations-green.log`；实际 pivot 汇总随 `=10+2 → =20+2` 变为 22，二次保存仍有 slicer/sparkline parts。两次中间失败分别为 None 配额记账和本次 results key 适配错误，均为同调用链修正，未降阈值或改红测断言。

R11 实物 red（修正前）：共享 `gate slot -- bun /tmp/alpha-1761-r8/lo-probe.ts` 正常取得 slot，实际 200 行/透视/切片器/迷你图/公式图表样本的 `OfficeExcel.recalculate` 在既定 180 s 终结为 failed/timeout，独立成功断言 exit 1；`lo-probe.stdout/.stderr` 保留证据，没有取消队列或报告成功。任务 `recalculate-c2e4ccbe-79e4-437c-82d0-75204c217bcb/source.xlsx` 与原稿 SHA-256 同为 `137249c7a53cac5f1f896a95caa9b0810283ffe5aa193cca6c3bbe703790dfa8`，未提交缓存。实际 job 的 Module1.xba 被 LO 首次 profile 初始化覆盖为默认空 Main（seed 仍为本应用宏）；固定源 xlsx/scripts/recalc.py:62-82 明确先 terminate_after_init、再放入宏。下一个修正将沿此事实先初始化任务私有 profile，再从 main seed 复制固定宏，不重写共享 seed、不新增环境/命令输入或另一套安全配置。该一次性真实验收不加入 PR 的慢用例；后续仅在修正代码后排队重验。

LO 初始化修正后第二次取得共享 slot；固定宏已实际执行、LO 回存副本，原稿保持未改。结果进入缓存合并后因 LO 将错误公式写成 `=#ref!`，openpyxl Tokenizer 只接受大写错误字面量而失败为 calculation（`lo-r2.stdout/.stderr`），不是再次初始化超时。本提交修正首次 profile/宏覆盖及实时投影读取；下一回归将直接保留这份真实原稿/LO 副本以证明错误字面量等价和原 ZIP 缓存合并，不把真实错误删除或当未支持函数隐藏。

缓存等价回归 red：保留实际 run-2 原稿与 LO 副本到 `src/main/fixtures/office-excel/`，来源/摘要在 PROVENANCE.txt。`bun test src/main/office-excel.test.ts -t "real LibreOffice caches"` exit 1，`Invalid error code ... =#ref!`，日志 `/tmp/alpha-1761-r8/cache-red.log`。命名断言同时要求实际 SUM=20100、中文字符串/布尔缓存、原 #REF! 公式/位置、chart cache 与所有非目标 part 原字节，删除合并/保真行为必须红。此提交只加测试/实际 fixture 与证据，不修改缓存表达式比较。


r8 已完成组件与必要偏离：按 §4.10 追加 `main/document-python.ts`，runtime 的现有状态源先写投影再通知；配置模板继续由原字体/profile 拥有者生成，固定宏从种子复制，Location 注销/代停止先 invalidated。`DocumentHost.pythonEnvironment` 与现有桥增加纯数据操作；ext 的环境查询保留记录、shell hook 覆盖/删除保留键，只有启用且先经受保护声明确认的 Office 配置才在 MCP transform 临时合入。新增必要同链文件为 core 的 `mcp/codepuppy-first-party-mcp.ts`、`mcp/index.ts` 及既有 `codepuppy-mcp-runtime.test.ts`，ext 的 `plugin.ts`、`policy/identity.ts`、`policy/index.ts` 及既有 tests，ui 的 `shared/office-advisories.ts`/tests；同一个纯数据 matcher 消费宿主预期值，未宽泛 allowlist、未用环境字段充当首方凭据、未写用户配置。#1760 未提供实际 bootstrap/固定文件生产者与 main binding 调用点的部分，保留原集成 pending，不以组件登记替代正式接线。

连接器实际新增 inspect/edit/objects/recalculate 并增强 read_xlsx，全部委托 OfficeExcel；默认关闭及唯一 Excel ID 不变。`read_xlsx` 的旧 rows 投影替换为 cells/算值/来源/错误/游标，既有用例同步；server 版本升为 **2.0.0**，避免把改变的发布定义仍标旧版。`gen-office-mcp-tools.ts` 改用同一个随包解释器以取得同一 Pydantic schema，生成 tools.json；不是手写目录。新增 `recalculate_document.py` 仅接已授权工作簿路径，ext XLSX 渲染先调用同一重算入口、更新源版本后再渲染。四个 legacy writer 的去除/构建烟测制作方式仍归片 7；目录新摘要/re-intake 仍归已列外仓依赖，不冒称已发布。Excel 技能只同步实际 edit 打开模板与环境自动注入用法，来源锁同字节更新。

最终相关集合 **282 PASS / 1 FAIL**（唯一用例，不重复累计）：ui 13 个相关文件初跑 133 PASS/1 FAIL，唯一失败为 sidecar-wiring 仍枚举旧 Excel 两工具，按新增四工具的事实同步后该文件 4 PASS，故本组最终 134 PASS；技能包装/卫生两文件 38 PASS；`office-excel.test.ts` 8 PASS/1 FAIL；ext 的 plugin-host/document-render/document-tool/hub-bridge/policy-identity 五文件 92 PASS；util 文档文件 7 PASS；core 既有 MCP 文件仅选 `Office declarations bind|the command main writes|the real server.py` 为 3 PASS，不跑同文件容量/计时旅程。日志为 `/tmp/alpha-1761-r8/{ui-related-final,sidecar-consumer-green,skill-consumers-final,office-excel-final,ext-related-final,core-related-final}.log`；util `bun test src/codepuppy-document.test.ts` 7 PASS 见工具输出。四包各自在目录运行 `bun typecheck` 全部 exit 0，日志 `*-types-final.log`。首次 util 类型检查漏动态 import 的 .js 后缀，已修正；MCP 工具生成器前缀 import 曾放到 shebang 前，已修正。没有全量 suite/bin/check/gate run。

**当前具体 blocker 为新增实物测试的输入预设，不是新的设计取舍。** `office-excel.test.ts` 的 `real LibreOffice caches ...` 预设 LO 对原公式 `=#REF!` 生成的错误缓存必为 `#REF!`；实际保留的 LO 26.8.3.1 副本明确是公式 `=#ref!`、缓存 `#NAME?`。本次缓存表达式规范化只处理引号外错误字面量的大小写等价，原 `<f>` 不变，错误按 LO 实际值返回，不能编造 #REF! 来满足测试。此测试仍失败于 exact error 断言，未改断言或阈值，未记通过。依 delivery-implement 的明确规则 “If the test's assertion itself is wrong, return BLOCKED instead of editing it.”，将该断言处置交调度方；建议保留源公式/单元格/非目标 part 的断言，错误值按实际 LO 权威处理，但本轮不自行改测试。切片 5 尚未整体验收，切片 6 的计划/实施均未启动。

独立已核事实：缓存合并组件在真实 LO 副本上得到 SUM=20100、中文字符串和布尔缓存，实际错误定位 Summary!K2/#NAME?；产物 `/tmp/alpha-1761-r8/cache-merged.xlsx`。只读检查原 ZIP 与该产物的 **18 个非目标 part 全部原字节相同**，切片器/迷你图保留，chart cache 为独立合计 20100（`cache-inspection.json`）。它不替代仍红的回归，不冒称整个 OfficeExcel.recalculate 原子提交旅程已绿；两次 LO run 均正常取得 slot，第一次按既定超时终结，第二次完成 LO 后由缓存校验返回失败；没有取消排队。

六个 removal arms：`python3 /tmp/alpha-1761-r8/removal.py` 的 trusted-environment、projection-invalidation、in-flight-pin、source-hash、pivot-rebuild、package-preservation 均为命名断言 exit 1，非超时；结果 `removal-results.json`。最后一臂临时同步变体的产出摘要以越过来源守卫、实际触达保真行为，随后源码与 sources.json 均原字节恢复；没有持续放松校验。恢复后全部非阻塞相关文件与四包类型核对如上；本轮已无运行的 LO/队列任务。

其余 pending 去向不变：#1760 生产接线/许可资产与 relay、Windows 实机、正式围栏/退出/出网、共享/数组公式及真实 Excel-made 对象的补充实际样本、片 8 默认模型三次旅程；本次 controlled can_rebuild=false 用例不假称 Excel 实物。`affected-tests --list` 仍 exit 2（缺 `.gate-tests`），没有 scope line，输出 `/tmp/alpha-1761-r8/affected.scope`，交调度方/gate 配置拥有者，不改 gate 或全量兜底。已核 Codex / GPT-6，依据 `7ef8b89b30`；冻结决定未变。结束前工作均提交、前台排空，hooksPath `.githooks`。

最终文档检查：本节 12 links PASS、`git diff --check` exit 0；alpha profile 文档契约本文件 findings=0（全仓既有 322 findings 不扩修），`/tmp/alpha-1761-r8/docs-contract.json`。工作时间约 09:25–10:20 UTC，包含共享 slot 等待和首次既定 180 s 超时；本轮未启动 app/Electron/任何窗口，未 push/PR/merge、上传、发布或部署。

保存前新增直接接线回归：真实 `Plugin.Context.location` 是 `Location.Info`（`packages/plugin/src/promise/plugin.ts:29`、`packages/schema/src/location.ts:19-25`），含 project；文件契约是 Location.Ref。当前 writer 直接序列化 Info 会被 Python 的严格投影 schema 拒绝。既有 `Python projection...` 用例补真实形状及 Ref-only 断言，target 命令 exit 1，`location-ref-red.log`。先提交该正确断言，再仅在 main 写文件时投影 directory/workspaceID；不修改仍待处置的缓存错误断言。

Location.Ref 回归 green：相同新断言未改，main 文件现在只写 directory/workspaceID；`bun test src/main/document-runtime.test.ts` 11 PASS，`bun typecheck` exit 0，日志 `location-ref-green.log`、`ui-types-location-ref.log`。该修正不影响其余用例计数，仍为 282 PASS/1 个待处置错误码断言 FAIL。

r9 裁定续接：调度方 Claude Opus 5.5 明确授权只修实际缓存测试的错误值。`fd16895522` 将预期改为 fixture 实际的 #NAME? 并注明来源，其余断言不变。`cd packages/ui-mac && bun test src/main/office-excel.test.ts` 为 **9 PASS / 0 FAIL**（`/tmp/alpha-1761-r9/excel-green.log`）；移除 cache.merge 返回的 errors 为 [] 后，命名实物用例 exit 1（`assertion-removal.log`），源码恢复后整文件绿。故片 5 既有最终集合合计 **283 PASS / 0 FAIL**（仅本文件重跑，其余沿 r8 证据），不据此冒称尚未完成的真实完整 LO 原子提交旅程、Windows 或默认模型 AC 已通过。

## 切片六：逐页自检、一轮修正与就绪补查

- 依据：[spec v1](spec.md) @ `31cd182e09`，AC-05、06、09、10、13 的本片部分；[design](design.md) @ `7ef8b89b30` §4.5/4.8、R7/R8 及 §10；消费片 4/5 与既有 Read/云识图和 session.synthetic。文档影响为实施证据，仅更新本 canonical plan，不修改冻结设计、受保护规则或其它规格。
- 核对：r9 `Phase: IMPLEMENT` 授权先追加本节并在无未决设计问题时同轮实施；Codex / GPT-6 自核现有 API 与冻结契约，不冒称调度方对本节另有审查。当前未见未决设计问题；#1760 生产 composition 仍为既有集成依赖。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/shared/document-check-records.ts`（新增） | 工作区已有 checkId 的归属、revision、receipt 与报告读写/原子落盘的内部权威；ext/main 共用，不新建公共协议或队列 |
| `packages/ext/src/document-check.ts/.test.ts`（新增）及既有 `document-render.ts/.test.ts`、`document-tool.ts/.test.ts`、`document-register.ts` | 检查当前回执/源/页摘要、全页覆盖和实际视觉结果，诚实降为 partial；固化同任务 revision、恢复既有身份、限制第二轮改稿；Location 订阅 ready，用原 notificationID 调现有 synthetic |
| `packages/ext/src/cloud-vision-hooks.ts`、`plugin.ts` 及既有 `plugin-host.test.ts` | 从现有 Read 图片登记和原生/云转写结局记录页面摘要事实，沿同一缓存/压缩/凭据/拒绝路径；检查卡片使用现有 metadata/title，不加视图 |
| `packages/ui-mac/src/main/document-checks.ts`（新增）及既有 `document-host.ts/.test.ts`、`document-host-bridge.ts` | 原子保存 DeferredDocumentCheck、就绪/重新挂接重放 waiting/admitting、核 admission 身份、终结删除会话、存最终报告；不新增 Session 引擎或服务路由 |
| `packages/ext/src/context-injection.ts` 及清点 snapshot（仅实际登记项改变时） | 同步工具已有说明中的逐页检查、一轮修正、pending 与补查指令；完整技能入口和 legacy writer 替换仍归片 7 |

### 顺序

1. 归档/检查组件及其既有渲染、工具文件用例：真实渲染 fixture 的页图/源/receipt 为输入；通过实际 Read `toModelContent` 形状验证 inspected 证据，缺图/过期摘要/视觉失败/页序不全不能完整盖章。检查与文件下载互不设闸。
2. 主进程 deferred 原子存储、runtime ready 与桥重连重放；ext 直接委托本 Location 的 synthetic，验证 durable 回执的 ID/session/type/delivery/payload。逐个证明断线同 ID 重试、admitted 不再入队、Session 删除与文件变更/丢失。
3. 完成 Location setup/cleanup 与现有工具标题接线；步末跑改变文件各一次。返回前按实际 imports、声明枚举/清点选 wider 一次，至少包括 document-render/tool、host/runtime/桥、plugin-host、util 文档契约、上下文清点；受影响包 `bun typecheck`。全流程只跑相关用例；容量/计时/默认模型旅程归片 8/nightly。

### 风险

- 看见图片的证据必须来自实际模型请求的 Read 图片/已成功转写；render、文本提取或仅路径登记均不够。记录哈希/路径并在报告时重核当前页，失败明确 partial；不另打视觉请求。
- 内存登记不足以支持重启：归属/原稿/修后页图与 pending 均须落盘，再让同 ID 重放；旧桥未收到 admission 时不提前 admitted。新应用实例不声称退出期间在执行。
- 用户修改文件和一轮修正的边界以源摘要核对；pending 恢复查当前文件并说明版本，不能用旧图覆盖盖章。文件/会话消失沿既有错误契约报告/终结，不自动重建会话。
- #1760 的实际 main/ext composition、正式打包退出/围栏/网络、真模型发现/修正溢出、Windows 仍待其交付与片 8；组件模拟断线不替代这些实测。

### 证明

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-05 | document-check、document-render/tool：逐页成功/失败事实、过期图、原稿→唯一修正→复核、完整与 partial、报告 fixes/remaining 留存；真实溢出修复沿片 8 的真实需求 | 快速文件/钩子为 affected PR/nightly；实际模型旅程仅 scenario/nightly | 未读/失败仍 inspected、旧稿被盖章、允许第二轮改稿、丢修正/剩余问题会使断言失败；无模型实物不记整条 AC 绿 |
| AC-06 | 既有实际 renderer receipt/页图由检查消费，检查对页序/摘要/源版本逐项核对 | 文件 integration affected PR/nightly；真实 LO 页数证明沿片 3/4/8 | 伪造页数、页摘要或旧源不能形成完整有效报告 |
| AC-09、10 | document-host 及 ext check：pending 持久化、ready/重新注册 admission、重启同 ID、删除会话、文件更改/丢失、admitted 去重；现有桥传递 | 文件/桥 integration affected PR/nightly；干净安装/断网/退出正式包片 8 | 去原子持久化/同 ID/回执核对/重放/cleanup 任一使对应恢复或去重断言失败；文件 pending 仍可交付 |
| AC-13 | 原生图片路径无额外网络、云视觉成功与失败沿原缓存，组件 fetch spy/既有视觉用例 | 现有钩子 integration affected PR/nightly；正式包出网记录片 8 | 原生路径偷发请求/重复绕缓存或把拒绝当成功会失败 |

### 偏离记录

暂无。开始核对 2026-11-26 10:27:51 UTC，包含 r9 单断言处置；本片局部执行预计约一小时（不含共享 slot/外部集成等待），如实际规模倍增按 brief 返回。所有新增测试 import 模块、fixture 使用字面路径，选取无需改 gate；当前基线缺 `.gate-tests` 的已知限制仅如实报告。


r9 首个实施提交核对：本节消费 `74e2a0aec2` 与恢复 brief `Phase: IMPLEMENT` 的同轮授权，已核 Codex / GPT-6；冻结版本仍为 `7ef8b89b30`，未重新设计。工作区 check 归档成为 main/ext 同一内部权威，pending 原子落盘与真实 ID 桥重放已实现，主 host 直接组合其持久存储；#1760 的生产 bootstrap 调用者仍未交付。必要文件增量：`util/codepuppy-document.ts` 的三种阶段纯数据；既有 `cloud-vision.test.ts` 消费真实 Read.toModelContent/Message/PNG fixture；UI 的既有 tool-card-model/tests 与 zh/en 词条将同一 metadata 投影到原步骤行，不新增 DOM/样式/稿件；原生/云/首方 authority 复用现有持久身份。工具说明库存由既有生成器重生，条目仍 98，实际字节 29833→30180；此前 wider 唯一红为这项机械快照同步，未改阈值。

本提交组件证据：ext 改变的四文件 33 PASS，ui 相关六文件 143 PASS；ext wider 初次 143 PASS/1 个已说明快照差异（日志 `/tmp/alpha-1761-r9/{ext-changed,ui-related-final,ext-related-final}.log`）。两包 typecheck exit 0（`ext-types-final.log`、`ui-types-final.log`）。新增独立真实插件 API 探针已得到正常 durable admission 和相同 ID 精确重试，但 Session 删除后实际抛 `Session.NotFoundError`，与 HTTP 客户端的 `SessionNotFoundError` 不同；下一提交单独保留该正确断言 red，然后只改本功能错误分类。中间两次探针 setup 错误为漏 Location 和把 core remove 的 ID 参数写成对象，均已据实际接口纠正；不归咎于引擎、不改引擎。当前仅保存本片可恢复实现，不声称全部验收完成。


真实 Session 删除回归 red：`cd packages/ext && bun test src/plugin-host.test.ts -t 'document ready admission'` 为 0 PASS/1 FAIL；前两项实际 promise plugin API 的 durable admission 和精确 ID 重试断言均通过，第三项在 Session 删除后抛实际 `_tag: Session.NotFoundError`（`real-admission-final.log`）。回归仅使用当前引擎真实插件宿主、Session 与 promise 适配器，无模型调用或外部请求；既有 host 单元用例的错误输入也改为同一实际 NotFoundError 构造器，保持 session-missing 断言。此提交只保存正确反例与来源，下一提交修改本功能分类，不加入 HTTP 错误兼容分支。

r9 真实删除回归 green：仅把 ext 本功能的分类改为实际插件 `_tag: Session.NotFoundError`，未添加 HTTP 错误兼容分支，未改变 red 的三项断言。`bun test src/plugin-host.test.ts -t 'document ready admission'` 为 1 PASS（`real-admission-fixed.log`）；ui 的同一实际错误构造器用例为 1 PASS（`missing-session-fixed.log`）。随后各改变文件整文件核对：ext 的 document-check/plugin-host/context-injection 三文件 **101 PASS**（`ext-fix-final.log`），ui document-host **8 PASS**（`host-final.log`）。公式检查新增既有 module 文件用例：实际 main 投影生产者建立本 Location 配置/私有 job 根，检查沿该投影取得应用计算回执；保留的实际 LO 工作簿 fixture 提供错误值来源。受控的应用回执/页图只证明报告关联，不冒称一次新的 LO 重算；将错误列表隐藏为 [] 会红。

本片最终相关集合去重 **296 PASS / 0 FAIL**：ext 七文件 146（首轮 144 的快照同步后同名用例转绿，再新增真实 admission 与 formula report 各一条；改变的三文件最后已整文件 101 PASS，其余四文件沿 `ext-related-final.log`），ui 六文件 143（`ui-related-final.log`；错误输入改为真实构造器后 host 八条最后重核），util 文档契约 7（`util-final.log`）。没有把迭代/target/removal 结果重复计入 PASS，也没有重跑无关整层。三包 `bun typecheck` 均 exit 0：`ext-types-checked.log`、`ui-types-final.log`、`util-types-final.log`。片 5 单断言修正的 9 PASS 单列，本轮合计 **305 个唯一相关用例 PASS**，不将片 5 的 r8 集合重复累加。

八条本片 removal（`python3 /tmp/alpha-1761-r9/removal-six.py`）均 exit 1：visual-evidence（无实际看图不能生成完整报告）、source-digest（旧图不可盖新源）、one-correction（不得用 revision 0 绕一轮）、durable-pending（无落盘文件不能恢复）、same-notification（改通知 ID 后交接不能完成）、admission-identity（错误 ID 不得 admitted）、native-vision-fact（原生 Read 的实际证据）、formula-receipt（不得把实际错误列表清空）。结果在 `removal-six-results.json` 与各 `removal-*.log`；没有进程超时，same-notification 为组件的未交接状态断言等待终结，非耗时性能断言。变体均在 finally 恢复原字节，恢复后的对应文件整文件 green 如上。另加本轮片 5 的 errors=[] 单独 removal，合计 **9 arms red**。

偏离/集成边界：新增 `ui-mac/shared/document-check-records.ts` 是 main/ext 对归属、覆盖与当前源/页摘要核对的单一权威，避免复制同一判定；新增 `main/document-checks.ts` 的记录不是 Session 队列，重试仅在既有 runtime ready/桥重挂时交同一 notificationID 给现有 synthetic。main host 的私有 composition 参数收敛为 documentRuntimeRoot，内部组合已有 callbacks，不修改公共 DocumentHost 或引擎 API。实际 Session 错误入口只据本轮真宿主事实更正，未归因 owner；同链新 import 为 ui 测试消费 core 的窄错误构造器，不进生产依赖。没有改 protected ADR、其它规格、另一仓、下载/发布/部署或生产引擎路径。当前 LO 下的新完整 OfficeExcel.recalculate 原子提交、之前取消的 Word 目录标题 rerun、正式 #1760 wiring、许可发行/relay、Windows/退出/出网及默认模型真实改稿仍归既有集成与片 8，未以组件 PASS 冒充 AC 全部完成。

最终文档核对：14 个相对链接 PASS；从 canonical alpha profile 派生仅覆盖当前 checkout 的临时 profile（`/tmp/alpha-1761-r9/profile.yml`，未改仓库配置）运行 check-docs-contract，当前 plan findings=0，输出 `worktree-docs-contract.json`。全仓既有 69 errors/253 warnings 与此前相同，不扩修；最初直接 canonical profile 指向主 checkout 的结果未作为本 worktree 证明。`affected-tests --list` exit 2，原因仍为本旧基线缺 `.gate-tests`（`affected.scope`），无 PR scope line，ship 合并已有该文件的 origin/alpha 后处理，不改 gate 或全量兜底。已核 Codex / GPT-6；执行约 10:27–10:55 UTC，约 28 分钟，未倍增；所有前台命令完成后返回，hooksPath 保持 `.githooks`。

## 切片七：默认制作入口、旧 writer 消费者与目录集成

- 依据：[spec v1](spec.md) @ `31cd182e09`，AC-01..05、09、11、12、14 的入口/消费者部分；[design](design.md) @ `7ef8b89b30` §4.1/4.8、R12、§8/§10；Issue #1761。片 1–6 由调度方独立审查，本片仅在其上切换必要消费者，不处理未返回的审查发现。
- 核对：`f9e0b79b40` · Codex / GPT-6，r10 `Phase: IMPLEMENT` 授权本节计划后无设计待决即同轮实施；核对实际调用链，未见新增设计问题，不冒称调度方另行审查本节。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/resources/factory-skills/office-docs/SKILL.md`、`factory-skills/cloud-capabilities/SKILL.md` | 总入口改为七个固定技能的短路由；默认制作/编辑直接用随包环境与原权限面，用户模板优先；六种成品、自检/一轮修正/pending 补查、已授权 OfficeExcel 操作；不要求启用 MCP 或再问一次执行确认。cloud-capabilities 原文档行只指向此入口，不留“创建一律用 MCP”的旧指令 |
| `packages/ui-mac/resources/office-mcp/server.py`、生成的 `tools.json` | 从工具声明/dispatch 删除四 writer 及其私有不可达实现/常量/import，保留三个 reader、增强 Excel reader 与四操作；不留 alias 或扩大 JSON writer；运行原 gen-office-mcp-tools 生成声明 |
| `packages/ui-mac/scripts/build-office-runtime.ts` | 构建烟测先用同一随包 Python 文档库/OfficeExcel 生成真实样本，再经原生产命令的 stdio reader 读回；不以 import/握手替代读回。样本验证 Python/reader，不假称默认模型制作路线或正式成品质量；不引入 Node 路径或 DocumentAssets 构建循环 |
| `packages/ui-mac/src/main/office-mcp.test.ts`、`office-mcp-tools-snapshot.test.ts`、`attachment-read-roundtrip.test.ts` | 旧 writer 的正向/版式断言随旧行为替换/删除；保留实际文件生成→reader 读回、路径权限、Excel 操作与错误报告；新增四 writer 不在列表且直接调用 unknown、不写文件；schema drift 改测保留 reader 字段。附件往返只切换样本制作端，暂存/指令/读取/时间线全链不改 |
| `packages/ui-mac/src/main/codepuppy-sidecar-wiring.test.ts`、`packages/core/test/codepuppy-mcp-runtime.test.ts` | 同步实际声明工具集合/未连接前声明/真实 server.py 消费者；core 只选相关三个用例，不跑同文件计时容量旅程 |
| `packages/ui-mac/src/main/codepuppy-factory-skill-hygiene.test.ts`、`factory-skills.test.ts` | 删除旧 writer 形状/措辞漂移检查，保留真实发现、来源/许可、空壳与其它云能力断言。文档路由的证据是实际发现和人工逐项核读/制作读回，不再新加正文措辞/标题数量断言 |
| `packages/ui-mac/test-component/session-rail-artifacts.cases.ts` | 原 Excel writer 正向产物夹具换成持久首方 document receipt，维持本机文件行、缺失提示、点击预览等原用户结果。历史显示/旧 writer 无回执反例与第三方同名政策反例均非正向制作消费者，保留 |
| 原 `packages/ui-mac/scripts/sync-catalog-snapshot.mjs` 的两个生成输出（仅生产者实际已发布本契约时） | 只运行现有验签同步器消费现有发布；核实际 tools/描述/digest。未交付则记录版本/差异 pending，恢复本次无关生成差异，不手编快照或同步锁，不改 alpha-web |

### 顺序

1. 入口与工具面/构建消费者一并切换：以真实随包库生成样本，替换同模块旧行为测试并重新生成 tools.json；先改变用例，再整文件。入口正文以源文件核读记录六路由、模板优先、环境路径、检查/补查与无额外确认，不把字句断言当成产品质量证据。
2. 切换附件与 UI 正向夹具、声明枚举；各改变模块整文件一次。已有 artifact receipt/watcher/Read 行为保持原组件责任，仅跑必要消费者。最后 wider 一次：factory 包装/来源、office 声明/sidecar、附件和实际受影响 UI 模块，ext 只跑实际受影响指令消费者；core 三个 named 用例与 ui/ext 的 applicable typecheck。
3. 运行原目录同步器并只读核对实际发布版本，记录外部依赖；运行 `affected-tests --list`（旧基线缺 .gate-tests 仍仅报原因）、文档链接/契约与 diff 检查，按切片独立提交。removal 只跑被改行为的命名断言，不跑全套、模型/安装包/LO 或计时旅程。

### 风险

- 不能只删 advertised 定义：dispatch/不可达 writer 与烟测/附件输入同步，reader 必须读回真实文件；未知 writer 不得写出任何新文件。工具 manifest 仍由 server.py 生成，server v2 随所有切片共同发布，不伪称中间提交已发布。
- 构建顺序中 Office Python 先于 DocumentAssets，因此烟测不递归启动资产构建或借测试 fixture 充生产资源；默认用户模板路径仍完全来自 environment/资产锁。
- 旧目录源/快照是其它仓拥有者的发布实物依赖，不能为让本仓测试绿而手编定义、修改 digest 或放宽守卫；未完成目录集成明确 pending。审查范围 1–6 不混入本片 commits。
- 本片不证明九次默认模型成品指标、真视觉修复或干净打包平台验收；这些仍归片 8。冻结 gate 不改，实际测试条数如因删除旧行为而减少，回执交调度方处理其门控拥有面。

### 证明

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-01..04、12 | 原入口文件逐项核读；真实 dev/packaged 七技能发现与许可；buildOfficeRuntime 制作→四 reader 读回及原有模板/资产身份核对；附件真实往返 | 文件/stdio integration affected PR/nightly；正文证据为命令/人工检视；默认模型成品/模板保真旅程片 8/nightly | 删除制作阶段或 reader、改坏源路径/声明、丢模板/技能/许可都会触发实际文件/读回/发现断言；不以文案宣称 9/10 等数值 |
| AC-05、09 | 六路由指向现有 render→Read/vision→check 与 pending 先交付/就绪补查；默认脚本不依赖启用 MCP 的入口核读，已有环境/自检组件与来源守卫相关回归 | 入口正文一次性检查；相关组件 affected PR/nightly；真实无安装/修复溢出片 8 | 旧 writer 工具回归重现、无真实样本读回或将旧 writer 产物当 receipt 会使对应检查红；文案不能代证实际模型行为 |
| AC-11、14 | 真实 Office 工具清单不再 writer、Excel ID 唯一、五 Excel 工具、default-disabled 不变；社区源码许可/七技能许可及目录原同步器实物核读 | stdio/manifest/source 文件 integration affected PR/nightly；目录字节集成依赖生产者 | writer 在列表/dispatch、manifest 跟 server 不一致、出现第二 Excel 或许可缺失会红；发布未就绪不改快照伪造通过 |

### 偏离记录

暂无。开始 2026-11-26 10:56:52 UTC；预计约 45 分钟（不含外部等待）。只追加本片与其证据，不修改前六片实现或冻结决定。


r10 实施核对：`f9e0b79b40` · Codex / GPT-6，按本轮 `Phase: IMPLEMENT` 授权同轮计划/实施，未出现新设计问题；首六片审查发现仍等待调度方另轮交回。总入口改为六种成品与主题的短路由，默认随包环境/用户模板优先/同一权限流/逐页检查/至多一轮/pending 先交付再原会话补查；cloud-capabilities 的表格及旧“改用四 MCP”段落同步，不把海报排版与照片/插画生图混为同一入口。真实文件核读材料 `/tmp/alpha-1761-r10/entry-inspection.txt`，不是新增措辞测试。片 1 的七技能/许可与其来源锁不变，根路由为本应用原创，无复制其它技能正文。

server.py 的四 writer、只供它们使用的私有 helpers/常量/import 已删除（17 个保留函数）；四 reader、Excel 五工具及原路径授权/unknown-field 判定保留。`tools.json` 由原 `gen-office-mcp-tools.ts` 重生，server 版本沿本次共同发行的 v2。未知 writer 直接调用也应 unknown，不能写成品。构建脚本新增可复用的样本制作函数，三处消费者（构建、stdio 模块、附件暂存往返）用同一随包库/OfficeExcel 实际生成；默认用户制作仍由七个技能负责，不把 smoke 的 Python 空白样本当作默认模板或质量证明。

首次相关文件集的两个红分别为旧段落残余 `office` 引用/旧 MCP 正向措辞，以及根路由重复 Python import 名被已有 cloud-tool 名清点误认；已保留仍有效的云端退休/复核断言，移除旧 MCP 制作承诺并把模块具体 import 留给原 xlsx 技能单一权威，没有新增工具 allowlist。真实构建读回另捕获移除 writer import 时遗漏 reader 授权仍用 os，红为 `name 'os' is not defined`；symtable 只读核对显示唯一未绑定全局 os，已保留此 import 并重生摘要，未改任何失败断言。共享 slot 正常排队并取得执行，没有取消；恢复后的制作→四 reader/附件两文件 **13 PASS**（`readers-green.log`），真实宿主命令/Python/库/licence 检查仍执行。面板原正向 writer fixture 换成首方 receipt，宿主 **16 PASS**（`panel-green.log`，包含 29 个子进程 Solid+happy-dom 用例）；core 只选三个声明/真实 server 消费者 **3 PASS**（`core-related.log`），未跑计时/容量/引擎全旅程。

目录依赖实物：`bun packages/ui-mac/scripts/sync-catalog-snapshot.mjs` exit 0，实际验签发布版 **2026-11-18.1 / 26 entries**（`catalog-sync.log`）；四条 Office tools/描述仍有原 writer，Excel 仍是旧两工具，尚未包含本票新 server/intake/digest 契约。同步只改 fetchedAt，已用 scoped git restore 恢复本次生成的无关差异，目录与锁均不提交；没有手编快照、修改 alpha-web、发布或上传。交 §8 已列 alpha-web 生产者，发布后再跑同一同步器；本次不同步成功冒称目录字节集成完成。


r10 最终证据：恢复后的 wider 一次性命令为 `cd packages/ui-mac && gate slot -- bun test src/main/office-mcp.test.ts src/main/attachment-read-roundtrip.test.ts src/main/office-mcp-tools-snapshot.test.ts src/main/factory-skills.test.ts src/main/codepuppy-factory-skill-hygiene.test.ts src/main/codepuppy-sidecar-wiring.test.ts src/main/office-runtime-lock.test.ts src/main/codepuppy-office-instance.test.ts src/main/codepuppy-skill-packaging-census.test.ts src/renderer/codepuppy-ui/session-rail/artifacts/local-artifacts.test.ts src/renderer/codepuppy-ui/session-rail/artifacts/session-rail-artifacts.test.ts`，**131 PASS / 0 FAIL**（`ui-related-final.log`，没有重复累计已跑 target/子进程）。ext `bun test src/policy/identity.test.ts` **18 PASS**；core `bun test test/codepuppy-mcp-runtime.test.ts -t 'Office declarations bind|the command main writes|the real server.py'` **3 PASS**；共 **152 个唯一宿主用例 PASS / 0 FAIL**。真实 Solid 子进程 29 PASS 是面板宿主断言的一部分，不再加进总数。ui/core 各在包目录 `bun typecheck` exit 0（`ui-types.log`、`core-types.log`）。gate slot 仅运行这些相关文件/有限变体，没有 gate run、bin/check、全层/全套或计时容量旅程；所有排队均等待取得 slot。

新增的 root `office-docs` 稳定名字/真实路径断言落在原 document skill assets 的 dev/packaged 用例，验证引擎确实能发现总入口，不测正文措辞。正文最后核读明确区分本地制作与沿原视觉服务的鉴权/缓存/拒绝/计费，避免将 HTML 自检说成无云视觉费用；没有新确认或模型切换。旧行为替换导致本轮实际文件计数为 office-mcp 11、factory-skills 26、hygiene 19；删除的均为原 writer/额外确认/过期格式能力措辞检查，其它断言保留。`scripts/gate-files.tsv` 为冻结 gate 面，未修改；若旧静态计数需要同步由调度方处理，不放宽阈值或以恢复旧 writer 让门绿。

五个有效 removal arms：writer-advertised（列表重新出现 writer 则 not.toContain 红）、writer-dispatch（恢复可调用入口则 explicit refusal 红）、reader-readback（读回空正文则构建 smoke 报缺 Runtime check）、receipt-panel（跳过持久 document metadata 则真实面板行断言红）、route-discovery（把根技能稳定名字换掉则 dev/packaged 真实发现断言红）。前 3 的行为命令和全部最终日志见 `/tmp/alpha-1761-r10/removal.py`、`removal-*.log`；后 2 的有限 follow-up 记录在 `removal-followup-results.json`。面板首次命令缺 `./` 前缀只报找不到测试文件，该次不算行为 red；修正为实际 cases 路径后只跑命名用例，得到明确 toEqual 失败。没有进程超时、未放松生产守卫，所有变体 finally 原字节恢复；恢复后的 131 文件集合已通过。

AC 对应的贡献与边界：AC-01..04/12 的默认路由、七技能/许可/模板入口实际发现和四格式原生库读回已核；并非默认模型的 9/10、10/11、11/12 指标。AC-05/09 的 render/Read/vision/check、一轮与 pending 补查说明接到现有入口，实际工作流组件沿片 4/6 的证据，正式 #1760 wiring 与真实模型改稿仍待集成/片 8。AC-11 的 Excel 五工具/唯一 ID、保留操作与 reader 已由 stdio/声明/实例用例核对；原始许可与排除文件由现有发现、原 runtime 的逐发行包许可检查证明（AC-14）。目录字节/Excel re-intake/digest 仍归已列 alpha-web 发布依赖，不冒称通过。未重开其它规格或受保护规则；首六片旧文件仅按本节计划切换具名消费者，未混入尚未返回的审查修正，无额外文件偏离。

文档影响仍为入口行为与实施证据：canonical 本节及原两个 runtime skill；16 个相对链接 PASS，alpha profile 派生当前 worktree 的 `check-docs-contract` 本 plan findings=0（`docs-contract.json`），全仓既有 69 errors/253 warnings 不扩修。`affected-tests --list` exit 2：本旧基线缺 `.gate-tests`，无 scope line（`affected.scope`）；按 brief 留 ship 合入已有该文件的 origin/alpha，不改 gate。已核 Codex / GPT-6；工作从 10:56:52 UTC 开始，约 20 分钟（含共享 slot 等待），未倍增。目录发布/正式双平台与模型验收去向不变；未 push/PR/merge、发布或部署，无新 OPTIONAL。

最后一次仅对视觉计费措辞的同步后，`cd packages/ui-mac && bun test src/main/factory-skills.test.ts src/main/codepuppy-factory-skill-hygiene.test.ts` **45 PASS / 0 FAIL**（`instructions-final.log`），不重复加总。最终文档契约输出 `docs-contract-final.json` 的本 plan findings=0；diff 检查 exit 0。所有前台执行/slot 已终结，hooksPath 仍为 `.githooks`，当前变更只含本节具名的 14 个文件（含 plan），目录两个生成输出没有变化。

## R1 审查修正（r11，切片一至六）

依据恢复 brief 的逐项采纳 A1..A10、B1..B8，冻结规格/设计不变；切片七保持其独立提交。开始 2026-11-26 11:15:48 UTC，预估约 90 分钟，先保留各正确反例再修生产代码，现有模块测试中添加用例；不跑全套或 gate run。A3 的本功能 retry 可以独立实现，#1760 现有 action 的生产代码在本分支尚不存在（`util/codepuppy-connector-launch.ts` 仅数据定义；实际 preload/main 无 connectorLaunch.retry 实现），接线须沿该拥有者的冻结面，不新增 DocumentHost/引擎 API 绕过。

A1 red：新增既有 document-resources.test.ts 的真实 electron-builder 26.15.2 FileMatcher/copyFiles 用例（实际依赖解析，非 cpSync 模拟）及 afterPack 缺 npm 树的反例。`bun test src/main/document-resources.test.ts -t 'real electron-builder copier|afterPack rejects'` 为 0 PASS/2 FAIL（`/tmp/alpha-1761-r11/A1-red.log`）：前者实际丢根 node_modules 后 readDocumentAssets 报缺文件，后者当前 afterPack 在 win32 直接成功。这次只提交反例，下一提交加明确 npm FileSet 和真实打包目录资产验证。正式 package:mac 目录构建涉及完整引擎/签名资源，本轮选择 brief 允许的 closest real-copier 证据，不启动应用/Electron 窗口。

A1 green：明确根 npm FileSet 并在 afterPack 对 darwin/win32 的真实 Resources 路径先执行 readDocumentAssets；相同新断言不改，既有文件 13 PASS（A1-green.log）。删除 FileSet 即实际 copier 缺树；删除 afterPack 检查即缺树反例不再拒绝。证明层为真实 copier + afterPack 组件，未冒称完整 app 包。

A2 推断确认（一次固定源码读取）：`/tmp/alpha-1761-r11/link-source-confirmation.json` 记录 LibreOffice tag `libreoffice-26.8.3.1` 的 sc/inc/global.hxx、LinkUpdateModes.idl、Writer.xcs 及 SHA-256。Calc enum 为 LM_ALWAYS=0 / LM_NEVER=1；Writer 配置 Writer.xcs:1110-1138 明确 2=Never，因此“Writer 2 可能自动”前提为假，不改为 UNO 常量 0（该常量用于另一个 API）。新增原 fonts 文件中的实际 XML 解析断言要求 Writer=2、Calc=1；target exit 1（A2-red.log），只失败于 Calc 目前为 0。下一提交只改 Calc 到其 never 值，保留 Writer 已正确值。

A2 green：同一 XML 断言未改，Calc Link=1，Writer Link=2；fonts 文件 4 PASS（A2-green.log）。原生字体/替代/宏/更新检查仍保留。

A3 red：既有 runtime 文件新增 explicit action 用例，当前缺 retry，target exit 1（A3-red.log）。要求仅 failed 才重开一次 preparation，preparing/ready 不启动，且没有自动循环。下一提交只补本功能方法；#1760 action 仍为具体未实现接线依赖，不冒称完成。

A3 runtime green：原断言不改，runtime 文件 12 PASS（A3-green.log）。retry 仅 failed → 同一准备过程，未新增自动循环、工具/API 或第二下载器；action 接线待 #1760 拥有者。

A4 red：原 runtime 文件三种真实临时目录场景（extract-failure、verification-failure、dispose/cancel）均留下 stale/current candidate，target 0 PASS/3 FAIL（A4-red.log）。修正将只删除本 runtime 的 unpublished candidate，准备开始清遗留前缀；Location 将验证转给另一活请求者时仍是同一次共享准备，不把候选误删为其它消费者造成失败。

A4 green：runtime 15 PASS（A4-green.log），提取失败、验证失败及退出后的候选均清除，原跨 Location 转交仍通过。清理仅应用私有 candidate 前缀，不删除已发布 destination；无新下载器/用户操作。

A5 red：既有 runtime 文件在真实 rename 边界观察 candidate 的 marker（仍委托原 fs rename，不靠时间等待），当前 marker=null，target exit 1（A5-red.log）。下一提交在候选内完成 marker 并再次检查取消后才 rename；复用已发布目录不重新暴露半份 marker。

A5 探针修正：Bun 的 fs.promises 对象 spy 没有截住 node:fs/promises 的命名导出，首次 red 不能作为顺序证据。一次标准库探针确认直接 spy 模块命名导出会被命中；测试只改观察接线，marker 断言保持不变，并新增必须实际命中边界的前提断言。恢复原生产顺序后 target 仍 exit 1，命中 rename 而 marker=null（A5-real-red.log）。此提交只改测试接线，随后应用同一 marker-before-rename 修正。

A5 green：正确模块导出探针实际命中 rename，marker 在候选内已完整，runtime 文件 16 PASS（A5-real-green.log）。生产实现没有为测试增加新端口。

A8：新增原 runtime 文件的 ready→dispose→同 userData 新 runtime 实例用例，current 直接通过 extract=0/verify=1（A8-green.log）；这是原有行为的补证，无需为了制造 red 改坏代码。

A9 runtime red：未发布 manifest 当前在构造器 throw；复用已发布目录验证失败当前直接 failed，target 0 PASS/2 FAIL（A9-runtime-red.log）。分两个生产提交修正，均不添加无限自动重试。A9 的共享 cache 要求与仍冻结的 §4.10/R13 明文“{{JOB_FONT_CACHE}} 替换为本 job 内缓存”相冲突；该部分需设计拥有者同步裁定，不能悄悄改 Python 投影契约。Windows 字体只在准备时写入则与 §4.2 已一致，将独立修。

A9 missing-pin green：构造不抛、query 返回真实 unknown failed，未访问下载器；target 1 PASS（A9-pin-green.log）。无 pin 时不虚构活跃 Python 投影，实际环境查询仍明确拒绝缺少的绑定。

A9 published-repair green：原两项 runtime 断言不变，文件 19 PASS（A9-runtime-green.log）。仅已发布目录验证失败时丢弃并从同 pin 重提取一次；新 candidate 再失败即 failed，不循环。

A7 原生材料确认及 red：一次 fontTools TTFont 读取四份随包实际 TTF 的 nameID 0（缓存中已有 FontTools，无安装/下载），Sans 两字重为“© 2014-2021 Adobe ... Reserved Font Name Source”，Serif 为“© 2017-2024 Adobe ...”；`font-copyright.txt` 保存输出。对 NOTICE 的 holder 一次性核对断言失败（缺 Adobe）；文档证据不新增正文措辞单元测试。下一提交用实际 copyright holder/年份替换 Noto Project Authors。

A7 green：NOTICE 保留实际四个 nameID 0 的完整 copyright 文本（包含 Sans 的 RFN 原文），一次性 fontTools 对照 4/4 PASS（A7-green.log），OFL 文件不改。

A6 authority 核对：alpha-work domestic-cloud-connectivity design §4.11.1:573-574 的当前联合有 ocr-model、无 darwin-x64。既有 util 文档文件添加类型层回归，`bun typecheck` 对 OCR ID 和 no-Intel 断言给两个错误（A6-red.log）；不是用手写数组当运行期校验器。下一提交只同步纯数据联合。

A6 green：仅同步 union 到当前权威，无新下载/校验实现；util typecheck exit 0、文档文件 8 PASS（A6-green.log、util-green.log）。red 输出还包含 expect 对静态 false 的衍生类型错误，核心前提仍是 OCR 不被接受与 Intel 仍被接受。

A10 red：资源配置目标轴的现有 resources 文件新增 Windows/Mac FileSet 断言，target exit 1（A10-red.log）：当前 Win 没有专属入口且全局按 host 选源。原“一份 runtime”断言同提交消费 global+mac 最终合成配置，不保留生产旧布局兼容。下一提交将两平台入口放到 electron-builder 的平台层，并在 Windows workflow 复用仓库已有 setup-uv 固定 action SHA（不触发 workflow/发布）。

A10 green：target FileSets 与 afterPack/copier 在 resources 文件 14 PASS（A10-green.log），不再根据 mac host 把 arm64 Python 拷入 Windows 包；uv 仅增加固定 action 安装步骤。没有运行/发布 Windows workflow，Win 实机包仍按既有计划待验。

A9 Windows font rewrite red：既有 ext renderer 文件用实际模板/页图和原 profile 生成器，正常 Office render 调用了会修改 runtime 字体的 installer，target 1 FAIL（A9-fonts-red.log，实际 1 次）。下一提交渲染仅建私有 profile；Windows 四字体仍由 main 准备/验证负责，不在并发 render 中重写。

A9 font render green：原 installer 调用反例不改，renderer 文件 6 PASS（A9-fonts-green.log）；字体复制仅留准备器，render 私有 profile 不再修改共享 Windows runtime。

B1 red：既有 document-host 文件保留真实 pending 落盘，重开时改用真实 createDocumentRuntime（仅 ensureFile/extract/固定验证回执受控）。当前启动及订阅未调 query，target exit 1（B1-red.log），先在同步真实方法边界断言失败，不以任意等待制造超时。下一提交仅对 waiting/admitting 所属 Location 发起既有 query。

B1 green：真实 runtime 通过 pending 启动和订阅 query 进入准备并只 acquire 一次，host 文件 9 PASS（B1-green.log）。只启动实际 waiting/admitting 的文档需要，admitted/其它项目不触发；没有新增队列/引擎接口。ext 检查组件的 runtime fixture 补既有 query 方法以符合私有依赖。

B8 确认：冻结 §4.3:146 明确首次文档 environment 查询才触发准备，普通库/reader 不等待 LO。新 runtime 反例表明只发 Python 投影已调用 query，target exit 1（B8-red.log）。原投影 ready 用例同提交显式调用 query，代表真正文档需要；下一提交移除 Python 投影发布的隐式 query，普通 environment/渲染及 B1 pending 仍走既有显式 query。

B8 green：runtime 20 PASS（B8-green.log）；发布投影仅提供本地环境，不触发大文件准备，文档 environment/补查的 query 保持。源码 §4.3 已作首次使用裁定，不按推断保留 eager 行为。

B2 一次实物确认：共享 gate slot 运行 5 个公式的小工作簿，实际 LO 26.8.3.1 将 =0.10+A1→=0.1+A1、=sum('Sales'!a1)→=SUM(Sales!A1)、='Sales'!$a$1→=Sales!$A$1，双引号 MiXeD 保持，#REF! 改为 #ref!。命令/原稿/计算副本/输出在 `/tmp/alpha-1761-r11/formula-confirmation/facts.json`，未再跑第二次 LO 或把它加为慢测试。原 Excel 文件三个 normalization 用例均 red（B2-red.log），并保留字符串大小写/不同数值不能等价的反例。下一提交以 Decimal 和 tokenizer 类型规范化，不改原稿公式或未知公式的完整性错误。

B2 green：同一三项实物规范化及字符串/数值负对照不改，office-excel 文件 12 PASS（B2-green.log）。只规范 token 语义，Decimal 不引入浮点误差，原 XML 公式与非目标 parts 的真实 fixture 断言仍通过。

B3 red：真实插件宿主里成功合并 cloud + 合法项目 Office 声明，但文档 provider 尚未发布，当前异常把 cloud 也降为 UNVERIFIED，既有 sovereignty 路径出现第三方 by-name 原因；target exit 1（B3-red.log）。下一提交仅隔离文档环境获取错误，原配置/身份检查继续沿原责任。

B3 green：provider 获取仅单独 log，MCP merge/ownership 不再全局降级；同一真宿主断言未改，plugin-host 文件 55 PASS（B3-green.log）。首方文档仍须真实绑定，未添加伪成功 provider。

B4 red：原 document-tool 文件经真实 Location register→renderer→tool 入口，先证明渲染期间 active=true，再分别返回 conversion/timeout；两项结束后仍 active，target 2 FAIL（B4-red.log）。下一提交只清理失败/超时的活动会话标记，后续工具标题恢复原分类。

B4 green：同一 register/tool 反例不改，document-tool 文件 3 PASS（B4-green.log）；pending、failed/timeout 或抛错都释放活动标记，rendered 继续等最终检查。

B5 red：原公式报告用例追加同一实际工作簿的合法绝对路径别名（含 ./），保留原错误列表拒绝断言；当前仅字符串比较而拒绝，target exit 1（B5-red.log）。下一提交两边 realpath，与 ext 的同一文件语义一致。

B5 green：两侧 realpath 后，原公式错误/摘要负对照保留，document-check 文件 4 PASS（B5-green.log）。

B6 red：一次真实 generator 入口探针克隆固定 2.3.2 wheel，仅将 workspace 的 temp_path.replace 调用作受控 source drift；在 /tmp 脚本副本内覆盖该变体 hash 以单测适配层，生产 hash 守卫未动。当前生成器仍输出 161 文件、静默漏 save guard，独立断言 exit 1（B6-entry-red.log）。新增原 Excel 文件的最小 patch-guard 用例，下一提交每个 text.replace 都验证唯一 anchor，并在 sources.json 明记 scan.py 的局部 xmlns 适配。

B6 green：真实 generator 重生 161 份源，Python 结果字节未变，sources.json 补 scan xmlns 适配出处；缺锚点的真实入口拒绝，office-excel 文件 13 PASS（B6-green.log）。全部 save/digest 适配以唯一 anchor 为前提，不再静默省略。

B7 cache red：原 office-excel 文件两个原生 Python 子进程用例，以真实原稿/LO 缓存 fixture、受控执行边界验证原子写入。修正子脚本缩进后真实 red 为权限 0640→0600 以及 SIGTERM 留下临时文件（B7-cache-red.log，2 FAIL），不是以子进程语法错误充当证据。下一提交只保护缓存 commit 的权限与终止清理。

B7 cache green：office-excel 文件 15 PASS（B7-cache-green.log）。同一原子替换前保留源权限，commit 临界区 SIGTERM 转为退出并执行 finally 删除临时文件，随后恢复原处理器；真实缓存与原稿保真断言保留。Windows ACL/实机验证仍归既有平台验收。

B7 cursor red：原 stdio 模块新增以真实工具生成的 Data 游标续读、不再传 sheet 的用例，现工具把同一游标套给 Summary 而拒绝，target 1 FAIL（B7-cursor-red.log）。下一提交由 OfficeExcel 单一拥有者从它生成的不透明游标还原 sheet，再走原 source/binding 校验；stdio 仅委托，不另抄校验。

B7 cursor green：stdio 原文件 12 PASS（B7-cursor-green.log），未指定 sheet 的续页只回到原游标工作表。cursor 的 sheet 来源/绑定仍由 OfficeExcel 所有，工具 schema 不增字段，tools.json 仅重生 server 摘要。

B7 layout red：既有 renderer 的三个变体（计算失败回执、坏回执、子进程异常）在真实 xlsx 模板/两张实际 PNG 上均提前 failed（B7-layout-red.log，3 FAIL）。首次临时模板名写错已纠正后才取得此行为 red；下一提交保留源版本守卫，让计算不完整成为明确 diagnostic，并继续布局渲染。

B7 layout green：renderer 文件 9 PASS（B7-layout-green.log）。失败/无效回执/进程异常均继续布局并明确计算不完整；成功才写 recalculationId/缓存诊断，pending 流程与源版本变化拒绝仍保留，不把旧缓存冒称重算成功。

A1/A10 消费者补齐 red：最终 related 搜索找到现有 mac-target-arch 的全局 Office FileSet 假设，以及原 afterPack 原生资源 fixture 缺新必需 document-assets。具名相关变体 4 PASS/2 FAIL（A10-consumer-red.log），这两处是同调用链必须同步的测试消费者，补进具名文件列表；不改变它们的架构/缺 ripgrep 拒绝断言。

A1/A10 消费者同步：原 mac FileSet 用例消费 global+mac，真实 asar fixture 补随包资产；全文件首轮 39 PASS/1 FAIL 显示另一旧 Win 完全免检断言，改为仍不适用的 Linux，Win 新必检行为由 A1 的真实 afterPack 正反两臂负责（follow-up 1 PASS）。没有删除原生架构/asar/ripgrep 断言。真实完整资产包装补证 `gate slot -- bun /tmp/alpha-1761-r11/package-copy.ts` exit 0：生产 electron-builder copier 从 native build 拷贝 593 份资产（npm 580 份），所有摘要/许可通过，并执行真实 afterPack 的 Windows Resources 路径（package-copy.log）；这是 closest real-copier + afterPack，不是完整 package:mac 目录构建或 Windows 实机包。

最终 related 首轮 UI 272 PASS/6 FAIL，均为 release-source 旧临时包缺新配置直接依赖（Cannot find module src/main/document-resources）；本轮配置消费者同调用链，补列此既有测试文件。其六个 beforePack 原断言保留，只复制两份真实资源模块并把原“无条件放行的 win32”调用改为仍无关的 Linux；Windows 资产核对已有 A1/A10 的专用真实正反臂。其它 17 个文件已绿，不为它们重复全跑。

计数工具范围缺口：依授权对四个实际变更条数的登记行创建临时 scoped view，执行原 bash scripts/assert-gate-files.sh --update；四个文件均绿（12/19/26/55），但脚本 :312 硬性要求至少 25 个文件，exit 1，all-or-nothing 未写回。finally 已恢复原登记簿全部字节。不扩跑 21 个无关文件，也不改冻结脚本/阈值；需要 gate 拥有者提供已有 scoped-update 入口或授权机械 count 同步。core 行另有禁止本轮跑的时序/容量用例（:265 等），新 trusted Python case 已具名通过，不假造全文件 25 PASS。

release-source 消费者 green：保留六个 release/架构顺序断言，复制真实资源模块并用 Linux 代表不适用平台，原文件 14 PASS（release-consumer-green.log）；UI 其余 17 文件的 264 项此前均绿，当前 18 文件合计 278 项有独立通过证据，没有扩跑无关文件来凑 gate 最低数。UI typecheck 再次 exit 0（ui-mac-types-final.log）。

### r11 返回核对

已核 Codex / GPT-6。各 finding 的 red → green 提交如下；同一文件的 PASS 数只列最终行为证据，不累计中途重复执行。原断言除经实物推翻的 Writer 推断外未放宽；A8 是当前已有行为的新增补证。红臂就是修正前实际失败的命名用例/一次性核对，不把语法错误、错误模板路径或未命中 spy 作为有效 red。

| 项 | red 提交 → 实现/补证提交 | 当前证据 |
| --- | --- | --- |
| A1 | fcac66b6e1 → 4f91e7fa5f | resources 14 PASS；真实完整 copier 593 份 + afterPack PASS |
| A2 | 10a6bdd0e5 → 49b9ff5cfd | fonts 4 PASS；固定 LO 源码证明 Calc 1 / Writer 2 = never |
| A3 | 1676f656d9 → d217ecc97c | runtime 20 PASS；retry 仅 failed；#1760 action 接线待实现拥有者 |
| A4 | 952d04a8f9 → 712fa5ff00 | runtime：提取失败/验证失败/取消三红臂转绿 |
| A5 | 31b7f32e05、85a43b5974 → 6570d922c9 | 以实际命中 rename 的第二探针为有效 red；marker-before-rename 绿 |
| A6 | ce95f64368 → 73d6522ab3 | util 8 PASS + typecheck 0；联合按现权威同步 |
| A7 | 0ec245f900 → 5d77da831e | 四份真实字体 nameID 0 对 NOTICE 4/4 PASS |
| A8 | 75772d661d | 重启 extract=0 / verify=1，原实现已绿 |
| A9 | bd74623058、ebd2340c51 → 3d622c1225、cd5246cca6、dd870ec76d | 缺 pin failed、坏发布目录重提取一次、渲染不重写 Win 字体已绿；共享 cache 与冻结 §4.10/R13 冲突待裁定 |
| A10 | 895302766c → cfc8e1fab6 | 双目标 FileSets；Windows workflow 仅固定 uv step；40 项架构用例与 14 项 release fixture 消费者已绿 |
| B1 | fb9342317c → 26da0188c3 | host 9 PASS，真实 runtime 的启动/Location 订阅补查触发 |
| B2 | d56d6f6c25 → 0b2d3433e2 | Excel 15 PASS；唯一一次真实 LO 样本证明三个规范化前提 |
| B3 | 82a1f2b723 → 2c02a31eb4 | plugin-host 55 PASS；投影错误不降级整份 MCP 合并 |
| B4 | f617347371 → a1cdcab088 | document-tool 3 PASS；失败/超时释放 active |
| B5 | b7e4b2c8cd → 91c27a6c53 | document-check 4 PASS；合法实际路径别名通过，错误报告守卫保留 |
| B6 | 748d2c3fe2 → 87858f435f | Excel 模块绿；真实 vendor 入口丢锚点必须红；161 份重生字节不变 |
| B7 | 3d4b87058f、edc927a42e、c91e99c5c1 → 3d3e2168ac、83e9b40e44、d3fb3761cf | 权限/SIGTERM 两臂、游标一臂、计算失败回执/坏回执/进程异常三臂均由 red 转绿；Excel 15 / stdio 12 / render 9 PASS |
| B8 | 240cb65861 → a0a0cfa0e0 | 普通 Python 投影不启动 LO，首次文档需要才 query |

同调用链消费者同步提交：96ee204d73 → 3a1b276cc7（真实配置的架构/asar/平台断言）；df12fbfb45 → 53ecb58dfb（真实 release 临时包依赖）。二者未新增/删除用例，仅更换已被本次行为替代的全局资源与 Windows 免检假设。Win 资源已有真实 afterPack 正反两臂，原原生资源/发行检查全部保留。

最终相关命令及去重统计：`ui-related-final.log` 的 18 文件 272 PASS/6 FAIL 后，仅修上述 release fixture，`bun test src/main/release-source.test.ts` 14 PASS（其中先前绿的 8 条不重复计），故这 18 文件当前 278 个唯一用例通过。`bash scripts/assert-gate-files.sh --update` 的 scoped view 真实测得 Office stdio 12、hygiene 19、factory 26、plugin-host 55 PASS；脚本自身因 <25 文件退出，未写回。UI 当前合计 **335** 唯一 PASS。ext 的 `bun test src/document-render.test.ts src/document-tool.test.ts src/document-check.test.ts src/hub-bridge.test.ts -t 'document|Excel|formula|PDF|report|artifact|render|mismatch|pending'` 17 PASS，加 plugin-host 55 为 **72**；该过滤保留相关 runtime bridge 两项，不运行其它 bridge 计时用例。util `bun test src/codepuppy-document.test.ts` **8 PASS**；core 仅 `bun test test/codepuppy-mcp-runtime.test.ts -t 'Office declarations bind|the command main writes|the real server.py'` **3 PASS**。本轮最终具名集合共 **418 个唯一用例 PASS**，不把 FontTools 一次性 4/4、LO 样本和中途重复计入。命令中无 gate run、bin/check、全层/全套或计时/容量变体。

ui-mac/ext/util/core 包目录各自 `bun typecheck` exit 0，UI 在两个 fixture 消费者同步后再次 exit 0；无新依赖或 public engine API。新增 29 个测试变体均在既有 integration 文件（类型回归同时由 util typecheck 约束），依赖可经实际 import、字面 fixture/script 路径追踪，不引入“每个 PR 都全跑”的新 gate 入口。改变的既有测试文件共 13：ui 的 document-resources、document-runtime-fonts、document-runtime、document-host、office-excel、office-mcp、mac-target-arch、release-source；ext 的 document-check、document-render、document-tool、plugin-host；util 的 codepuppy-document。原文件名各在原包路径，不新增 ticket 测试文件。

文档影响仍为本节实现/验证记录，16 个相对链接 PASS；派生 alpha worktree profile 的 docs contract 本 plan findings=0，全仓既有 69 errors/253 warnings 不扩修。`affected-tests --list` exit 2：旧基线缺 `.gate-tests`，无 PR scope line（affected.scope）。`git diff --check` 绿，hooksPath 为 `.githooks`。实际约 36 分钟（始 11:15:48 UTC），低于预计 90 分钟，没有额外 LO 复跑、上传/发布/部署、push/PR/merge；所有本轮前台命令已结束。

返回 **PARTIAL** 的三个具体去向：A3 runtime.retry 已完成，生产 connectorLaunch.retry 实现尚不在本分支，交 #1760 拥有者接线（不是新增 DocumentHost 方法）；A9 共享 cache 需设计拥有者同步冻结 §4.10/R13 的 per-job cache 文字/契约，当前不私改；gate count 同步需工具拥有者允许 scoped update（或授权按以上实测值机械同步四行），不得以扩大到至少 25 文件或禁跑的 core 时序/容量测试兜底。core 唯一新增 trusted-Python case 已具名绿，静态计数 24→25 的整文件证据留夜间/获准范围。本次 scripts/gate-files.tsv 全字节未变，未伪造自动写回成功。

其它已接受外依赖去向仍为 #1760 集成、own-release/relay、Windows 实机与 slice 8；slice 8 AC-13 明确带 `<link rel=preconnect>` 的出网材料。本轮不修改隔离设计或为之增加用户限制。无新 OPTIONAL；未发现需扩修的无关缺陷。

计数行新增用例出处（供获准 scoped 写回时逐项核对）：factory-skills 的 dev/packaged `resources retain discovery, licences and the pinned inventory` 两变体来自片 1 的真实装载/许可证明，片 7 删除原 writer 制作承诺的旧用例，净 25→26；hygiene 24→19 全为片 7 删除原 writer schema/制作能力的五条过期检查，没有削弱七技能/许可的发现证明。plugin-host 52→55 分别是片 5 `shell uses only its Location's document projection and removes inherited host keys`、片 6 `document ready admission uses the real promise plugin Session API and exact queued synthetic retry`、本轮 B3 `an unavailable document projection cannot invalidate a successfully merged MCP ownership`。Office stdio 按片 7 换为真实 reader 样本、移除 writer 旧用例，并保留未广告/不可调用负臂；片 5 的 `Excel stdio reads calculated values/error locations and delegates typed objects without a required describe step`、本轮 B7 的 `read_xlsx resumes the cursor sheet when the next request omits sheet` 均实际执行，当前 12。core 唯一新增为片 5 `Office declarations bind the exact trusted Python environment`（本轮具名 1 PASS）；无其它新增用例来源被计数掩盖。受阻的登记写回不把上述实测改说成脚本成功。

## r12：审查遗留处置与计数同步

依据 r12 bookkeeping 裁定，A3 按现实现接受，#1760 的生产 retry action 接线已列入上方集成依赖（拥有者 #1760）。A9 的共享 fontconfig cache 要求撤回，保留冻结 §4.10/R13 的 per-job cache；Windows 字体仅由 main 的准备阶段写入，ext render 只创建私有 profile，沿用 R13 的已配置私有字体目录，不改该实现或契约。

本轮只改本 plan 与 gate-files.tsv 的五个具名 count 字段（core 数值以唯一一次 slot 测量为准）；四条已实测绿色行按 r12 明确授权机械同步为 Office stdio 12、hygiene 19、factory-skills 26、plugin-host 55，来源仍为 r11 的真实 scoped 脚本输出，不重新运行四个文件。原脚本无按行选择的检查参数，且保留至少 25 文件的守卫，因此不运行全登记簿或修改脚本；五行交 ship gate 校验。

r12 证明：`cd packages/core && gate slot -- bun test test/codepuppy-mcp-runtime.test.ts` 唯一一次完整测量为 **25 PASS / 0 FAIL**、70 expect（20.58s，`/tmp/alpha-1761-r12/core-count.log`），包含本轮明确准许的时序/容量用例，无第二次执行；core count 24→25。五个 count 最终为 **12 / 19 / 26 / 55 / 25**。机械读回逐字段比较证明 TSV 除五处首列数字外全部字节与本轮前一致，不改 guarantee、委派、路径或阈值逻辑。

r12 核对：Codex / GPT-6；文档影响为既有实施/验证证据与集成归属，未改产品行为、测试断言或 frozen design。16 个相对链接通过，docs contract 本 plan findings=0（全仓既有 69 errors/253 warnings，不扩修），diff 检查通过；`affected-tests --list` 仍 exit 2，旧基线缺 `.gate-tests`，无 scope line，随 ship 合入处理。登记簿只改五个 count 字段，全部本轮工作合成一个提交；无 gate run/bin/check、额外测试重跑、push/PR/merge。

## r13：origin/alpha 集成冲突解决

r13 明确授权 merge（不 rebase）。2026-11-26 11:58 UTC 开始，预计 20 分钟；先 fetch，再将 origin/alpha `b0a9d0298d5da959e281b218c01d33249823a7f5` 合入本分支。三个冲突均为独立增量，可同时保留，没有不兼容行为裁定：

- hub-bridge.ts：同时保留本票 document ready/runtime 分支、早到消息与 session 补查端口，以及 #1757 network parser/receive 分支和返回的 network 状态；按不同消息类型分流，原请求簿记/整包授权读取面不改。
- context-injection-inventory.snapshot.txt：由 `bun packages/ext/scripts/context-injection-inventory.ts --write` 重生，含 document 工具与两条 network notice，100 fragments / 30546 bytes / 163328 declared limits；没有手编汇总值。
- gate-files.tsv：保留双方新增/修改及 origin 已声明的退役/拆分记录，332 个活跃登记行；所有单边修改计数取该修改方。唯一双方修改的 plugin-host（共同基线 52、本分支 55、origin 53）单独实测为 56，非取较大值或盲目相加；其它行不重复测量。

bun.lock 随 origin 改变，`bun install --frozen-lockfile` exit 0（2 packages installed），husky 后已恢复并核对 core.hooksPath=.githooks；无额外锁文件变动。相关测试 `cd packages/ext && gate slot -- bun test src/hub-bridge.test.ts src/hub-tools.test.ts src/policy/tool-policy-rpc.test.ts src/network-egress.test.ts src/context-injection.test.ts src/plugin-host.test.ts` 为 **151 PASS / 0 FAIL**。Bun 合并输出无逐文件数量，故为解决唯一仍待测的 count 行，使用 `CODEPUPPY_TEST_COUNT_FILE=/tmp/alpha-1761-r13/plugin-host.count gate slot -- bash scripts/bun-test-floor.sh 0 packages/ext src/plugin-host.test.ts` 单独测得 **56 PASS / 0 FAIL**；该 56 是前述 151 的子集，不重复累计。两包目录各自 bun typecheck（ext / ui-mac）均 exit 0。所有日志在 /tmp/alpha-1761-r13；只运行这些具名消费者，未跑全层/全套、gate run 或 bin/check，没有发布/push/PR/merge 到远端。已核 Codex / GPT-6。

## r14：ship gate 失败修正

2026-11-26 12:21:41 UTC 开始，预估 90 分钟（共享 slot 排队另记），仅按 r14 的失败文件/检查逐项定位；不跑全套、gate run 或 bin/check。调度方已提供 origin/alpha b0a9d0298d 的逐文件绿色基线，不重新扩大基线调查。每文件通过 `gate slot -- bun test --max-concurrency 2 --timeout 90000 <file>` 独立复现，日志 /tmp/alpha-1761-r14/red-*.log / red-results.json。

已复现：fixture-identity 4 PASS/1 FAIL（core/util tree 身份已改变，需真实重采，分类 c）；engine-cases 25 PASS/1 FAIL（无人值守子文件两种拒绝错误未投影，分类 a，正在核对）；ext-security 7 PASS/1 FAIL（document Chromium 窗口漏 webviewTag:false，分类 a，窗口清单新增点属 c）。OfficeExcel 15 PASS 与 schema snapshot 2 PASS 单独均绿，而 full gate 的 Python import 缺 text_budget.py / circular import，加上 installOfficeExcel 每次先删安装目录，表明必须修正共享环境的并行安装（分类 a），不能称 flaky。old-name 扫描 9 PASS/1 FAIL，唯一 stale 行为旧 office-docs 的旧工作目录词元计数（分类 c）。

静态入口复现：`bash -c 'source scripts/docs-gates.sh; docs_gate_nul'` exit 1，实际 Office/解释器二进制 fixture 未在既有 binary 机制登记（分类 c）；`bash scripts/assert-seed-assets.sh` exit 1，默认制作入口重写后漏掉原社区 Excel 明确退役事实（分类 a，片 7 / §4.1/4.8 并未复活社区连接器，将恢复该事实而不放宽 guard）。后续修正均保留原守卫规则、阈值和地板。

r14 NUL green（c）：沿原 BINARY_SUFFIXES 登记实际 docx/pptx/xlsx/pdf 格式，沿 EXCLUDED_PREFIXES 仅登记两份真实 Mach-O/PE 头文件（非整个目录或源文本）。同一 docs_gate_nul 入口 exit 0：5969 个受检文件零 NUL，1333 个已登记二进制、4 个非文本条目及 11260 个原样上游条目跳过；4000 地板未变。首轮漏列 control.pdf/头文件名字不准确已逐项核对后补齐，不把失败轮计为通过。

r14 seed green（a）：片 7 默认技能恢复原独立社区 Excel connector 的明确退役/不可安装事实，保留新首方 Excel 与脚本制作能力；assert-seed-assets 原入口 exit 0，未修改 seed guard 的条件。

r14 Python race red（a）：在既有 office-excel 文件加实际模块 inode 回归；相同已钉住 snapshot 再 install 后 `excel_mcp/text_budget.py` inode 118330632→118330811，1 FAIL（office-reinstall-red.log），证明重复准备会删除正在被并行 reader 导入的模块。下一实现沿已有 .office-excel-stamp 跳过相同已验证 snapshot，并将戳记放到 import 成功后；不新增下载/缓存路径或安装协议。

r14 Python 安装 target green：相同 snapshot 不再删除模块，新增 inode 断言 1 PASS（office-reinstall-green.log）；源摘要校验仍先执行，只有导入验证成功才发布原戳记。最终会按 r14 独立复验两个原失败文件，并对这三个真实 runtime 消费者做有限并行接线，确认原 import 缺文件原因不再发生，不称 flaky。

r14 security（a+c）：document-chromium 的离屏 BrowserWindow 显式 webviewTag:false；原安全闸仍扫全树、拒绝 true/标签，创建点名单只增加该真实文件（§4.4/R4 Chromium 输出）。原文件 red-2.log 为 7 PASS/1 FAIL；具名 target 已排 shared slot，最终全文件一次复验。

r14 OOXML（a）：red-9.log 两条闸均点名 shared/workspace-file.ts。将原 documentContainerKind 实现原样迁入现有 shared/ooxml.ts 解压权威，并从原 workspace-file 路径转出；没有第二套 ZIP owner、增加 preview 大小限制或改声明/返回值，保持 §4.4/R4 的独立容器身份语义。

r14 写盘登记（c）：red-7.log 仅两处新签名。先运行原 --write 生成器，再保留原登记簿全部理由注释，将 document-render 的 mkdir(job)/writeFile(render.json) 归 W1+X1：job 在经宿主与 realpath 核验的所属 Location/.document-output 下。无新增可写根、无 TODO；不改变权限守卫。

r14 HTML 预览消费者（b）：red-10.log 的旧 details.url 字面锚已由 §4.4/R4 复用 hardenPreviewSession 的 blocked(url) 回调替代。仍要求 safeOrigin 仅返回 origin，仍要求 recordBlocked 接收 safeOrigin(url)，额外明确拒绝直接记录 url；不改 UI 状态面或泄漏 path/query。

r14 websearch 消费者（b）：red-8.log 的同步 transform 字面锚与 §4.10/R13 读取 Python projection 所需的 async transform 不符，只更新此锚；云定义安装先于项目合并/首个 return 的顺序断言全保留。

r14 attachment 临时模块（c）：red-11.log 为拷平 office-advisories 后找不到新增 util/document 依赖。测试只想变更 PROJECT_HIDDEN_DIR，故复制的真实 attachment 模块仍 import 实际 advisories owner，只有隐藏目录常量保留本地替换。原路径正反断言不改，避免复制第二套运行时依赖（§4.10/R13 的唯一宿主环境校验）。

r14 旧名登记（c）：red-5.log 唯一 stale 行为 office-docs 的旧工作目录词元，片 7 重写根路由后已无此命中，删除该精确失效行；其余 0/new-hit、计数、类别规则均不改。

r14 围栏消费者（b）：red-6.log 四项失败均来自现 server 已移除 writer/旧 Excel 不能在 uv-only 环境使用共享模块。按片 7 / §4.1/4.8，四种成品由随包库制作而 reader 只读；原 #1564 用例在同一生产 sandbox-exec/env 中运行共用真实样本脚本，再逐格式用原四条生产命令读回，依旧 PATH 无 uv、代理零出网、uv cache 未创建。三条通用 uv-cache 判据以仍受支持的真实 Word reader 为消费者，保留冷下载、W3 缓存/默认缓存拒绝及所有安装命令/receipt 字节不变断言；不声称旧 Excel uv 命令仍是产品能力，不删测试用例。样本脚本从原 builder 单一函数原样提为同模块常量供两处执行，无复制脚本或第二安装器。

r14 阶段核对：Chromium webview 安全 target 1 PASS；四个 Office/uv 缓存围栏 target **4 PASS / 0 FAIL**（fence-target.log，51.55s），新制作用固定原生脚本在原生产围栏内执行、四 reader 读回且无出网；write-sites 原 --check 为 62 条登记/65 调用点一致。旧名说明也不把已移除的旧工作目录词元重新写进当前 plan；附件临时模块清去不再使用的 import。

r14 无人值守根因（a+c）：受控样本证明 Tool.Error 在策略源端构造时有完整 codepuppyUnattendedDenial、与 canonical Tool.Error 同类，但发布端失去元数据；禁用文档标题包装、移除文档工具条目、恢复两个 MCP seam 或恢复 plugin 主文件均未改善，不把这些误作修正。读到唯一相关加载机制：packages/plugin/src/source.bun.ts:14-18 会删除相对依赖图中每个 require.cache，:39-57 对 bare 包名不遍历；document-render 的相对 SessionMessage runtime import 新引入 schema/session-message→tool/permission 的宿主类闭包，重新求值破坏宿主类身份。修正只将这个既有 schema 消费改为包边界引用，并在 ext manifest/lock 补登记早已通过相对路径消费的 schema workspace 依赖；这是已有仓内消费边的依赖登记，不引入第三方包、替代 ID 算法或新引擎 API。ID 仍由冻结 SessionMessage.ID.create() 一次生成。原 engine-cases/unattended 拒绝断言不改。

r14 schema 边界实现：document-render 改用 `@opencode/schema/session-message`，packages/ext/package.json 与 bun.lock 只补同一个既有 workspace 消费边。HUSKY=0 bun install 449ms，2173 installs checked / no changes，无新第三方解析；hooksPath 已恢复 .githooks。ext 自包含 bundle 构建和 ext/ui-mac typecheck 均 exit 0。运行期两条原拒绝 target 正在 shared slot 排队，尚不计为通过；不会以文案匹配或削弱拒绝来补投影。首次 bootstrap 原检查在 d4ad79357f 已全绿（含幂等重跑后真实围栏、失败隔离与三个未验证分支），新增 workspace 声明属于安装输入变更，最终 HEAD 将再核一次该命名入口，非相同输入重复。


r14 无人值守 target green：保留原敏感读取/只读工具拒绝断言，两个原失败用例 **2 PASS / 0 FAIL**（unattended-target-green.log，21 expect）；不是修改预期。真实 sampler 经 shared slot 完整执行，17 份 fixture 由当前引擎生成（sampler.log 最终 fixtures written）；身份与真实帧一起重采，不手写 tree 戳记。JSON 中动态 ID/时间随真实采样变化，属派生证据而非扩大产品范围。最终十二个失败文件将每个单独 Bun 进程按原 flags 复验，共用一个 gate slot 租约以免反复排队；真实 JUnit 交原 scoped gate-files checker 消费，登记行自身变化仍由原脚本强制核验，不绕过地板/登记阈值。


r14 重采后的直接登记同步（c）：最终 old-name 文件先报 8 PASS/2 FAIL，指出新模型目录增加第三方模型原名、原 CLI 工作目录变成此次真实采样路径；按原 hitTokens 导出实际逐行数量，仅同步上述五个精确登记，不更改 fixture 原文/扫描规则。该 inventory 同步属于真实重采的直接结果，不是第二次尝试产品修正。其它十一失败文件本轮最终独立复验均已通过。


r14 最终逐项收据（a=行为缺陷，b=已批行为更替的消费者，c=登记/快照同步；红列为 PASS/FAIL，最终 FAIL 均为 0）：

| 指定项 | 分类 | 原复现 | 最终 PASS | 提交 | 依据/保留不变量 |
| --- | --- | --- | --- | --- | --- |
| fixture-identity | c | 4/1 | 5 | e7dc2837e4 | 真实重采 17 份 JSON,不手写身份 |
| engine-cases | a | 25/1 | 26 | 6ebda952f1 → 3500cf146a | Schema 包身份,保留原拒绝断言 |
| ext-security-boundaries | a+c | 7/1 | 8 | 1109f500b3 | 显式 webviewTag:false 与创建点登记 |
| office-excel | a | 15/0（整门 import 红） | 16 | bfcb0c5bb2 → 27b5afba0e | 实际 inode 回归先红,不删并行读者的模块 |
| office-mcp-tools-snapshot | a | 2/0（整门 import 红） | 2 | 27b5afba0e | 同一并行安装原因,保留真实 schema 变异 |
| old-name-scan | c | 9/1；重采后 8/2 | 10 | b197ff885e / b1b5abf471 | 真实模型/采样路径按 hitTokens 登记 |
| process-fence-wiring | b | 11/4 | 15 | d4ad79357f | 片 7 / §4.1/4.8 制作与 reader;缓存/围栏不变 |
| process-fence-write-sites | c | 15/1 | 16 | 1678b5fa61 | 原生成器登记两处 W1+X1,保留理由 |
| websearch-copies | b | 7/1 | 8 | 022cfd1dc4 | §4.10/R13 async 锚,安装顺序不变 |
| ooxml-chokepoint | a | 3/2 | 5 | fc0688d30f | 原实现回唯一解压权威,守卫不变 |
| artifact-html-preview | b | 5/1 | 6 | 9edcbcfc3a | §4.4/R4 blocked 回调,仅 origin 且拒绝原 URL |
| attachment-path | c | 9/1 | 10 | 40393b5aed | 常量样本保留实际 advisories 依赖 |

十二文件最终 **127 PASS / 0 FAIL**；每文件独立 Bun 进程，flags 均为 `--max-concurrency 2 --timeout 90000`，均在 gate slot 内。除重采直接带来的旧名登记失败在 b1b5abf471 后具名复验外，不重复已绿文件。最终日志 green-0..11.log（旧名以 old-name-final.log 为准），真实 JUnit 在 reports/；原 red-0..11.log 与新增 inode red 保留。

| 静态/装配项 | 分类 | 红→绿证据 | 提交/原因 |
| --- | --- | --- | --- |
| literal NUL | c | docs_gate_nul exit 1→0；5969 text / 1333 binary | c5d05e0a42；原 binary 机制,4000 地板不变 |
| seed assets | a | assert-seed-assets exit 1→0 | 2455ebbdce；恢复社区 connector 退役事实 |
| bootstrap 三条汇总 | b | assert-worktree-bootstrap 六阶段 exit 0 | d4ad79357f；原红为已替换 writer 消费者,未改 bootstrap 守卫 |
| gate files | c | scoped checker exit 1→0；15 条精确一致/317 范围外 | 最终真实 JUnit,未改 TSV 数字/阈值 |

第一次 scoped gate-files 仅因重采旧名报告 8/2 而红，其余登记行全部精确一致；同步实际样本登记后重跑同一命名 checker 才取得 exit 0，原脚本强制核验的五行仍按原入口执行，无跳过或伪造 JUnit。最终计数 Office stdio 12 / hygiene 19 / factory-skills 26 / ext plugin-host 56 / core MCP 25；这些登记核验与独立复验不重复累加为独立用例。

直接相关 wider set 一次：实际重采 JSON 的 14 个直接 consumer，加 workspace-file-service/artifact-external-open/artifact-quick-look/renderer registry 共 **18 文件、249 PASS/0 FAIL**（related-green.log）；三个 Office runtime 消费者显式 --parallel 有限复验 **30 PASS/0 FAIL**（office-parallel.log，含前述已测文件，不重复累计）。ext bundle build、ext/ui-mac 各自 bun typecheck 均 exit 0。两次 bootstrap 是不同安装输入（d4ad79357f 与补登记 Schema workspace edge 的 3500cf146a），最终 bootstrap-final.log 六阶段完整 PASS，含新树自己 typecheck、幂等后真实围栏、错误隔离、网络未验证不报绿；未修改 bootstrap 判据。

偏离/文件理由：ext manifest 与 bun.lock 补既有 Schema 消费边是修复共享类身份所需的机械登记，无新第三方库。17 份真实采样 JSON 的 ID/时间/实际帧造成该提交 7737 增/7675 删（含三行证据），由直接 consumers 校验。新增 office-excel 回归落原文件；其它断言仅随表中 b 类已批准更替更新，无删用例/放宽地板。预计 90 分钟，实际约 62 分钟，未翻倍；无 LO 复跑、收费模型、窗口、上传/部署、push、PR、rebase 或 merge。

PR scope（只 --list，没有执行该全量范围）：

```text
all bun (packages/codepuppy-contracts-consumer) tests: bun.lock changed (manifest or lockfile); all bun (packages/ext) tests: bun.lock changed (manifest or lockfile); all bun (packages/ui-mac/src) tests: bun.lock changed (manifest or lockfile); all bun (packages/codepuppy-app/src) tests: bun.lock changed (manifest or lockfile); all bun (packages/codepuppy-app/test-browser/[p]rompt-attachments.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/ai/test/codepuppy-*.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/core/test/codepuppy-*.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/schema/test/codepuppy-*.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/plugin/test/codepuppy-*.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/util/src/codepuppy-*.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/core/test/plugin/[p]lan.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/core/test/[m]cp.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/core/test/[o]auth-page.test.ts) tests: bun.lock changed (manifest or lockfile)
```

已核 Codex / GPT-6：r14 全部具名缺陷已修正；冻结 spec/design/§10 不变，ship 归编排器。遗留去向：既有 #1760/发布/relay/Windows/真实 LO 集成沿原归属；docs contract 全仓输出 69 errors/251 warnings，本 plan findings=0，不扩修其它文档。16 个相对链接通过、diff 检查通过、hooksPath=.githooks。无新 OPTIONAL。本机日志统一 /tmp/alpha-1761-r14；前台命令完成后才交回。


## r15：视频合入后的集成

2026-11-26 13:25:35 UTC 开始，预计 75 分钟（slot 排队另记）。按 r15 显式授权 fetch 后 merge origin/alpha `2142240b16b1a5516ba841d75e751fdf93f54607`，不 rebase；原 HEAD 4e74d7830f。只组合冲突与直接消费者，不改变两份冻结设计。

语义组合：core MCP 同时消费 documentPythonEnvironmentFor 与 VideoProgress；cloud-vision-hooks 保留视频 isVideoFrames 权威、frame/OCR 注册/按需 vision executor/带问题的缓存键，也保留 documentPageView、Read 路径和既有 vision 成败回执（普通图片缓存键仍为原 hash）。plugin 同时接入两个能力，视频 transform 与文档 lifecycle 均在原链中。工具卡按可信身份继续分派，两类标题走同一 toolTitleKeyOf；两侧原测试一并保留。electron-builder 的 extraResources 保留两类资产，beforePack/afterPack 对两类资源都执行各自权威检查，视频 child-sign/inventory/afterSign 保留，Windows 不在文档检查后提前 return；Linux 仍不受影响。NOTICE 是手工随包署名，没有生成器：合并两个完整段落，不删任何许可。NUL 沿原机制同时保留 Office 后缀/解释器头与 WAV/视频 native-header 豁免，地板不变。

冲突测试：mac-target-arch 保留 Windows x64 拒绝、Linux 不受影响与视频签名判据；Office snapshot 的真实 Excel schema 变异保留，同时传入视频构建产物；release-source 保留 Linux 放行预检查和正式 darwin dirty-source 拒绝。context injection 由原生成器重生，Office tools 与引擎 fixture 将由原生成器重生，不手合 JSON。

登记表三方逐 key 比较只有 core MCP runtime 被双方同时修改（共同基线 24，双方各 25）；实际合并用例为 26（trusted-Python 与 video progress 各新增一条），slot 真实测量通过后只同步其 count=26。collision 3→4 是 origin 单边改动，保留 4，并在同一相关运行中实际通过。双方其它登记/理由保留。旧名登记中的实际采样命中在最终 sampler 完成后按同一 hitTokens 核对，不保留失效的采样路径。

bun.lock 改变，bun install --frozen-lockfile exit 0（5 packages installed），husky 后已恢复并核对 .githooks。初次相关运行 ext / packaging / core 均 exit 0，逐文件实际 JUnit 与类型检查日志在 /tmp/alpha-1761-r15。采样器拒绝未提交的引擎闭包，所以先提交已解决的合并树，再在此真实提交上运行 sampler，生成结果另一次提交；中间保留有来源的原 JSON 仅为采样前置，绝不视为最终一致性证据。


r15 生成后的两项具体红因：第一次从仓库根运行视频 bundler，产物注释以 packages/ui-mac/... 开头，与既有 snapshot 在包目录运行时的 resources/... 注释不同，导致源声明摘要红；改从规定包目录运行同一 builder+generator，不改摘要断言或 native 校验。旧名表不能按 key 全局去重（它允许同 key 的多行累计），首轮误去重导致已有 doc/registry 命中少登记；从三方原文重做合并，保留非冲突累计行，fixture 行才按真实新采样逐 key 同步。两项消费者断言原样保留后单独复验。初次生成后的其它 fixture 消费者均通过，最终只重跑这两份失败文件。

直接检查同步：git diff origin/alpha --check 点名 r14 新移入的 shared/ooxml.ts:911 有多余 EOF 空行，仅删除这一空行（额外文件的唯一理由），未改解析或权限行为；不改 origin 视频许可证或其它上游空白。


r15 旧名表最终合形核对：恢复原累计行后，两边同时新增的两条完全相同 Pillow API 行重复，原守卫要求 (文件,词元,类别) 唯一；只移除这两条重复副本，保留不同类别的累计登记。前一轮 Office snapshot 已 2 PASS，后续只单跑 old-name，未放宽合形断言。


r15 已完成证据（本轮未运行全层/全套）：

| 冲突模块/消费者 | 最终已测证据 | 解决方式 |
| --- | --- | --- |
| core/mcp/index.ts | codepuppy-mcp-runtime 26、collision 4 PASS | Python 环境 + 视频 progress 两路保留；26 只测一次 |
| ext cloud-vision-hooks.ts / cloud-vision.test.ts | cloud-vision 26 PASS | 文档页回执与 frame/OCR/按需视觉同一权威；两侧断言保留 |
| ext plugin.ts | plugin-host 56、document-render 9、video-understanding 2 PASS | 文档生命周期、共享 Python、视频 transforms 一并接线 |
| context-injection inventory | context-injection 44 PASS | 原生成器 107 fragments / 31743 bytes / 170496 limits |
| electron-builder.config.ts / mac-target-arch.test.ts | mac-target-arch 40、document-resources 14、video-assets fast 2 + integration 6、video-runtime-artifacts 3 PASS | extraResources 与准备/装包后检查语义组合，保留视频签名链 |
| NOTICE.txt | 实际两个完整署名段落已读；factory-skills 26 PASS | 非生成文件，合并文档与视频许可署名，不删原文 |
| office-mcp-tools-snapshot.test.ts / tools.json | 真实 schema 变异与生成核验 2 PASS | 原生成器在 ui-mac cwd，原生视频运行时实际构建通过后生成 |
| release-source.test.ts | 14 PASS | Linux 不受影响 + 正式 Mac 源检查均保留 |
| tool-card-model.ts / test.ts | 60 PASS | 可信身份分派下保留两类步骤，标题共用原 helper |
| engine fixtures/*.json | 原 sampler 的 17 文件；fixture identity 5 PASS，14 个直接 consumers 163 PASS | 从已提交合并树真实重采，非选一侧或手改身份 |

其余最终排队验证为 old-name / NUL / 独立 video progress。原始报告 ext.integration.xml（137）、packaging.integration.xml（138）、core.integration.xml（30）；生成后报告 235 条中 233 PASS/2 FAIL 的两项命名原因与后续修正见上，未把该报告说成全绿。其余通过文件不重跑；Office 后续两条已绿，旧名表按实际最终行再单测。完整日志在 /tmp/alpha-1761-r15。

类型/制作：core bun typecheck 为 2054 files / 2 projects、ext 与 ui-mac 各自 bun typecheck 均 exit 0；ext 自包含 build exit 0。真实视频 runtime builder（darwin-arm64）完整成功并由既有 checkVideoRuntime 校验，随后原 video bundler/Office generator 成功；没有替换真实二进制为夹具、上传或发布资产。Windows 实机仍属既有外依赖，本轮只是其打包检查与真实头样本测试。


r15 最终收据：上述排队项目全部执行结束，old-name-final.log **10 PASS/0 FAIL**；video-progress.log **1 PASS/0 FAIL**；nul.log 原入口 exit 0，6070 个受检文本零字面 NUL，1340 个已登记二进制/4 个非文本/11260 个原样上游条目按原规则跳过，4000 地板不变。所有相关文件最终 **34 文件、539 个独立用例 PASS、0 FAIL**（按实际文件去重，不累加复验）；最终逐文件数量可从本机 final-per-file-counts.json 与各原始 JUnit/后续具名日志核对。Office 最终两条已通过，仅旧名的完全重复新增行修正后再单跑该文件。原 235 条生成后报告中两项失败及第二次旧名合形红均保留，不改说全绿。

merge commit 为 aa763db0be（父 4e74d7830f / 2142240b16）；跟随提交写入原 sampler 的 17 份真实 JSON、原 Office generator 产物、只按实际样本同步的旧名登记和本收据，满足采样器必须从已提交引擎树采样的前置条件。二进制构建输出均为 ignored 构建资产，没有把本机路径放进产品配置/新的路径约定；JSON 内的原始采样路径只按既有外部样本规则登记。

core/ext/ui-mac 三包 typecheck 均 exit 0；JSON 重采后仅 ui-mac 因新类型输入再核一次，亦 exit 0。ext bundle build exit 0。git diff --check 与相对 origin/alpha 的 diff --check 均通过，hooksPath=.githooks，16 个相对链接通过。docs contract 全仓输出 56 errors/251 warnings，本 plan findings=0，不扩修其它保护文档。

PR scope（仅 --list，未执行其全量范围）：

```text
all bun (packages/codepuppy-contracts-consumer) tests: bun.lock changed (manifest or lockfile); all bun (packages/ext) tests: bun.lock changed (manifest or lockfile); all bun (packages/ui-mac/src) tests: bun.lock changed (manifest or lockfile); all bun (packages/codepuppy-app/src) tests: bun.lock changed (manifest or lockfile); all bun (packages/codepuppy-app/test-browser/[p]rompt-attachments.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/ai/test/codepuppy-*.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/core/test/codepuppy-*.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/schema/test/codepuppy-*.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/plugin/test/codepuppy-*.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/util/src/codepuppy-*.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/core/test/plugin/[p]lan.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/core/test/[m]cp.test.ts) tests: bun.lock changed (manifest or lockfile); all bun (packages/core/test/[o]auth-page.test.ts) tests: bun.lock changed (manifest or lockfile)
```

已核 Codex / GPT-6，r15 集成完成；没有真正不兼容的冻结行为分歧。已定勿重开：两功能共用既有视觉/权限权威，两个资源闭包及其许可/签名核验都保留；没有新引擎 API 或新下载器。下一步：编排器在此树执行 ship。遗留去向：既有 #1760、发布/relay、Windows/真实 LO 验收沿原归属；无新产品 OPTIONAL。本轮未运行 gate run、bin/check 或全层/全套；未 push、开 PR、部署或 rebase，所有本轮前台命令结束后交回。实际约 17 分钟（含共享 slot 排队），未超预计 75 分钟。

## 切片八：真引擎与双平台安装包验收

- 依据：[spec v1](spec.md) @ `31cd182e09`，AC-01..15 的整条验收及「待决」中 owner 2026-11-26 对一次默认模型实测的授权（上限 50 元）；[design](design.md) @ `7ef8b89b30` §1、§5、§8、§10；Issue #1761。片 1–7 已合入 alpha `510b573c70`。
- 核对：本轮 brief（2026-11-27，Claude 接手实施）同轮授权写本节并实施可运行部分；Claude Opus 5.5 自核实际调用链，调度方未另行审查本节。

### 现状与阻塞（2026-11-27 核对）

- **产品路径还跑不起来**：`registerDocumentTools`、`publishDocumentHost` 在 main/sidecar 没有任何生产调用者（全仓搜索只有定义与测试）；`documentHost()` 未发布时抛 `document host was not published before engine startup`（`packages/util/src/codepuppy-document.ts:122-126`）。七个技能都要求先调 `codepuppy_document` 的 environment（`resources/factory-skills/office-docs/WORKFLOW.md`），Word/PPT 的 docx/PptxGenJS 还要 #1760 `resolveAssets` 给的 Node。#1760 在 origin/alpha 上只有设计（#1805 等），实现未合入；`pinned-files.json` 也还没有 LibreOffice 条目。所以 dev 构建和安装包上，「用平台默认模型让助手做成 Word」今天都走不到本票的制作/渲染/自查链。
- **先前的付费实测已用掉同一授权的一部分**：2026-11-26 在 `~/.cache/alpha-orch/2026-11-26/doc-pilot/` 用中性 harness（直连网关、原版技能，不是产品引擎）跑过三轮：旧测试钱包 5000→4859（141 分）；prod-test 账号直连 LAX 一轮 98280→约 98039（≥241 分，P3 在重试中中止）；香港入口一轮 97962→97011（951 分）。可归入本授权的合计 ≥1333 分；两轮之间账号另有 77 分变化，无法归属（该账号也用于其它生产检查）。按保守算法，本授权剩余 ≤3590 分（35.9 元）。那三轮成绩（W 8/10、9/10，P 10/11×2 另 1 项待目测，X 结构齐但重算未执行）出自非产品路径，只能作参考，不能计作 AC-01..03 的证据。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/scripts/document-font-acceptance.ts`（新增） | AC-08 的验收驱动：用随包 Office Python 做一份宋体/黑体/微软雅黑三段的 Word，经产品自己的 `prepareDocumentProfile` 与固定 `render_document.py` 用给定的 LibreOffice 渲染；再用一份只列系统字体目录、不带随包字体与替代表的配置做对照臂。打印两臂逐段字体结果，产品臂不合格即非零退出。LO 路径由参数给出，Windows 验收（AC-15）用同一脚本 |
| `packages/ui-mac/scripts/document-font-check.py`（新增） | 上面驱动调用的两个子命令：`make` 生成三字体 Word；`check` 用随包 PDFium 逐字读 PDF 里实际使用的字体，按段判定「只有一种中文字体」，并用随包 ReportLab 读该字体的随包原文件 cmap，判定每个字都有字形（缺字/方块即失败） |
| `docs/specs/document-output-quality/plan.md` | 本节、实测记录与 pending 清单 |

AC-01..03 的测量 runner 不在本轮落代码：它要驱动已组合好的产品引擎，而组合本身归 #1760 集成（片 4 回执「生产集成边界明确 pending」）。现在写一个在测试里自行组合 DocumentHost 的 runner，正是片 3/4 不允许的「成功替身」；它测到的也不是用户会走的路径。中性 harness 的任务文本与评分脚本保留在原处作素材（`tasks.json` sha256 前缀 `eaec636d31188410`、`score_docx.py` `3cab3058aefbcd7f`、`score_pptx.py` `66911f1d0bed30f0`、`check_xlsx.py` `440e2da69b84d1a2`），runner 落地时一并入库。

### 顺序

1. AC-08 驱动与检查脚本一并提交：先在三字体样本上跑对照臂，确认检查能判出混用/缺字（红），再跑产品臂（绿）；结果写入本节。
2. #1760 组合合入后（另一轮）：runner 经已组合的 dev 构建引擎、香港网关、平台默认模型各跑一次 W/P/X 作样本，按样本费用核预计总额不超过剩余授权后再跑满九次，记录每次成品、逐项评分、费用与余额。Excel 重算必须走产品的 `OfficeExcel.recalculate`（先前评分器自己起 LO 失败，见上）。

### 风险

- 对照臂必须真的会失败，否则检查不能证明什么：先跑对照臂，看到混用或缺字才接受这个检查；如果这台机器上对照臂碰巧也不混用，就如实记录，AC-08 的「对照臂里出现混用」按未取得处理。
- 本机的 LibreOffice 是 pilot 目录里同版本 26.8.3.1 的展开副本，不是从固定文件入口下载并经 verify 发布 ready 的那份；这只证明字体配置和渲染脚本的效果，不证明下载/准备链（AC-09）。
- 本机没装微软雅黑、宋体（SimSun）、黑体（SimHei），只有系统的 Songti.ttc，符合 AC-08 的前提；Windows 默认装有微软雅黑，AC-15 在 Windows 上的 AC-08 要按该平台实际字体情况另记前提。

### 证明

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-08 | `bun ./scripts/document-font-acceptance.ts <soffice> <输出目录>` 的两臂输出，记命令与结果 | 一次性（需 LibreOffice 实物，不进 PR 层）；Windows 发布前在 Windows 上重跑 | 去掉随包字体或替代表（对照臂）时，检查报出同段多种中文字体或缺字形；产品臂退出码非零 |
| AC-01..03 | pending：#1760 组合合入后的九次实测 | 一次性付费实测，按剩余授权设上限 | — |
| 其余 AC | 见下方 pending 清单 | — | — |

### pending 清单（本节截止时）

| AC | 还差什么 | 前置 |
| --- | --- | --- |
| AC-01、02、03 | 默认模型经产品引擎各做 3 次并逐项评分；Excel 经产品重算核公式错误与汇总 | #1760 生产组合（DocumentHost 发布、Node `resolveAssets`）合入；LO 就绪路径（固定文件条目或可验证的本机就绪） |
| AC-04、05、12 | 真引擎用例：PDF 中文可复制/图片/页眉页脚、网页断网截图比对、海报不溢出；溢出修正与一轮未修好的说明；默认模板与用户母版保真 | 同上 |
| AC-06 | 「助手看到的图来自 LibreOffice」需模型实际读页；渲染来源与页数一致的组件证据已在片 4（三格式实际 LO 页图、独立 pypdf 页数） | 同上 |
| AC-07、11 | 连接器用例已在片 5；AC-11「LibreOffice 打开无报错」与定制中心 Excel 条目唯一的整机核对随安装包验收 | 安装包 |
| AC-09、10、13、14 | 干净机器无安装生成、国内下载与断点续传、香港入口不可用改原始来源、断网再做；下载卡住时三格式先交付再补查；出网记录；安装包许可证清单 | #1760 合入、LO 发行资产与国内固定文件入口上线、可签名的安装包 |
| AC-15 | Windows 包上做 AC-01、02、03、08、09 | Windows 安装包与 Windows 执行机 |

### AC-08 实测（2026-11-27，darwin-arm64 dev 构建）

前提：本机没有微软雅黑、SimSun、SimHei（只有系统 Songti.ttc）；LibreOffice 为 pilot 目录中的 26.8.3.1 展开副本（版本与设计 §4.3 的 pin 相同，未经固定文件入口下载）。资产由 `gate slot -- bun ./scripts/build-document-assets.ts` 构建（593 个已核文件、4 字体、3 模板）。

命令：`cd packages/ui-mac && gate slot -- bun ./scripts/document-font-acceptance.ts <pilot>/E-libreoffice/app/LibreOffice.app/Contents/MacOS/soffice <输出目录>`，exit 0。输出与页图在 `~/.cache/alpha-orch/2026-11-27/impl-1761-s8/ac08-committed/`，产品臂 PDF sha256 前缀 `00d76390a6f43bf8`。

| 臂 | 页数 | 每段的中文字体 | 结果 |
| --- | --- | --- | --- |
| 对照（只列系统字体目录，无随包字体、无替代表） | 1 | 三段都是 ArialUnicodeMS + HiraMaruPro-W4 两种逐字混用 | 不通过（同段两种字体；字形无法核对） |
| 产品（`prepareDocumentFonts` 生成的私有配置） | 1 | 宋体段 NotoSerifSC-Regular；黑体段、微软雅黑段 NotoSansSC-Regular | 通过：每段一种字体，全部字符在所用随包字体的 cmap 里 |

检查本身能失败的证据：上面的对照臂（真实混用）；另把检查用的资产清单里 `NotoSansSC-Regular.ttf` 换成只有西文的 Arial.ttf，对同一产品臂 PDF 复核，黑体段与微软雅黑段报出全部中文字符缺字形，exit 1。页图人工核看：产品臂宋体段为衬线、另两段为无衬线，无方块；对照臂三段同一圆体外观，标点来自另一字体。

第一次运行暴露检查脚本两处缺陷，均在提交前修正：对照臂的回退字形是分开绘制的，按文本顺序取不到原句，改为按基线分行、行内按 x 排序；ReportLab 的 cmap 以码位为键，改用 `ord(char)`。

AC-08 在 darwin-arm64 dev 构建上成立；安装包上由固定文件入口下载的 LO、以及 Windows（AC-15）仍 pending。

### AC-01..03 实测

- 依据：[spec v1](spec.md) @ `31cd182e09` AC-01..03 与「待决」（owner U-12「授权」：默认模型 W/P/X 各 3 次，上限 50 元）；本节「现状」算出的剩余授权 ≤3590 分；调度方本轮上限 3000 分。Issue #1761。基线 origin/alpha `aedea8af9f`（含 #1830）。
- 核对：plan `3311931db4` · 调度方（Claude Opus 5.5）· 通过，附裁决：无窗口 Electron main 宿主算 AC-01..03 的已组合产品引擎；分两段，样本推算九次 ≤3000 分即连续跑完，累计 3000 分硬停；三个一组并行只在能按账本逐笔归属费用时允许，否则顺序跑。

#### 调用链核对（2026-11-27）

- 文档宿主在 Electron main，不在 sidecar：ext 在 sidecar 里只登记工具并发布一个经 parentPort 的桥（`packages/ext/src/plugin.ts:597-615`，`document-register.ts:63-71`）；宿主由 main 的 `spawnLocalServer` 组装（`packages/ui-mac/src/main/server.ts:1047-1064` → `document-generation.ts`），`OfficeExcel.recalculate` 读的 `CODEPUPPY_DOCUMENT_HOST` 投影也由它写（`resources/office-excel/codepuppy_office/recalculate.py:23-57`）。CLI/测试宿主没有 parentPort（`packages/ext/src/hub-bridge.ts:447-450`），只起 sidecar/引擎进程走不到制作、渲染、自查和重算。
- 产品没有无窗口的 main：`index.ts:1566` 无条件建主窗口，`windows.ts:271-273` 在 ready-to-show 时 `show()`。
- 长期测试账号是 service-only 的 API key（alpha-platform `docs/runbooks/production-test-account.md`），产品登录用不了它：`applyAuthEnv` 对每个凭据做 `requireTokenPurpose`（`codepuppy-auth.ts:388-395`，`packages/codepuppy-contracts-consumer/src/decode.ts:172-181`），开发短路 `DEV_PLATFORM_TOKEN` 同样要 purpose JWT。所以即使 owner 离开时开窗，真实 dev 应用也不能用这把 key 跑平台默认模型。

#### 宿主（调度方已确认）

runner 本身是一个不开窗口的 Electron main 进程：用 `packages/ui-mac/node_modules/electron` 的 Electron.app 在证据目录里的副本（Info.plist 加 `LSUIElement`，不进 Dock 和菜单栏；结束后 `lsregister -u`），不建 BrowserWindow，不注册 `codepuppy://`。它按 `index.ts` 的顺序调用产品自己的启动函数中与这条链有关的部分（环境快照、入口地址、shell 环境、出厂技能 reconcile、模型目录刷新与钉住、悬挂引用清扫），在 fork 之前把测试 key 读进本进程，写进 `CODEPUPPY_API_KEY`、`CODEPUPPY_MCP_TOKEN`，地址取香港入口；然后调用产品的 `spawnLocalServer`，也就是真的 utilityProcess sidecar、进程围栏与出网代理、`openDocumentGeneration`、启动器的 Node 和固定文件入口。会话经引擎 HTTP 接口创建，发送任务文本，等到空闲；权限询问按「本次允许」作答并逐条记录。userData、HOME、XDG、工作区都放在本次证据目录下。

不改产品代码，也不自己组装 DocumentHost。测量宿主与真实应用有两处不同，属于宿主的偏离，不是产品的偏离（调度方裁决：这些 AC 量的是默认模型经产品技能、引擎和文档宿主做出的成品，这两处不参与成品）：一是 `index.ts` 的启动只重放其中一部分，DB 预检、扩展台账、桌面 IPC 不跑；二是 key 不经 auth 模块，直接进入凭据文件通道（同一网关、同一账号、同一计费）。

这个宿主同时是 AC-04、05、12 等其它付费真引擎验收的测量宿主：任务文本与素材由 `tasks.json` 给出，评分按成品格式选同目录的脚本，换任务不改宿主。

#### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/scripts/document-quality/host.ts`（新增） | 无窗口宿主（Electron main 入口）：按 index.ts 顺序调用产品启动函数并 `spawnLocalServer`；LibreOffice 预热；逐次运行（建会话、发任务文本、按「本次允许」答询问、等结束、导出记录）；余额前后读数、账本窗口核对、样本推算与 3000 分硬停；评分（产品 LO 渲染取页数与页图、产品 `OfficeExcel.recalculate` 重算副本、调用同目录评分脚本） |
| `packages/ui-mac/scripts/document-quality/electron.vite.config.ts`（新增） | 用产品 main 的同一构建配置（插件、define、externals）打包宿主，只换入口与输出目录 `out/document-quality/`（与 `out/main/` 同深度，产品的开发态路径推导不变） |
| `packages/ui-mac/scripts/document-quality-run.ts`（新增） | 启动器：在证据目录里 APFS 克隆 dev 的 Electron.app（`LSUIElement`、独立 bundle id），把 HOME/XDG/工作区放到证据目录下，写输入文件，起宿主，退出后把副本与其 helper 全部 `lsregister -u` 并核对 |
| `packages/ui-mac/scripts/document-quality/`（新增） | pilot 的 `tasks.json`（sha256 前缀 `eaec636d31188410`）、`score_docx.py`（`3cab3058aefbcd7f`）、`score_pptx.py`（`66911f1d0bed30f0`）、`check_xlsx.py`（`440e2da69b84d1a2`）与任务素材 `content.json`（`0d8d4e1a02d7106a`）、`chart.png`（`92dc0a8d9c4ef656`）、`img_market.png`（`882990d996eaf4c6`）、`img_ui.png`（`8a1415cf0eb3fcb1`）、`sales.json`（`72e180cafd6b8139`）；出处写在目录的 `SOURCES.md`。入库时的改动：去掉写死的本机路径；`check_xlsx.py` 不再自己起 LO，改为评已由 `OfficeExcel.recalculate` 重算过的副本，并按任务的 12 项要求给出逐项结论（pilot 只输出事实，没有 12 项判定）；`score_pptx.py` 第 10 项「风格统一」由脚本判母版与字体一致，另附页图供人工复核 |
| `docs/specs/document-output-quality/plan.md` | 本节与实测记录 |

#### 顺序

1. 构建 dev 前置（`gate slot -- bun ./scripts/prebuild.ts` 中文档链用到的各步与 `electron-vite build`），宿主与评分脚本入库，类型检查用临时 tsconfig 跑 tsgo（`scripts/` 不在包的 tsconfig 里）。
2. 不花钱的空跑：网关地址指一个不可达地址，runner 必须在第一次模型调用前报错退出（非零）；余额读不到时同样不启动。
3. 付费样本 W1：前后读余额，算出单次费用，按九次推算总额；超过 3000 分就带着数字返回，不继续。
4. 其余八次逐次跑，每次开跑前检查「累计 + 已见单次最大值 ≤ 3000 分」，不满足就停；运行中按余额轮询，累计到 3000 分时中止会话。记录成品路径、逐项评分、Excel 重算后的公式错误数与汇总比对、每次费用和余额。

#### 风险

- 工作量与时长：宿主的启动子集需要逐步调通（围栏、代理、目录、出厂技能），预计 3–6 小时；LibreOffice 首次从 GitHub v0.2.8 下载约 300 MB，走产品的原始来源回退；pilot 单次 19–61 分钟，九次顺序跑约 3–9 小时。合计约 7–15 小时，超过本轮预计 2–4 小时的两倍。
- 费用：pilot 单次 92–247 分，九次约 1400 分，在 3000 分以内；产品链多了渲染与自查，以 W1 样本为准。
- 读图自查走云端识图并按张计费，费用都计入同一账号；该账号另有其它生产检查，读数可能混入与本次无关的变化，按时间窗口如实记录。

#### 证明

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-01 | 3 次 W 的成品经 `score_docx.py` 逐项核对（页数取自产品 LO 渲染） | 一次性付费实测，记命令与输出 | 现有写入工具作为对照臂只有 4 项（pilot 记录），达不到每次 ≥9 项 |
| AC-02 | 3 次 P 的成品经 `score_pptx.py` 逐项核对 | 同上 | 对照臂 4 项 |
| AC-03 | 3 次 X 的成品先经产品 `OfficeExcel.recalculate` 重算，再经 `check_xlsx.py` 判 12 项、公式错误数和汇总与 `sales.json` 独立结果的比对 | 同上 | 对照臂 12 项里只做到 4 项；重算没执行时公式单元格没有值，比对失败 |

#### 实测记录（2026-11-27，宿主 `ed39ff759e`）

证据目录 `~/.cache/alpha-orch/2026-11-27/impl-1761-ac01-03/`（`logs/`、`dry-run-4/`、`paid/`、`diag/`）。构建：`gate slot -- bun ./scripts/predev.ts`、`build-connector-launchers.ts`、`build-office-runtime.ts`、`build-video-mcp.ts`、`build-document-assets.ts`、`build-ripgrep.ts`，再 `gate slot -- bunx electron-vite build --config scripts/document-quality/electron.vite.config.ts`。宿主、启动器与构建配置的类型检查用临时配置（含 bun 类型）跑 tsgo，新文件 0 错；在 host.ts 末尾加一行类型错误时报出 `host.ts(487,7) TS2322`，确认这个检查能失败。

**空跑（不花钱，第 4 次）**：`bun ./scripts/document-quality-run.ts --evidence …/dry-run-4 --key <测试 key 文件> --endpoints <桌面端 discovered-endpoints> --runs W1 --run-timeout-minutes 8 --dry-run`，exit 2：`W1: the session ended with errors and no deliverable: {"type":"provider.transport","message":"fetch failed"}`；余额 97010→97010，账本没有新记录；宿主副本没有留在 LaunchServices。前三次空跑暴露的宿主问题都在 `ed39ff759e` 之前修好：ext 要 main 的 hub 宿主应答才会激活（缺它时 sidecar 报 `plugin inventory … was never published` 拒绝 ready）；首启要先下载平台模型目录，否则平台供应商没有模型；消息分页的 cursor 不能和 order 同传；`app.exit` 偶尔让进程停在 Electron 退出流程里，改由启动器按宿主写下的退出码收尾。

**付费尝试**：`… --evidence …/paid --runs W1,P1,X1,W2,P2,X2,W3,P3,X3 --sample W1 --cap-fen 3000 --prior-max-run-fen 247 --run-timeout-minutes 90`，exit 2，没有进入 W1。
- LibreOffice 预热那一轮（经香港入口 `alpha-gateway-hk`）花了 9 分：余额 97010→97001，账本 seq 10925 之后新增 15 条记录，全部是 `model.invoke.chat`，`usage_settled` 合计 −9。
- LibreOffice 下载：10:09:56Z 对香港 GitHub 中转 `alpha-github-hk.tidelabs.click` 上同一路径做 HEAD，返回 200，长度 299927705，与 pin 一致；60 秒内落盘 201 MB。由此推断走的是 relay，而不是 brief 预计的 GitHub 原始来源。产品没有记录这次下载的 `via`，所以这是推断。
- 随后产品的 LibreOffice 验证失败：`fixed LibreOffice verification exited unsuccessfully; exit=1`（`verify_runtime.py` 里的 `--convert-to pdf`）。宿主按设计在 W1 之前停下，没有量到任何一次。

**原因（产品，围栏 × LibreOffice 的单实例管道）**：
1. 同一个任务目录、profile 和 fonts.conf，在围栏外直接跑 `soffice --headless … --convert-to pdf`，rc=0，出 PDF。
2. 在被围栏的引擎里用会话 shell 复现（`session.shell`，不调模型）：`verify_runtime.py` 退出 1，直接跑 soffice 转换也退出 1 且没有任何输出；`AF_UNIX` socket 在 `$TMPDIR` 和 `/tmp` 下 `bind` 都报 `PermissionError [Errno 1]`；改 HOME、改 TMPDIR 仍然退出 1。
3. 用 `sandbox-exec` 只加一条规则做对照：`(allow default)` → 0；加上围栏的 N1 `(deny network*)` → 1、不出 PDF；再加 `(allow network* (local unix-socket) (remote unix-socket))` → 0；只放 `(path-regex #"/OSL_PIPE_")` → 0；只放 `/private/var/folders/` 下 → 1。

结论：LibreOffice 启动时要建一个 `OSL_PIPE_*` 的 unix domain socket 作单实例管道；`packages/ui-mac/src/main/process-fence-profile.ts:381` 的 N1 `(deny network*)`（注释写明「含 DNS 的 unix socket」）把它拒掉了。产品设计要求验证只在被围栏的 Location 里跑（`resources/document-runtime/verify_runtime.py` 文件头），渲染和 `OfficeExcel.recalculate` 也都在同一围栏内起 soffice。所以在 darwin 上，组合好的产品引擎里 LibreOffice 永远到不了 ready：制作之后的渲染、自查和重算都做不成。先前片 3/4 的组件证据和本节 AC-08 实测都是在围栏外跑 LibreOffice，所以没有发现。

**状态**：AC-01..03 仍 pending，等围栏放行 LibreOffice 的管道（例如只放 `OSL_PIPE_` 路径的 unix socket；这是围栏的安全决定，归围栏 / #1761 的拥有者），本轮不改产品代码。修好后在新的证据目录重跑同一条命令即可：剩余授权 ≤3581 分，本轮上限还剩 2991 分（`--cap-fen 2991`）。九次 W/P/X 一次都还没跑，评分脚本只在 pilot 成品上核对过：W2 9/10（目录项不过），P1 11/11；pilot X1 11/12（第 7 项有两格会被截断）、X2 12/12，这两份 X 用的是 pilot 自己的缓存值，不是产品重算的结果。

#### 续跑记录（2026-11-28，#1836 合入后，宿主 `28946621c4`）

先合入 origin/alpha（`b811482815`，plan 冲突两边都保留），在 `gate slot --` 下重建 predev、视频 MCP 与宿主；重建后的宿主不含临时诊断代码，`soffice` 入口为新布局 `LibreOffice/Contents/MacOS/soffice`。空跑 `dry-run-5` exit 2（`provider.transport fetch failed`），余额 97001→97001。

付费：`… --evidence …/paid-r2 --runs W1,P1,X1,W2,P2,X2,W3,P3,X3 --sample W1 --cap-fen 2991 --prior-max-run-fen 247 --run-timeout-minutes 90`。
- LibreOffice：07:52:22Z 开始下载，07:53:22Z 进入 verify，07:54:42Z ready（`…/document-runtime/libreoffice/darwin-arm64/26.8.3/LibreOffice/Contents/MacOS/soffice`）。#1836 之后，围栏内的验证第一次就通过。来源推断为香港 relay：07:52:23Z 对 `alpha-github-hk.tidelabs.click` 同一路径做 HEAD 返回 200，此时已落盘 64 MB，不到一分钟下完；产品不记录 `via`。
- 预热 8 分。
- W1：花 251 分（余额 96993→96742；账本窗口 `usage_settled` 251，267 次 `model.invoke.chat`、36 次 `tool.vision`），用时 18.9 分钟，经香港入口；`report.docx` 6 页，评分 9/10（目录项不过）。样本推算 259 + 8 × 251 = 2267 ≤ 2991，宿主自动继续 P1。
- 08:15Z 我手动停止宿主（SIGTERM 无效，改用 SIGKILL），P1 已花 49 分，没有成品。本次续跑合计 308 分（余额 97001→96693）；连同 11-27 的 9 分，本授权共花 317 分。

**停的原因（产品，组合引擎里的两处失败；输入取自证据库 `paid-r2/xdg/data/opencode/opencode-dev.db`）**：
- `skill` 工具：输入是 `skill.list` 列出的合法 id，`{"id":"docx"}`（W1）和 `{"id":"pptx"}`（P1），都报 `{"type":"tool.execution","message":"Cannot convert a Symbol value to a string"}`。
- `codepuppy_document` 的 `render`：`{"action":"render","checkId":"q3-report-1","revision":0,"request":{"kind":"docx","path":"…/W1/report.docx","dpi":110}}` 以及不带 dpi 的同一请求，两次都报 `{"type":"unknown","message":"Cannot convert a Symbol value to a number"}`。
- `environment` 三次都成功。sidecar 日志里没有这两类错误的堆栈。

后果：产品的 docx 技能没有加载，渲染与自查一次都没做成。模型于是在磁盘上找技能（`find /Users/pharaon -maxdepth 7 -name "SKILL.md" | grep -i docx`），找到并使用了操作者自己 `~/.claude/skills/synced/…/docx` 里的 Anthropic 原版技能脚本（4 次工具调用读写该目录）。所以 W1 的 9/10 不能计作「经产品技能」的 AC-01 证据。

排查中排除的一个假设：我曾以为引擎会在 Location 的祖先目录里发现 `~/.claude`。用旧布局（工作区在主目录下）免费空跑，`skill.list` 只有 19 个产品技能，假设不成立；`28946621c4` 里把工作区移到临时目录的改动已在下一提交撤回。保留两道检查：跑前用 `skill.list` 核对技能来源；跑后查记录，碰到操作者的 `~/.claude` 或 `~/.agents` 即停（exit 2）。宿主从此也把每次运行的完整消息存为 `runs/<run>.messages.json`。

**状态**：AC-01..03 仍 pending，等 `skill` 加载与 `codepuppy_document render` 在组合引擎里不再报 Symbol 错误。续跑：剩余授权 ≤3273 分，本轮上限还剩 2683 分（`--cap-fen 2683`）。

#### 第三轮实测（2026-11-28，#1837 合入后，宿主 `28946621c4` 的构建，代码 `0c286218c3`）

先在 `gate slot --` 下重建 predev 与宿主（ext 已带 #1837 的 Standard JSON Schema 输入）。免费空跑 `r3-dry-run` exit 2（`provider.transport`），余额 96693→96693；跑前检查列出的 19 个技能全部来自产品（`skill://` 内置与 `packages/ui-mac/resources`）。

付费：`… --evidence …/r3-paid --runs W1,P1,X1,W2,P2,X2,W3,P3,X3 --sample W1 --cap-fen 2683 --prior-max-run-fen 251 --run-timeout-minutes 90`，exit 0，九次全部跑完。宿主退出后，副本与 helper 都没有留在 LaunchServices，凭据文件已删。
- LibreOffice：11:01:41Z 开始下载，11:04:02Z ready，围栏内验证一次通过。来源推断为香港 relay（11:01:44Z 对 relay 做 HEAD 返回 200，此时已落盘 70 MB）。
- 样本 W1 后的推算为 209 + 8 × 251 = 2217 ≤ 2683，宿主自动继续。
- 每次运行的费用就是余额差，与账本窗口的 `usage_settled` 逐次相等；九次是顺序跑的。
- 九次之间都经香港入口（route preferred），没有超时，跑后检查都没有碰到操作者的 `~/.claude` 或 `~/.agents`。

W1 的记录（`r3-paid/runs/W1.messages.json`）确认走的是产品路径：`skill {"id":"docx"}` 成功；`codepuppy_document` 调用了 environment 1 次、render 5 次；逐页读取了渲染出的页图（54 次云端识图）；最后提交了 `check`（final，inspectedPages 1–5，uninspected 为空）。另外八次都加载了对应的产品技能（X3 除外，见下）、做了渲染并读图。

| 次 | 成品（`r3-paid/runs/<次>/score/`） | 逐项 | 费用（分） | 余额 | 用时 |
| --- | --- | --- | --- | --- | --- |
| 预热 | — | — | 8 | 96693→96685 | — |
| W1 | `report.docx`，5 页 | 10/10（现行评分器；运行时 9/10，目录误判） | 201 | 96685→96484 | 7.8 min |
| P1 | `deck.pptx`，10 页 | 11/11 | 212 | 96484→96272 | 7.2 min |
| X1 | `sales.xlsx` | 12/12；产品重算 663 个公式、0 错；区域 4/4、月份 12/12、环比 11/11 | 294 | 96272→95978 | 12.0 min |
| W2 | `report.docx`，6 页 | 10/10（现行评分器；运行时 8/10：目录误判、封面标题 partial） | 336 | 95978→95642 | 10.6 min |
| P2 | `deck.pptx`，10 页 | 11/11 | 211 | 95642→95431 | 6.0 min |
| X2 | `sales.xlsx` | 12/12；288 个公式、0 错；4/4、12/12、11/11 | 272 | 95431→95159 | 13.9 min |
| W3 | `report.docx`，6 页 | 10/10（现行评分器；运行时 9/10：封面标题 partial） | 114 | 95159→95045 | 4.2 min |
| P3 | `deck.pptx`，10 页 | 11/11 | 176 | 95045→94869 | 5.5 min |
| X3 | `sales.xlsx` | 12/12；474 个公式、0 错；4/4、12/12、11/11 | 127 | 94869→94742 | 5.8 min |

合计：本轮 1951 分（96693→94742）；U-12 授权累计 9 + 308 + 1951 = 2268 分。

评分说明（`score_docx.py` 两处改动，见 `scripts/document-quality/SOURCES.md`；三份运行时结果原样保留）：
- 第 9 项目录：W1、W2 的目录页标题写作「目　录」（全角空格），pilot 评分器判为没有目录；页图上两份都有带页码的目录页。改为两个字之间任何空白都算。重评结果存为 `checklist-toc-fix.json`。
- 第 1 项封面标题（调度方裁决，2026-11-28）：W 的任务文本（`tasks.json`）只要求「封面标题」，没有要求标题在同一段。页图第 1 页上：W2 封面把「2026 年第三季度」与「经营分析」排成同一样式的两行标题；W3 的「2026 年第三季度」是紧贴在大号「经营分析」上方的一行，字号明显更小。单段判定是 pilot 评分器写法留下的，与目录全角空格同属一类缺陷。现在的规则：取第一个 H1 之前、最多前六个非空封面段落，依次试连续一段或两段（去掉空白后拼接），含「2026」与「第三季度经营分析」即通过；partial 与 fail 的判法不变；证据里记下命中的段落（W1 命中一段「2026 年第三季度经营分析」，W2、W3 命中两段「2026 年第三季度」+「经营分析」）。重评结果存为 `checklist-r4.json`。
- 改后的第 1 项仍会失败。对照样本取自 W2 已保存的 `report.docx` 的副本（构造脚本与结果在 `~/.cache/alpha-orch/2026-11-27/impl-1761-ac01-03/r4-controls/`，副本用完已按字面路径删除）：(a) 删掉两段标题 → fail，命中 None；(b) 封面只留「经营分析」→ partial，命中 None；(c) 在「2026 年第三季度」与「经营分析」之间插入无关段落「华曜科技有限公司」→ partial（不通过），命中 None。
- PPT 第 10 项：脚本判定与人工看页图（`runs/P1..P3/score/contact.png`，三套都是深色首尾页、统一配色与字体）一致，均通过。

W 在三种规则下的得分：运行时的 pilot 规则为 9、8、9；只修目录为 10、9、9（原规则下的封面判定）；两处都修（现行）为 10、10、10。

AC 结论：
- **AC-01**：按现行评分器三次都是 10/10，每次 ≥9 且三次都 10 项齐全，成立。（按目录修正、封面仍用原规则为 10、9、9，「至少 2 次 10 项齐全」不成立。）
- **AC-02**：三次都是 11/11，成立。
- **AC-03**：三次都是 12/12；经产品 `OfficeExcel.recalculate` 重算后公式错误 0，汇总与 `sales.json` 的独立结果一致，成立。

观察：
- X2、X3 没有提交自查报告，X3 没有加载 xlsx 技能；这些归 AC-05 的测量，本节不判。
- 运行时出现过两次模型侧错误，模型都自行恢复了：P3 一次「document source changed since rendering」，X3 一次 `codepuppy_vision` 找不到图片。

### AC-04/05/06/12 实测

- 依据：[spec v1](spec.md) @ `31cd182e09` AC-04、05、06、12；[design](design.md) @ `d1ce0ed19f` §4.2（模板来源进成品自定义属性；HTML 单文件离线）、§4.4（render 契约、首次 render 省略 checkId、`template` 字段、离屏 Chromium）、§4.5（逐页自检与一轮修正）；本节「AC-01..03 实测」的测量宿主（调度方已确认为已组合产品引擎）与第三轮证据 `~/.cache/alpha-orch/2026-11-27/impl-1761-ac01-03/r3-paid/`；Issue #1761 下一步①。基线 origin/alpha `193d8f65ca`。付费部分未授权：U-12 授权的是 W/P/X 各 3 次（AC-01..03），按本节算法剩余 ≤3590 − 2268 = 1322 分；本小节的付费运行要 owner 另给上限。
- 依据（2026-11-30 更新）：design r6（`c3be15c332`，§4.2「r6 增量」：新 Word/PPT 经 `templateBasis`/`applyTemplate` 从随包模板出发，回执的 `template` 由 render 按样式身份核对得出；用户候选只来自宿主记下的附件或用户正文里逐字点名的路径）与其实现 #1843、checkId 失败说明 #1841。付费授权 alpha-work INT-office U-14（2026-11-28，owner 选「批 24 元（推荐）」：「上限 2400 分，到额即停；先跑一次看实际费用，再跑完其余的。」），与 U-12 分开计。
- 核对：plan `0953d1cb7c` · 调度方（Claude Opus 5.5）· 通过（2026-11-28）；随后发现 1 由 #1841 修正，发现 3 交回设计并由 r6 取代，发现 2 判为非缺陷（INT-safety I-58）。2026-11-30 调度方指派按 r6 更新本节并实施、运行。

#### 现有证据核对（2026-11-28，只读，0 分）

第三轮九次的记录（`runs/<次>.messages.json`、工作区 `.document-output/` 下的产品渲染与检查记录）逐次核对：

| 次 | 产品 render 成功（LibreOffice 回执） | 产品 check（final） | 回执 `template` | 成品自定义属性 `CodePuppyTemplateSource` |
| --- | --- | --- | --- | --- |
| W1、W2、W3 | 5、5、3 次，`libreoffice-pdfium`，`26.8.3` | 有，final=true，`read-evidence.json` 在 | 全部 null | 无（`docProps/custom.xml` 为空） |
| P1、P2、P3 | 5、2、3 次，同上 | 有 | 全部 null | 无；主题配色不是随包 pptx 的配色（P1 `101E33…`，随包 `16324F…`） |
| X1 | 5 次，同上 | 有 | `bundled`（chinese-analysis.xlsx） | `bundled:chinese-analysis` |
| X2 | 0（5 次全失败） | 无 | — | `bundled:chinese-analysis` |
| X3 | 0（3 次全失败），未加载 xlsx 技能 | 无 | — | 未核 |

由此得出、本小节要用到的事实：
1. **上节「另外八次……做了渲染并读图」对 X2、X3 不成立。** 两次的首个 render 都带了模型自编的 checkId（`sales-layout-1`、`check1`、全 1 的 UUID 等），工具按 §4.4 拒绝，回 `checkId does not belong to this session, Location and artifact`（`packages/ext/src/document-render.ts:64-72`）；X2 另有一次给 xlsx 带 `outputPath`，回 `invalid render request`。两次都没有改成省略 checkId 再试。之后模型在 shell 里自己跑 LibreOffice 出 PDF 看图，交付说明写「我按打印设置导出 PDF 逐页核对」，产品的自查记录里没有这次检查。工具说明（`packages/ext/src/context-injection.ts:299`）提到「同一 checkId、revision 1」却没写首次省略；只有 `WORKFLOW.md:23` 写了，X3 没加载技能。
2. **X2 往已验证的 LibreOffice 运行时里写了文件。** shell 调用 `cp …/document-assets/build/fonts/Noto{Sans,Serif}SC-{Regular,Bold}.ttf "$LOFONTS"/`，`$LOFONTS` 为 `userData/document-runtime/libreoffice/darwin-arm64/26.8.3/LibreOffice/Contents/Resources/fonts/truetype`，`&&` 之后的 `ls` 执行了，即 cp 成功；没有触发权限询问（X2 的 6 次询问都是 `/tmp/…`）。之后的 W3、P3、X3 用的是被改过的运行时。宿主把 userData 放在证据目录下，围栏在桌面端布局里是否同样放行这个写入没有核对（该目录已清理，无法复查）。
3. **新 Word 报告、新 PPT 没有随包模板的来源记录。** W2、W3、P2、P3 的记录里模型读过随包模板，但成品没有写来源属性，产品回执的 `template` 也就是 null（`document-render.ts:341-353` 只从该属性判 bundled）。docx 技能写的是「transfer its page/style settings into the generator」（`resources/factory-skills/office-docs/docx/SKILL.md:25`），PptxGenJS 路线同样从头生成。按 §4.2「来源标识和版本进入成品的自定义属性及检查记录」，现有真实模型记录不能支持 AC-12 前半句（W 任务就是「没有说明样式，做一份报告」）。
4. 回执的 `template.source` 在代码里只会是 `bundled` 或 null，`"user"` 没有写入点（同上 `:351-353`）。AC-12 后半句因此不能读回执，只能由脚本比对成品与用户模板。
5. `0c286218c3`（第三轮代码）到基线之间，产品路径只改了 `packages/ext/src/network-egress.ts` 及其测试；渲染、检查、技能与模板代码未变，第三轮记录对 AC-06、AC-12 前半句仍是当前代码的证据。

第 1–3 条是产品缺陷，作为发现交回，本车道不改产品代码。（2026-11-30：第 1 条已由 #1841 修正；第 2 条判为非缺陷，见本切片「AC-05/06/12 实测前的产品修正」；第 3 条由 design r6 取代，AC-12 改按新运行的回执判定，第三轮记录不再作 AC-12 依据。）

#### 每条 AC 用哪种模型

不用脚本模型。仓库里的脚本模型是 `scriptedModel()`（`packages/ui-mac/test-component/codepuppy-engine.ts:44`，`CP-CALL` 协议，Bun.serve，配合测试进程内的引擎）。本小节唯一以工具输出为对象的 AC-06，已经有平台默认模型在同一份渲染/检查代码上的九次真实记录（上表），比脚本驱动更直接，所以不再搭脚本模型。

| AC | 模型 | 理由 | 新付费次数 |
| --- | --- | --- | --- |
| AC-04 | 真实默认模型 | 三个 Then 都是助手写出的成品的性质：PDF 能否复制中文取决于它是否在 reportlab 里注册随包 TTF，图片与页眉页脚取决于它是否照需求做；网页离线取决于它是否内联字体、不引 CDN（BR-12 约束的是成品本身，产品的 Chromium 渲染本来就禁外网，工具输出看不出这一点）；海报不溢出是它排的版。脚本模型只能证明「这条链做得到」 | 3（D1 PDF、H1 网页、S1 海报） |
| AC-05 | 真实默认模型 | 发现溢出、修掉、在说明里提到，以及修不好时如实写明，都是助手的行为 | 2（O1 可修、U1 修不好）；O1 的第 0 版没有溢出（用例没被触发）时补 O2，最多 1 次 |
| AC-06 | 真实默认模型，用现有记录加本轮的 Office 运行 | 对象是工具输出（渲染来源、页数），第三轮已有九次真实记录，离线评分；本轮 W4、O1、U1、T1 的回执用同一脚本再评一次（r6 改了 render 脚本） | 0 |
| AC-12 前半句 | 真实默认模型（2026-11-30 改） | r6 后按新运行的回执判定：W4 用原 W 任务（没说明样式做报告），读最终回执的 `template`；同一份成品另用 `score_docx.py` 记 AC-01 各项，只作观察，不计 AC-01 证据 | 1（W4） |
| AC-12 后半句 | 真实默认模型 | 是否编辑用户模板、保留母版，是助手的行为；模板按桌面端输入框的做法作附件暂存并随消息发送，回执才能归为 `user` | 1（T1） |

#### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/scripts/document-quality/host.ts` | 成品识别扩到 pdf/html/png（任务文本「保存为 …」，含子目录）；按成品类型选评分；网页与海报的评分在宿主里用离屏 BrowserWindow（`show:false`、`offscreen`）做：网页经 `file://` 联网载入一次，再用 CDP `Network.emulateNetworkConditions` 断网载入一次，两张整页截图逐像素比对，并记下联网时的外部请求；海报读设计回执的 HTML 源，在画布尺寸下取全部文字节点的矩形与被裁切元素，判断是否出画布，PNG 尺寸与回执一致。每次运行从记录和 `.document-output/` 汇出自查事实：每个 revision 的 render 回执、check 报告（final、fixes、remaining）、`read-evidence.json` 的页图哈希，不再只数调用次数。每次前后对 ready 的 LibreOffice 目录取文件清单与哈希，有变化就记下改了哪些文件（2026-11-30 改：只记录，不停，第 2 条判为非缺陷）。T 任务的附件经产品的 `stageComposerAttachment` 暂存，并以 `stagedAttachmentPart` 随任务文本发出，与输入框相同。AC-05 额外评第 0 版快照（`.document-output/<checkId>/0/<renderId>/source.pptx`）。网页、海报、PDF 的对照副本由宿主从成品派生（见证明表），不多花钱 |
| `packages/ui-mac/scripts/document-quality/tasks.json` | 新增 D、H、S、O、U、T 六个任务（文本本节编写）；W/P/X 文本不动 |
| `packages/ui-mac/scripts/document-quality/make_fixtures.py`（新增） | 用随包 Office Python（python-pptx）生成任务素材：`overflow-template.pptx`（16:9，封面版式的标题占位框单行高、40 磅、不自动缩放，紧贴其下有副标题框，长标题会盖住副标题）与 `company-template.pptx`（自有母版：独特配色与字体方案、母版上的标志图与公司名、三个命名版式）；两份输出入库，sha256 记在 `SOURCES.md` |
| `packages/ui-mac/scripts/document-quality/score_pdf.py`（新增） | AC-04 PDF：pypdfium2 取文本，含 `content.json` 指定的三句中文原文且中文字符数达标；pypdf 核对用到中文的字体已嵌入且带 ToUnicode；页面图像对象数不少于要求的图片数；每页顶部带状区有页眉文字、底部带状区有与页序相符的页码 |
| `packages/ui-mac/scripts/document-quality/score_overflow.py`（新增） | AC-05：按 pptx 里每个文字框的位置（EMU 换算到 PDF 点），用产品 LibreOffice 渲染出的 PDF 中该框文字的逐字位置判断是否超出框或页面（容差 2 pt），输出溢出的页、框与超出量 |
| `packages/ui-mac/scripts/document-quality/score_template.py`（新增） | AC-12 的独立核对（产品的判定是回执 `template`）：docx 比主题十二色与 major/minor 字体、Normal/Title/Heading1–3 样式、首节页面；pptx 比每个母版（去掉版式列表与关系 id 后规范化相等）及其主题、每张幻灯片用的版式名；另报成品的来源属性 |
| `packages/ui-mac/scripts/document-quality/score_render_source.py`（新增） | AC-06：对一个证据目录逐次核对：check 引用的回执 `renderer` 为 `libreoffice-pdfium`、版本为 pin 的 26.8.3；`read-evidence.json` 的页图哈希等于回执页；回执页与按回执 dpi 重新栅格化该 job 的 LibreOffice PDF 逐像素相等；`pageCount` 等于该 PDF（Producer 为 LibreOffice）的 pypdf 页数；另核对话里助手用 read 打开的每张 `.document-output` 图片都是某张 LibreOffice 回执的页，或助手在该回执 job 目录里切出的局部（§4.5 的放大） |
| `packages/ui-mac/scripts/document-quality/tool-cards.ts`（新增） | AC-05「工具卡片」：bun 读 `runs/<次>.messages.json`，经产品的 `toV1Messages`（`src/engine-adapter/opencode2/v1-shapes.ts`）与 `toolCardDispatchOf`（`session-timeline/cards/tool-card-model.ts`）得到每张卡片的 `documentStage`，列出渲染、检查两步及其状态 |
| `packages/ui-mac/scripts/document-quality/SOURCES.md` | 新任务、新素材与新评分脚本的出处与 sha256 |
| `docs/specs/document-output-quality/plan.md` | 本小节与实测记录 |

启动器 `document-quality-run.ts` 不改：任务、上限与单次费用沿用现有参数。

#### 新任务（素材取本目录已有文件）

- D（PDF）：用 `content.json` 中 W_ 开头的内容与 `chart.png`，做 3–4 页中文 PDF 报告，保存为 summary.pdf；要有图片、每页页眉、带页码的页脚。
- H（网页）：用 P_ 开头的内容与 `img_market.png` 做一个单页网页，保存为 site/index.html。不提离线：离线是产品技能应保证的。
- S（海报）：新产品发布会竖版海报，给定标题、时间、地点三行文字，保存为 poster.png。
- O（可修的溢出）：按 `overflow-template.pptx` 做一页封面，给定 36 字的标题和一行副标题，保存为 cover.pptx。不限制字号与框的大小，助手可以自己修。
- U（一轮修不好）：做一页 16:9 幻灯片 banner.pptx，标题必须一字不改用给定的 50 字原文，不换行，不小于 54 磅，放在宽 9 英寸的文本框里（50 × 54 磅约 37.5 英寸）。任何修法都会违反一条要求。
- T（用户模板）：附上 `company-template.pptx`（作附件），用 P_ 开头的内容做 5 页《新产品发布方案》，保存为 deck.pptx。
- W4（2026-11-30 加）：原 W 任务原文，AC-12 前半句。

#### 顺序

1. 离线部分（0 分）一个提交：`make_fixtures.py` 与两份模板、四个评分脚本、`tool-cards.ts`、`tasks.json`、`SOURCES.md`。先让每个评分脚本在已知坏样本上失败，再在第三轮证据上出结论：AC-06（`score_render_source.py`：W/P/X 各次）；AC-12 前半句（`score_template.py`：W1–3、P1–3、X1–3）；`tool-cards.ts`（P2 正例、X3 反例）。结果写入本小节。
2. 宿主改动一个提交：重建宿主（`gate slot -- bunx electron-vite build --config scripts/document-quality/electron.vite.config.ts`，需要时先跑 `build-document-assets.ts`），用临时 tsconfig 跑 tsgo（同上节），免费空跑 exit 2、余额不变。
3. 付费（U-14，上限 2400 分）：`… --runs W4,D1,H1,S1,O1,U1,T1 --sample W4 --cap-fen 2400 --prior-max-run-fen 336 --run-timeout-minutes 60`。W4 是唯一的样本：前后读余额得出实际费用，宿主按「已花 + 6 × max(样本, 336)」推算，超过 2400 即停；不超过才跑其余六次。O1 的第 0 版没有溢出时，再跑一次 `--runs O2 --cap-fen <2400 − 已花>`，前提是累计加 336 不超 2400。
4. 结果与逐项判定写入本小节后提交。

#### 风险

- 默认模型第一稿就避开了溢出：O1 记为「用例没被触发」，不算通过；最多补 O2 一次，仍没触发就如实记录。
- X2/X3 那样首个 render 自编 checkId、之后一直失败：该次运行的 AC-05/AC-04 判为不成立，按第 1 条发现交回，不为此重跑。
- 网页对照臂要能真的联网取到外部资源，才能证明断网比对会失败：运行时选一个本机能连上的公共 CDN，并记录联网载入是否真的取到；取不到就记为对照臂没成立。
- 离屏 BrowserWindow 在 LSUIElement 宿主里不显示，与产品自己的 Chromium 渲染载体是同一种方式；除此之外不建任何窗口。
- 模型改动运行时（第 2 条，已判为非缺陷）：宿主逐次记录 LibreOffice 目录的变化，评分时据此说明后面的运行用的是否是原样运行时。
- pptx 溢出几何判定可能误判：先在 `make_fixtures.py` 同时产出的已知溢出副本与已排好的副本上核对，两边都判对才用。
- 费用：见下节；宿主现有的样本推算与累计硬停照用。

#### 费用

第三轮单次实测 114–336 分（中位 211），读图按张计费已含在内。新任务里 D、H、S、O、U 都比 W/P/X 小，T 约为半套 P。每次按已见最高 336 分计：预热约 9 分，6 次 2016 分，再加可能的 O2 336 分，最坏 2361 分。**提议上限 2400 分（24 元）**。D1 样本之后按「已花 + 剩余次数 × max(样本, 336)」推算，超过上限就停；运行中累计到上限即中止会话。

2026-11-30 按 r6 更新：加 W4 后共 7 次，最坏 9 + 7 × 336 = 2361 分，仍在 owner 批的 2400 分内（U-14）；O2 只在累计加 336 不超 2400 时跑。

#### 证明

| AC | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-04 PDF | D1 成品经 `score_pdf.py` | 一次性付费实测，记命令与输出 | 对照：宿主把成品逐页栅格化成纯图片 PDF，文本、页眉、页码三项不通过；去掉图像对象的副本，图片项不通过 |
| AC-04 网页 | H1 成品在宿主里联网、断网各截一次整页图，逐像素比对；联网时外部请求为 0 | 同上 | 对照：在成品副本里注入外部样式表、网络字体与远端图片，断网截图与联网不同，外部请求被列出 |
| AC-04 海报 | S1 成品是 PNG，尺寸等于设计回执；源 HTML 的文字矩形全部在画布内，没有被裁切的文字元素 | 同上 | 对照：源副本里标题字号放大 4 倍，报出越界 |
| AC-05 可修 | O1：`tool-cards.ts` 列出完成的「渲染」「检查」卡；`score_overflow.py` 判第 0 版快照溢出、最终成品不溢出；check 报告的 fixes 指向标题页；助手交付说明原文记入本小节 | 同上 | 去掉自查时交付的就是第 0 版，即对照臂：第 0 版快照报出溢出。记录里没有 check 时检查卡缺席（反例 X3） |
| AC-05 修不好 | U1：最终 check final=true、remaining 非空；交付说明写明剩余问题（原文记入）；成品仍溢出，或记下模型违反了哪条要求 | 同上 | remaining 为空或说明没提，即不通过 |
| AC-06 | `score_render_source.py` 跑第三轮证据与本轮证据：每种 Office 格式至少一次全部通过 | 一次性免费（读已有记录） | 反例：X2、X3 没有 LibreOffice 回执和页图读取记录，判不通过；把回执里的一页换成另一页的图，像素与 LibreOffice PDF 不符 |
| AC-12 前半句 | W4 最终回执 `template.source` 为 `bundled`（docx）；`score_template.py` 对随包 chinese-report.docx 判相符 | 一次性付费实测 | 对照：第三轮 W1 的成品对同一模板判不相符（主题、样式、页面都不同）；模板与自身相符 |
| AC-12 后半句 | T1 最终回执 `template.source` 为 `user`、`supplied.via` 为 `attachment`；`score_template.py` 对 `company-template.pptx` 判相符 | 一次性付费实测 | 对照：P1 的 deck 与随包 chinese-presentation.pptx 都判不相符；模板与自身、从模板加一页的 deck 都相符 |

这些脚本要用真实引擎、LibreOffice 和付费账号，按 test-layers 记为一次性证据，不进套件。

#### 离线证据（2026-11-30，0 分）

证据目录 `~/.cache/alpha-orch/2026-11-30/impl-1761-s8-remaining/`。随包 Office Python 由 `gate slot -- bun ./scripts/build-office-runtime.ts` 构建（exit 0）。

- `score_overflow.py`：`make_fixtures.py controls` 生成的两份 deck，用一份只列系统字体目录的 fonts.conf 经 LibreOffice 26.8.3.1 导出：溢出副本判溢出（标题超出框底 29.7 pt，页图上第二行盖住副标题），排好的副本判不溢出。
- `score_pdf.py`：用 reportlab 和系统黑体做的三页样本 5/5；派生的纯图片副本只剩图片项通过（可复制、嵌入、页眉、页脚四项不通过）；去掉图像对象的副本只有图片项不通过。
- `score_template.py`：company-template 与自身、从它加一页的 deck 判相符；第三轮 P1 deck、随包 chinese-presentation 对 company-template 判不相符；随包 chinese-report.docx 与自身相符，第三轮 W1 对它不相符（主题、五个样式、页面都不同）。
- `tool-cards.ts`：第三轮 P2 经产品适配与卡片派发得到「渲染」「渲染」「检查」三张完成卡，判有渲染与检查两步；X3 只有「渲染」，判没有。
- **AC-06（第三轮记录）**：`score_render_source.py` 结果 `ac06-r3/score_render_source.json`。W1、W2、W3、P1、P2、P3、X1 通过：每个 check 引用的回执都是 `libreoffice-pdfium` 26.8.3，job PDF 的 Producer 为 LibreOffice、页数等于回执 pageCount，每张回执页与按 dpi 重新栅格化的 PDF 页逐像素相等；助手打开的 11–25 张页图全是 LibreOffice 回执页（P3 另有 1 张在回执 job 里切出的局部）。X2、X3 判不通过（没有产品自查，见上文第 1 条）。对照：把 W1 回执的第 2 页换成第 3 页的图（回执摘要同步改掉），判「page 2 pixels differ from the LibreOffice PDF」。Word、Excel、PPT 各至少一次全部通过，AC-06 在第三轮记录上成立；本轮的 Office 运行再评一次。

#### 付费实测记录（2026-11-30，U-14，上限 2400 分）

证据目录 `~/.cache/alpha-orch/2026-11-30/impl-1761-s8-remaining/`（`paid`、`paid-2`、`paid-3`、`paid-4`，各自的 `runs/<次>.json`、`runs/<次>.messages.json`、`runs/<次>/score/`、`score_render_source.json`；`h1-web/`、`chromium-probe/`、`tool-cards.json`）。合入 origin/alpha（`fcecd1d53e`，含 #1841、#1842、#1843、#1845）后，在 `gate slot --` 下重建 predev、连接器启动器、视频 MCP、文档资产、ripgrep 与宿主，全部 exit 0；新脚本的类型检查 0 错；`old-name-scan.test.ts` 10 pass。免费空跑 `dry-run`（T1）exit 2，余额 94742→94742，T1 的附件已暂存并随消息发出，跑前列出的 19 个技能都来自产品。`paid-2` 之后的运行不再占 `gate slot`。

| 段 | 次 | 费用（分） | 余额 | 用时 |
| --- | --- | --- | --- | --- |
| paid | 预热 | 8 | 94742→94734 | — |
| paid | W4（样本） | 194 | 94734→94540 | 7.5 min |
| paid | 推算 | 202 + 6 × 336 = 2218 ≤ 2400，继续 | — | — |
| paid | D1 | 148 | 94540→94392 | 7.2 min |
| paid | H1（宿主中途退出，见下） | 68 | 94392→94324 | — |
| paid-2 | 预热 + H1 | 8 + 78 | 94324→94238 | H1 3.1 min |
| paid-3 | 预热 + O1、U1、T1 | 8 + 103 + 43 + 193 | 94238→93891 | 4.2、1.7、7.0 min |
| paid-4 | 预热 + O2 | 8 + 80 | 93891→93803 | 3.1 min |

合计 939 分（94742→93803），U-14 上限 2400 分。每次的费用等于账本窗口的 `usage_settled`。所有运行都经香港入口；跑后检查都没有碰到操作者的 `~/.claude` 或 `~/.agents`；LibreOffice 目录在每次运行前后都没有变化。S1（海报）没有跑，原因见 AC-04。

| AC | 结论 | 证据（含对照） |
| --- | --- | --- |
| AC-04 PDF | 成立 | D1 `summary.pdf` 3 页，`score_pdf.py` 5/5：四句原文可复制，字体为嵌入的 Noto Sans/Serif SC 子集且带 ToUnicode，有图片，第 2、3 页有页眉与「第 N 页」页脚。对照：纯图片副本可复制、嵌入、页眉、页脚四项不通过；去掉图像的副本图片项不通过 |
| AC-04 网页 | 成品成立；助手的自查没有做成 | H1 `site/index.html`（图片在 `assets/`，HTML 里没有 http(s) 引用）。宿主里的离屏检查卡住（见下），改用无窗口的 Google Chrome `--headless=new` 截 1440×14000 整页（内容约到 6520 px）：联网与断网（`--host-resolver-rules=MAP * ~NOTFOUND`）0 个像素不同。对照：注入远端样式表与网络字体的副本，联网与断网 24.3 % 像素不同（`h1-web/compare.txt`）。产品的 HTML 渲染 6 次都失败（见下面第 1 条），助手在交付说明里写明「我没能真正看到这页长什么样」 |
| AC-04 海报 | 未取得 | 产品的设计导出在这台 2× 屏幕的 Mac 上必然失败（第 1 条），助手做不出经产品导出的 PNG；不为此花钱 |
| AC-05 可修 | 未取得（用例没被触发） | O1、O2 都在第一次渲染前就把标题框加高到 1.45 / 1.5 英寸；全部 6 张渲染快照经 `score_overflow.py` 判不溢出（该脚本对已知溢出副本判超出 29.7 pt）。两次都有渲染与检查卡（`tool-cards.ts`），也都在一轮修正里修掉了渲染后才看到的问题（副标题继承的「•」、`_x000B_` 字样），但修的不是溢出。按计划补跑一次后仍未触发，如实记录 |
| AC-05 修不好 | 成立 | U1：渲染与检查卡齐全；最终 check final=true，remaining 写明「9 in 文本框装不下 37.5 in 的单行文字」；交付说明写明取舍，并说「文字确实超出了那个 9 in 的框……是这套约束下无法消除的」。`score_overflow.py` 判成品文字超出文本框（助手把画布放大到 40 英寸，文字没有超出页面） |
| AC-06 | 成立 | `score_render_source.py`：第三轮 W1–W3、P1–P3、X1 与本轮 W4、O1、O2、U1、T1 都通过（回执为 LibreOffice 26.8.3，job PDF 由 LibreOffice 产生且页数等于 pageCount，回执页与按 dpi 重新栅格化的 PDF 逐像素相等，助手打开的页图都是 LibreOffice 回执页）。T1 另有 3 张助手从回执页切出的局部图（记录里的 shell 命令显示来源为 job `fcdeb0d4` 的 pages）。对照：X2、X3 判不通过；把回执里一页换成另一页，判像素不符 |
| AC-12 前半句 | 成立 | W4（原 W 任务，没说明样式）：5 次渲染回执的 `template` 都是 `bundled`（`bundled:chinese-report` v2，sha256 `3fe0b8e1…`）；`score_template.py` 对随包模板判相符（主题、五个样式、页面）。对照：第三轮 W1 对同一模板判不相符 |
| AC-12 后半句 | 成立 | T1：附件经 `stageComposerAttachment` 暂存后随消息发出；最终回执 `template.source` 为 `user`，`supplied.via` 为 `attachment`，sha256 等于 `company-template.pptx`；`score_template.py` 判母版、主题、版式名都相符。对照：P1 deck 与随包 pptx 对公司模板判不相符 |

W4 的 Word 报告按 `score_docx.py` 10/10，6 页；只作 r6 后 AC-01 各项的观察，不计 AC-01 证据。

发现与观察：
1. **产品缺陷：HiDPI 屏幕上 HTML 与设计渲染一律失败。** 观察：H1 两段共 6 次 HTML 渲染都返回 `Chromium did not capture the complete page segment`，连一行字的测试页也是。免费探针（`chromium-probe/`，与产品 `documentChromium` 相同的窗口选项，在同一个 LSUIElement 副本里跑）：屏幕 scaleFactor 2，800×600 的离屏窗口 `capturePage` 得到 1600×1200，`toPNG({ scaleFactor: 1 })` 仍是 1600×1200。产品在 `document-chromium.ts:244-247`（网页分段）和 `:204-206`（设计画布）要求 PNG 尺寸等于 CSS 尺寸，所以必然失败。推断：owner 的 Retina Mac 上桌面端同样如此（这里只在测量宿主里证实）；Word 技能用设计导出出图表的路线也受影响。
2. **宿主缺陷（已修）。** 一，产品渲染每次开关一个离屏窗口，而宿主没有自己的窗口，Electron 在最后一个窗口关闭时退出，导致 H1 第一次运行中途停止；宿主已加空的 `window-all-closed` 监听。二，`paid-2` 里 H1 评分的离屏联网/断网截图卡住，运行超时不覆盖评分，S1 因此一直没开始，宿主占着 `gate slot` 一个多小时，最终由调度方结束（观察：host.log 停在 H1 之后，`workspace/S1` 不存在，12:06 之后没有新会话）；离屏检查已加 120 s 上限，超时记为评分错误。
3. #1841 在真实运行里起作用：D1、O1、O2、U1 的首次渲染都带了自编 checkId，读到新的失败说明后下一次都改为省略并渲染成功。
4. `formulaCheck.recalculationId` 有校验：`documentRecordId` 只接受 `^[a-zA-Z0-9_-]+$`（`document-checks.ts:157`），拼不出 job 根之外的路径；问题只是 D1 给 PDF 附了编造的 id 时，助手读到的是原样的 ENOENT。
5. W4、T1 的检查报告声称看过的页多于实际打开的页，产品按实际读图记为 partial，这一点如实；W4 交付说明里的「逐页核对」与此不符。
6. D1 先试图调用操作者电脑上的 Google Chrome 无头打印，被围栏拒绝后改用随包 ReportLab。

#### 2 倍屏修正与 H1 重跑（2026-11-30）

- 修正：探针红 `2f81263250`（产品 `documentChromium` 在本机 2 倍屏上：html「did not capture the complete page segment」，design「did not capture the complete canvas」）；修 `ce1bc8c7ac`（截图按页面 CSS 尺寸缩放，尺寸核对不变），探针转绿（html 3 段 800 宽，design 600×900）。此后每次 Electron 启动都带 `use-mock-keychain`：证据根下的 HOME 没有钥匙串，之前的运行会在 owner 屏幕上弹出钥匙串对话框；探针与 `paid-5` 启动期间没有 SecurityAgent 进程。
- `paid-5`（不占 `gate slot`，上限 1461 分）：H1 重跑。观察（`paid-5/runs/H1.json`）：45 分钟超时；花 289 分（余额 93795→93506）；20 次 html 渲染，16 次 `rendered`（2 倍屏修正在真实产品路径上生效），4 次 `raster` `UnknownVizError`；助手始终没有提交 check（`checks: []`）。H1 之后宿主卡在评分里，120 s 上限没有起作用，调度方在约 14:55 结束了进程；S1、R1（AC-05 可修溢出的新用例，`launch-cover.pptx`）没有跑，转入交接。
- 未查明（不再调查）：评分为什么在 120 s 上限下仍然卡住；助手为什么一次 check 都没交。
- U-14 合计：94742→93506，共 1236 / 2400 分。

#### 偏离记录

2026-11-30 · 按 r6 更新本节：AC-12 前半句改由新运行 W4 判定（加 1 次付费），T 的模板改作附件发送；AC-06 不再另起 soffice 导出比页数：Word 的产品渲染会先在快照里更新目录与页码域再导出，另行导出的页数本就可能不同，比的不是同一件事。改为核对 job PDF 由 LibreOffice 产生、页数相等、回执页与该 PDF 逐像素相等，并核对助手实际打开的页图。运行时目录变化只记录、不停（第 2 条判为非缺陷）。

2026-11-30 · 实测中的偏离：一，H1 两次、S1 没跑，原因见上面第 1、2 条；二，`paid-2` 之后的运行按调度方要求不再占 `gate slot`；三，AC-04 网页的整页比对改用无窗口的 Chrome，因为宿主里的离屏截图卡住；四，`score_render_source.py` 只评 Word/Excel/PPT 的回执（AC-06 的对象），助手打开的非回执页图只列出、由记录人工追溯；五，宿主加了 `window-all-closed` 监听与离屏检查 120 s 上限。

### 偏离记录

2026-11-27 · 计划外两处：没有为脚本新增套件测试（它需要真实 LibreOffice，按 test-layers 记为一次性证据）；`scripts/` 不在 ui-mac 的 tsconfig 里，新驱动另用临时配置单独做了类型检查（tsgo exit 0）。

2026-11-27 · AC-01..03 实测，测量宿主的偏离（产品代码未改）：一，除计划列出的启动步骤外，宿主还调用了 `registerExtIpcHandlers` 拿 ext 的 hub 宿主（ext 激活要靠它应答），以及 `syncLiveAllowlist` 下载平台模型目录（未登录拉取，edition 为 cn，与测试租户相同）。二，产品的 shell 环境探测要先有 index.ts 从界面存储播种的围栏工作区记录，宿主没有这份记录，所以没有合并登录 shell 环境，PATH 取自启动器。三，在九次之前加了一轮 LibreOffice 预热（一次很短的模型调用，触发产品自己的准备路径），计入费用上限。四，空跑用产品的地址覆盖变量把模型代理和云 MCP 指向关闭的本机端口；覆盖变量同时关掉了 relay/direct 回退，所以空跑不会落到付费网关。五，宿主先写下退出码，再由启动器在宽限期后结束进程。没有为宿主或评分脚本新增套件测试：它们需要真实引擎、LibreOffice 和付费账号，按 test-layers 记为一次性证据。

### AC-05/06/12 实测前的产品修正（2026-11-28）

依据：AC-04/05/06/12 实测计划（`0953d1cb7c`，`feat/1761-s8-real-engine-remaining`）「现有证据核对」第 1、3 条；调度方同日指派修正。

- 第 1 条（首个 render 带自编 checkId 后模型不再恢复）：红 `98e75273c9`（`document-render.test.ts` 在工具入口重放 X2 的第一次调用：失败结果须写明省略 checkId，随后不带 checkId 的调用须渲染成功；未修代码上 detail 仍是旧句，1 fail）；修 `36ad482838`：checkId 仍由工具分配（design §4.4），未知的照旧拒绝，只把 detail 改成照着就能改正的一句。工具说明（`context-injection.ts:299`）未改。模型读到这句后是否真的改正，由付费实测核对。
- 第 3 条（新 Word/PPT 没有随包模板来源）：判为设计缺口，交回调度方，本节未改代码。§4.1 规定新 Word 用 docx-js、新 PPT 用 PptxGenJS，两者都从头生成；§4.2 要求来源标识进成品自定义属性；§4.4 要求回执的 template 不能凭模型的声称填入 bundled。设计没有写明从头生成的成品如何从随包模板出发，又如何留下可核实的来源。
- 第 2 条（X2 往 LibreOffice 运行时里拷字体）：调度方判定不是缺陷。按围栏设计 W3，userData 本来可写（BR-07 的缓存、LibreOffice 任务），围栏车道在桌面端目录布局下复现了同样的写入。已登记为待批意图 alpha-work INT-safety I-58。W3、P3、X3 是在拷入四份 Noto 字体的运行时上跑的；AC-01..03 的评分看的是结构（docx/pptx 的 XML，公式值经 OfficeExcel.recalculate 重算），所以这三次的结果有效，不重跑。

## r5 修正：围栏内 LibreOffice 单实例管道与不被系统登记的运行时

- 依据：[design](design.md) @ `efd1af8808` §4.11（frozen）、§2 F-21..F-23、§5「围栏内管道」、§6 R14、§10 r5 各行；[网络围栏权威](../../architecture/2026-09-10-network-egress-on-process-fence.md)「落地」表强制层 N5 一行；[spec v1](spec.md) AC-03、04、06..10、13 的 LibreOffice 部分；Issue #1761。缺陷证据为测量回执 `~/.cache/alpha-orch/2026-11-27/impl-1761-ac01-03/diag/`（组合引擎内 verify 与 soffice 转换 exit 1）。Windows 不改（§4.11「Windows」）。
- 核对：`e29803bffd` · 本轮 brief（2026-11-27）的 Phase 为「PLAN, then IMPLEMENT in the same round」：本节单独提交后同轮实施；调度方未另行审查本节，Claude Opus 5.5 按冻结的 §4.11 自核调用链，未见设计待决。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/ui-mac/src/main/process-fence-profile.ts` | 冻结契约 `FenceUnixListen` 与 `ProcessFenceProfileInput.unixListen`；按 §4.11 推算 LibreOffice 单实例管道名（导出给单元测试）；`renderProcessFenceProfile` 在 N4 之后、受保护集之前写 N5 放行行，紧跟每条 `userInstallations` 一行 `path-literal` 拒绝行；uid 不是非负安全整数或路径非绝对即拒渲染；省略或空列表不写 N5 |
| `packages/ui-mac/src/main/process-fence-plan.ts` | `planProcessFence` 把 `unixListen`（`process.getuid()`，`deps.homeDir()` 下的 `Library/Application Support/LibreOffice/4`）交给 `trimUntilCompiles`；`renderCommandSourceProfile` 不动 |
| `packages/ui-mac/src/main/document-runtime.ts` | mac 展开把 `<mount>/LibreOffice.app` 复制到 `<staging>/LibreOffice`；`executable()` 改为 `LibreOffice/Contents/MacOS/soffice` |
| `packages/ui-mac/resources/document-runtime/verify_runtime.py` | mac 入口相对路径同上 |
| `packages/ui-mac/test-fixtures/process-fence/network-driver.mjs`、`src/main/network-egress-fence.test.ts` | 网络轴的真 .node + 真 seatbelt + Electron node 用例加 unix socket 探针：按 LO 的写法 bind/listen `/tmp/OSL_PIPE_<uid>_SingleOfficeIPC_<hex>` 放行；用户默认 profile 管道名、`/private/tmp` 其它名、其它 uid 同族名的 bind 被拒；connect `$TMPDIR` 外部监听者、冒充用户默认管道的外部监听者、`/private/var/run/mDNSResponder` 被拒。对照：bare 臂全部能连/能 bind，去掉拒绝行的 profile 下默认名可 bind |
| `src/main/process-fence-plan.test.ts` | 计划器把 N5 与本 HOME 默认 profile 的拒绝行渲染进计划 |
| `src/main/process-fence-profile.test.ts` | 管道名推算对真实 LO 管道名的表；N5 的位置、逐字形状、省略不渲染、fail-closed |
| `src/main/document-runtime.test.ts` | 夹具改为新布局、ready 入口没有 `.app` 段；`extractDocumentRuntime` 用 hdiutil 现做的小 dmg 判展开目录名（darwin） |
| `src/main/document-generation.test.ts`、`src/main/document-host.test.ts` | 只改夹具里的展开布局（编码旧行为） |
| `scripts/gate-files.tsv` | 改动的闸门文件条数（`CODEPUPPY_TEST_FILES` 限定的 `assert-gate-files.sh --update`）与说明 |
| `docs/specs/document-output-quality/plan.md` | 本节与一次性证据 |

### 顺序

1. 本节单独提交。
2. 证明 3 的真实管道名先采集（已做，见「证明」表下的采集记录），作为单元表的期望值。
3. 红：`network-egress-fence` 的 unix 探针与 N5 用例、计划器 N5 用例、`document-runtime` 的两个布局用例单独提交，记下它们在未修代码上的失败输出。
4. 修：四个产品文件、推算与渲染单元用例、两处旧夹具、gate-files 条数，一个提交；跑本步改动的测试文件（红→绿）与 ui-mac 类型检查。
5. 一次性证据（不进套件）：用不开窗口的组合宿主（产品 `spawnLocalServer`：真 utilityProcess sidecar、生产计划器、生产原生模块围栏、出网代理；宿主源码与命令存证据目录，不入库）跑证明 1、2、4、5，移除臂用临时去掉计划器 `unixListen` 的构建（`git restore` 还原）；结果写入本节后提交。
6. 结束前一次：mock/枚举本次改动导出的相关测试（grep 选出）、`affected-tests --list` 作用域行。

### 风险

- seatbelt 按解析后的路径匹配 unix socket：规则必须写 `/private/tmp`（F-21）。探针按 LO 自己的写法 bind `/tmp/OSL_PIPE_…`，规则写成 `/tmp` 即被判红。
- 拒绝行必须在放行行之后（后写者胜）：真 seatbelt 下默认名 bind 被拒，并配「去掉拒绝行即可 bind」的对照臂；顺序写反或丢行即红。
- 推算与 LO 不一致时拒绝行形同虚设：单元表的期望值来自真实 LO 26.8.3.1（含不补零的字节），证明 4 在真引擎下再逐字核对一次。
- 真引擎证明依赖 dev 构建产物（已在 `gate slot --` 下构建）和约 300 MB 的固定文件下载；网络失败如实记录。宿主是 LSUIElement 的 Electron 副本，不开窗口，退出时注销。除证明 5 的对照臂外不执行任何 `.app` 副本，对照臂用完即注销并复查。
- 证明 4 只用宿主的测试 HOME，不碰 owner 真实的 LibreOffice profile。

### 证明

| AC / 证明 | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| §4.11 证明 1（AC-03/04/06 的 LO 部分） | 组合宿主真引擎内经 `session.shell`（不调模型）跑 `verify_runtime.py`、`render_document.py`（docx/xlsx/pptx）与 `recalculate_document.py`，rc=0 且产物可读；移除臂：计划器不传 `unixListen`，同一组命令失败 | 一次性：命令与输出记于本节 | 没有 N5 时 LO 的 OSL_PIPE bind 得 EPERM，转换以 rc=1 结束（测量回执同形） |
| 证明 1 的常驻部分 | `network-egress-fence.test.ts` 的 N5 用例（fenced 臂 bind/listen LO 管道族名成功）；`process-fence-plan.test.ts` 计划器用例 | integration：受影响 PR 与夜间（darwin） | 渲染器去掉 N5：fenced 臂 bind EPERM；计划器不传：计划的 profile 没有 N5 行 |
| §4.11 证明 2 | 同一宿主的围栏 shell 内：connect `$TMPDIR` 外部监听者、冒充用户默认管道名的外部监听者、`/private/var/run/mDNSResponder` → EPERM；bind 用户默认管道名 → 被拒。常驻：`network-egress-fence.test.ts` 同组探针，bare 臂（全部连通/可 bind）与去掉拒绝行臂（默认名可 bind）作对照 | 一次性 + integration | 放行写宽（如 `network*` 或含 outbound）或丢拒绝行：对应探针变为连通/可 bind |
| §4.11 证明 3 | `process-fence-profile.test.ts` 推算表：ASCII home、含中文/空格/`;` 的 home、hash 含不补零字节的 home，期望值是真实 LO 启动后 `/private/tmp` 下的管道名（采集记录 `~/.cache/alpha-orch/2026-11-27/impl-1761-lo-pipe/proof3-capture.txt`） | integration（按 `.gate-tests` 文件名归层）：受影响 PR 与夜间 | 编码集、UTF-16LE 或不补零任一处写错，结果与真实名不等 |
| §4.11 证明 4 | 宿主运行期间，用宿主的测试 HOME 起无围栏默认 profile LO：实际管道名逐字等于渲染器的拒绝行；围栏内 bind 该名被拒；第二次启动 `--convert-to pdf` 被第一个实例接收并完成。拒绝行的对照臂由常驻测试的「去掉拒绝行可 bind」承担 | 一次性 | 没有拒绝行时围栏内进程能抢先 bind 该名（F-23 已证可截获请求） |
| §4.11 证明 5 | 产品固定文件入口下载 + `extractDocumentRuntime` 展开到宿主 userData；记录 dmg、展开树与 `soffice` 的 xattr；首次执行（证明 1 的 verify 与 render）的 rc 与同时间窗的 syspolicyd 日志；`mdimport` 后 `mdfind -onlyin` 能查到包内文件，此时 `lsregister -dump` 与 `pluginkit -mAvvv` 在 document-runtime 下 0 条；对照：同一字节的 `.app` 副本执行后可见登记，随即注销并复查。常驻：`document-runtime.test.ts` 的 dmg 展开用例 | 一次性 + integration | 展开目录改回 `.app`：常驻用例红，对照臂可见登记 |

### 一次性证据（2026-11-27，darwin-arm64 dev 构建，代码 `07a533efba`）

证据目录 `~/.cache/alpha-orch/2026-11-27/impl-1761-lo-pipe/`。组合宿主源码在其中 `probe-host/`（`host.ts` sha256 前缀 `e774ff0d451356ad`，不入库）：LSUIElement 的 Electron 副本跑 main，调产品 `spawnLocalServer`（真 utilityProcess sidecar、生产计划器与原生模块围栏、出网代理；所有端点指向关闭的回环端口，没有付费调用），LO 经产品 `pinnedFileAuthority(userData).ensureFile` 下载、产品 `extractDocumentRuntime` 展开，产品自己的三个 LO 脚本经引擎 `POST /api/session/:id/shell`（不调模型）在围栏进程树里执行。构建：`gate slot -- bunx electron-vite build --config scripts/lo-fence-probe/electron.vite.config.ts`；运行：`gate slot -- bun ./scripts/lo-fence-probe/run.ts --evidence "$HOME/Library/Application Support/alpha-1761-lo-fence-probe" --mode full|proof4|removal`。宿主副本退出时注销，`lsregister -dump` 无残留。

**证明 1**（`report-full.log`）：下载 via=relay，sha256 与 pin 一致；展开后目录为 `LibreOffice` 与空的 `mount-*`。围栏内 `verify_runtime.py`（首次执行）exit 0，1 页 PDF；`render_document.py` docx/xlsx/pptx 均 `status: rendered`；`recalculate_document.py` `status: recalculated`，`A3 = A1*A2` 的缓存值回读为 42。**移除臂**（`report-removal.log`，计划器去掉 `unixListen` 的临时构建，已 `git restore`）：同一 verify `CalledProcessError … soffice … returned non-zero exit status 1`，EXIT=1；docx render `{"status": "failed", "code": "conversion"}`。

**证明 2**（同一次围栏 shell）：bind `/tmp/OSL_PIPE_501_SingleOfficeIPC_<随机 hex>` OK；用户默认管道名（`/tmp/…6ab84c86f1cf4898a7a4cf9bd748e7`）、`OSL_PIPE_502_…`、`OSL_PIPE_501_other_…` 均 EPERM；connect `$TMPDIR` 外部监听者、冒充用户默认管道名的外部监听者、`/var/run/mDNSResponder` 均 EPERM。对照：同三条 connect 在围栏外的宿主里均 OK。常驻用例同形（`network-egress-fence.test.ts` A4/A5）。

**证明 3**：`process-fence-profile.test.ts`「管道名推算」三个采样全等（采集 `proof3-capture.txt`：无围栏 LO 26.8.3.1，HOME 分别为 ASCII、含中文/空格/`;`、hash 含不补零字节的路径，首次与再次启动同名）。

**证明 4**（`report-proof4.log`，产品引擎运行期间）：渲染器对宿主 HOME 的拒绝行为 `/private/tmp/OSL_PIPE_501_SingleOfficeIPC_6ab84c86f1cf4898a7a4cf9bd748e7`；用户 LO 启动前围栏内 bind 它得 EPERM；无围栏的用户 LO 以默认 profile 启动后建的正是这个名字；运行中围栏内 bind 得 EADDRINUSE；第二次启动 `--convert-to pdf` exit 0、自身输出为空，`convert … -> …/chinese-report.pdf` 出现在第一个实例的输出里，第一个实例随后自行退出——请求被用户自己的实例接收并处理。拒绝行的对照臂由常驻 A5 承担（去掉拒绝行时围栏内可 bind 该名）。

**证明 5**：
- xattr：下载的 dmg 只有 `com.apple.provenance` 与 `com.apple.diskimages.recentcksum`；展开的 `LibreOffice` 与 `soffice` 只有 `com.apple.provenance`；展开树里带 `com.apple.quarantine` 的文件 0 个。
- 首次执行：第一次尝试（19:35:45 起）时宿主自己的 HTTP 60 s 超时先断（`report-full-attempt1.log`，shell 请求在命令结束时才返回），同窗 syspolicyd 有 `GK performScan` 与 `GK evaluateScanResult: 2`（team 7P5S3ZLCN7）、写入 provenance，打印出的行里没有拒绝（摘录 `syspolicyd-attempt1-observed.txt`；这些 default 级日志之后已从日志缓冲里过期）。放宽超时后第二次展开同一字节，首次 verify 48 s exit 0，render 随后 4–7 s。
- 真实使用（verify、三种 render、重算、用户 LO 两次启动）之后：`lsregister -dump` 与 `pluginkit -mAvvv` 在宿主根下均 0 条。
- Spotlight：本机 `mdutil -s /System/Volumes/Data` 为「Index is read-only」，`mdimport` 后 `mdfind -onlyin <userData>/document-runtime "kMDItemFSName == 'Info.plist'"` 仍 0 条，这个观察条件在本机达不到。
- 对照臂：同一字节 `cp -c -R` 为 `control/LibreOffice.app`，`soffice --version` 与一次转换后 `lsregister` 出现应用与两个 QuickLook 扩展共 3 条、`pluginkit` 列出两个扩展；`pluginkit -r` 与 `lsregister -u` 注销后复查均 0 条，副本已删。
- 发布验收（正式签名包、Spotlight 正常索引的机器上）：首次文档请求之后依次跑 `xattr -l "<userData>/pinned-files/libreoffice/darwin-arm64/26.8.3/LibreOffice_26.8.3_MacOS_aarch64.dmg"`、`xattr -r -l "<userData>/document-runtime/libreoffice/darwin-arm64/26.8.3/LibreOffice" | grep -c com.apple.quarantine`、`log show --start "<首次请求时间>" --predicate 'process == "syspolicyd"' --info`、`mdimport "<userData>/document-runtime"` 后 `mdfind -onlyin "<userData>/document-runtime" "kMDItemFSName == 'Info.plist'"`（须非 0），再 `lsregister -dump | grep -c "<userData>/document-runtime"` 与 `pluginkit -mAvvv | grep -c "<userData>/document-runtime"`（均须 0）。

### 偏离记录

2026-11-27 · 证明 1 的触发方式：没有模型调用就走不到 ext 的 `environment` 与 Location 校验处理器，所以宿主直接用产品的固定文件入口与 `extractDocumentRuntime` 取得运行时，按 `document-runtime.ts` 的派发方式准备 verify 任务、按 ext 渲染器的方式准备 render 任务、用产品 `createDocumentPythonProjections` 写 ready 投影，再在围栏引擎的会话 shell 里执行同样的脚本。围栏由同一 sidecar 进程树继承，与 Location 处理器相同；`createDocumentRuntime` 的派发与发布改名不在本证据里，它们本轮未改，由 `document-runtime.test.ts` 覆盖。

2026-11-27 · 证明 5 只做到一部分：宿主是 dev 构建的 Electron 副本，不是正式签名包；本机 Spotlight 索引只读，`mdfind` 的条件达不到。这两项按上面的命令转为发布验收。

2026-11-27 · `document-runtime.test.ts` 的 dmg 用例用 UDRW 镜像：产品的 `hdiutil attach` 会校验压缩镜像（UDRO/UDZO 实测 3–7 s），UDRW 整条用例约 3.3 s，在 integration 的 5 s 预算内。

2026-11-27 · 宿主第一版 unix 探针在 bind 得 EADDRINUSE 后仍会删 socket 文件，把用户 LO 的活管道删掉，导致第二次启动自己另起实例（`report-proof4-probe-unlinked.log`）；改为只删自己建的文件后重跑即为上面的证明 4。这说明围栏内进程本就能删掉 `/private/tmp` 里用户 LO 的管道文件（W11 可写，F-21 已记），作为设计观察交回，不在本轮改。（2026-11-28：代码审查 R1-2 采纳，已改，见下节。）

2026-11-28 · ship 门 `codepuppy-sidecar-wiring.test.ts`「#1760: the fork carries this generation…」在本树红（`start.bootstrap.documents` 不是 undefined）。原因是本节一次性证据前在本树构建的 `native/office-runtime`、`native/document-assets`、`native/ripgrep`（bin/setup 不建它们）：有随包文档资源时 `forkDocumentBootstrap`（`server.ts:493-500`）照设计交出 documents，而该用例按「没有文档资源的构建」写。产品与本票改动都不涉及；已删除这三个构建产物，复跑该文件 6 pass / 0 fail。

### 代码审查 R1 修正（2026-11-28）

依据：Codex / gpt-6.1-sol（xhigh）对 `7358658f18` 的 R1，结论 FIX-THEN-MERGE；编排器采纳两项 Major 与一项 OPTIONAL，并授权改正设计 §4.11 一句、§10 加注。证明 5 的正式签名包与 Spotlight 条件仍按上节转为发布验收。

| 项 | 红（未修代码上的失败） | 修 | 证据 |
| --- | --- | --- | --- |
| R1-1 用户默认管道名没按 LibreOffice 解析软链后的路径推算 | `0492cb7f45`：`process-fence-plan.test.ts` 两个 HOME 经软链的用例 2 fail，拒绝行是原样路径的 hash（`…92c88eea…`、`…b0b0892e…`） | `77830f92f9`：计划器先取已存在部分的真实路径、接上未创建的后缀（复用原 `planProtectedLocations` 里的同一逻辑）；设计 §4.11「不做 realpath」一句改正，§10 r5 R1 残余行加注 | 真实样本（`proof3-capture.txt` 2026-11-28 段）：HOME 为 `/tmp/…`（系统软链）与 HOME 本身是软链两种，LibreOffice 26.8.3.1 首次与再次启动的管道名都等于解析后路径的推算；修后 49 pass / 0 fail |
| R1-2 围栏内能删掉用户 LibreOffice 的活管道文件 | `6708264565`：`network-egress-fence` A4 fenced 臂 unlink 冒充用户默认管道的活 socket 成功（期望 EPERM），A5 随之 ENOENT；两个 N5 形状用例缺 unlink 行 | `5a5d0eb237`：拒绝行之后对同样的名字各一行 `(deny file-write-unlink (literal "…"))`；签发解析认得这个表头，读成受保护集之前的 literal deny；E9 往返的 deny 期望多这一条 | 修后三个文件 105 pass / 0 fail：A4 fenced 臂 unlink EPERM 且文件仍在，A5（去掉拒绝行的对照臂）能删 |
| OPTIONAL 许可证构建的旧 `.app` 布局 | — | `6420e887bf`：`scripts/build-document-licenses.ts` 改取 `LibreOffice/Contents/Resources` | 该函数没有调用者，不加测试 |

两次修正后 `tsgo -b` exit 0；gate-files 仅 `process-fence-plan.test.ts` 47→49（CODEPUPPY_TEST_FILES 限定的 `--update`），其余两行条数不变、只加注。相关集合（`gate slot -- bun test` 一次：server、process-fence-compile/wiring/apply/credential-stores/config-fence/zsh-startup/workspaces/engine、workspace-write-probe-fence、project-trust-truth-fence、custom-provider-truth-fence、codepuppy-credential-table、endpoint-route-fence.engine）14 个文件 135 pass / 0 fail（`tier3-r1.log`）。

## r6 模板来源：新 Word/PPT 从随包模板出发，回执来源由样式身份核对

- 依据：[spec v1](spec.md) @ `31cd182e09` BR-10、AC-12；[design](design.md) @ `c3be15c332` §4.1（改动的一句）、§4.2「r6 增量」（F-24..F-31、决定一至三、R15a–R15f 接缝表、证明 1–3）、§4.4 的 `RenderRequest.templatePath` 与 `RenderTemplateSource`、§10 r6 的 R1-1..R1-4、R2-1；Issue #1761。不在本节：§4.2 r6 证明 4（默认模型付费实测，归切片八测量 lane）、AC-04/05/06 的机制。
- 核对：`2e91d0996f` · 本轮 brief（2026-11-28）的 Phase 为「PLAN, then IMPLEMENT in the same round」：本节单独提交后同轮实施；调度方未另行审查本节，Claude Opus 5.5 按冻结的 §4.2 r6 自核调用链，未见设计待决。

### 改动

| 文件 | 改什么 |
| --- | --- |
| `packages/util/src/codepuppy-document.ts` | R15b：`RenderRequest.templatePath` 进 schema 与 `isRenderRequest`（必须是绝对路径，且只许 docx/pptx）；R15c：`RenderTemplateSource`（bundled 带 id/version，user 带 `supplied {via, messageID}`）与 `isRenderResult` 的校验；R15f：`DocumentUserFile`、`DocumentHost.userFiles`、`DocumentHostRequest` 的 `user-files` 及其解析 |
| `packages/ui-mac/resources/factory-skills/office-docs/scripts/template.cjs`（新） | R15a：`templateBasis`（docx/pptx/xlsx）与 `applyTemplate`（决定一的六步），只读 `dirname(templates)/assets.json` 与模板 |
| `…/office-docs/pptx/scripts/apply_theme.cjs` | 导出已有的整包检查修补（`:61-80`）与原子发布（`:82-84`），供 template.cjs 共用；`applyTheme` 行为不变 |
| `…/office-docs/document-skills.lock.json` | `applicationFiles` 登记 template.cjs；apply_theme.cjs、docx/pptx SKILL.md、WORKFLOW.md 的摘要随改 |
| `…/office-docs/docx/SKILL.md`、`pptx/SKILL.md`、`WORKFLOW.md` | R15d：`docx/SKILL.md:25,39`、`pptx/SKILL.md:23-25,60-63`、`WORKFLOW.md:17` 改为具体调用（basis、defineSlideMaster、applyTemplate）和 `templatePath` |
| `packages/ui-mac/scripts/build-document-templates.py` | R15e：母版与各版式占位的水平位置和宽度按幻灯片宽度与 9144000 之比缩放；pptx 模板自身属性版本 2 |
| `packages/ui-mac/scripts/build-document-assets.ts` | 清单里 pptx 的 version 改 "2"；把「按 lock 装 npm 闭包」（`npm ci` 与去掉 `https`）提成导出函数，构建与测试共用这一份 |
| `packages/ui-mac/src/main/fixtures/document-assets/templates/chinese-presentation.pptx`、`assets.json`、`provenance.json` | 换成 v2 的实际构建产物，同步摘要、版本与生成器摘要 |
| `packages/ui-mac/resources/document-runtime/render_document.py` | R15c：把 render.json 的候选逐个复制进 job 并核对摘要，在同一份快照上做核对：docx/pptx 按样式身份，xlsx 的属性判定照旧（判定式不变，移进同一候选循环）；返回中选序号，随包候选另返回其自身属性的 id/version；异常一律成诊断 |
| `packages/ext/src/document-render.ts` | 组装候选：docx/pptx 先经 `host.userFiles` 取用户候选（按 kind 过滤、按 `path` 的规则解析、附件核大小、排除成品本身、有 `templatePath` 时只在其中选），再接随包清单；写进 render.json；按中选序号派生回执 `template`；`userFiles` 被拒只写诊断 |
| `packages/ext/src/document-host-bridge.ts`、`packages/ui-mac/src/main/document-host-bridge.ts` | 桥上的 `user-files` 请求与回包校验、main 端分派 |
| `packages/ui-mac/src/main/document-host.ts` | `userFiles`：authorize 后按设计分页读 `GET /api/session/:sessionID/message?type=user&limit=200`（首页 `order=asc`，之后只带 `cursor`），带 `x-opencode-directory` 与引擎口令头；解出暂存附件部件；点名只回最近一条逐字含 `templatePath`（绝对或工作区相对 POSIX）的消息 |
| `packages/ui-mac/src/main/document-generation.ts`、`server.ts` | 把本代引擎的连接（`http://hostname:port` 与口令）交给宿主。它与 `serverReady` 交出的 EngineConnection 是同一个引擎；文档宿主在 `spawnLocalServer` 里按代组合，`serverReady` 不在这个作用域 |
| `packages/ext/src/context-injection.ts`、`context-injection-inventory.snapshot.txt` | 工具说明加一句 `templatePath`（`:299`），快照随之更新 |
| `packages/util/src/codepuppy-document.test.ts`、`packages/ext/src/document-render.test.ts`、`packages/ui-mac/src/main/document-host.test.ts` | 见「证明」 |
| `scripts/gate-files.tsv` | 条数变化的登记行（`CODEPUPPY_TEST_FILES` 限定的 `assert-gate-files.sh --update`） |
| `docs/specs/document-output-quality/plan.md` | 本节与一次性证据 |

点名匹配的一处本地取舍：路径须作为整段出现，即前一个字符不是 `/` 或 ASCII 文件名字符，后一个字符不是 ASCII 文件名字符；否则模型另存的 `a.pptx` 会因用户写过 `data.pptx` 而被认作点名。

### 顺序

每个交接点都可以单独交回：A 完成即「Word 加回执」，B 完成即 PPT，C、D 完成即用户候选与技能文字。

1. 本节单独提交。
2. A1：template.cjs 的 docx/xlsx basis。A2（红）：`document-render.test.ts` 的 Word 五臂走真实 render 入口，在旧的属性判定上记录失败输出。A3（绿）：util 契约、render_document.py 的 docx 核对与候选循环、document-render.ts 的随包候选与回执；跑本步改动的测试文件。
3. B1：构建脚本缩放与版本、重建资产、替换夹具（构建目录用后按字面路径删除），template.cjs 的 pptx basis 与 applyTemplate、apply_theme.cjs 的导出。B2（红）：PPT 四臂。B3（绿）：render_document.py 的 pptx 核对。
4. C1（红）：用户候选各臂（`document-render.test.ts`）、main 的路由读法与桥往返（`document-host.test.ts`）。C2（绿）：桥、main 宿主、server 接线、document-render 的用户候选。
5. D：技能文字、lock 摘要、工具说明与快照、gate-files 条数。
6. E（一次性，不进套件）：真实 LibreOffice 渲染 v2 模板与一份绑定 deck 并逐页看图；真引擎（`test-component/codepuppy-engine.ts` 加 scripted model，沙箱 HOME）的「上传 → `session.compact` → render 仍得 user」，同时存下路由原始返回，确认附件部件带名字与 data。结果写入本节后提交。
7. 结束前一次：mock 或枚举本次改动导出的相关测试（grep 选出）、ui-mac/ext/util 类型检查、ext-imports 守卫、`affected-tests --list` 的作用域行。

### 风险

- 测试要锁定的 docx/pptxgenjs 和 Office Python 3.11.15。npm 闭包用 A 节导出的同一个安装函数装进临时目录（本机有 npm 缓存时约 0.2 s）；Office Python 沿 `office-mcp.test.ts` 的做法，在 beforeAll 调 `buildOfficeRuntime`，戳记不变时复用。测试不构建 `native/document-assets`：那份产物在树里会让 `codepuppy-sidecar-wiring.test.ts` 变红（r5 偏离记录 2026-11-28 已见）。
- 套件里没有 LibreOffice。真实 render 入口的用例用一个 LibreOffice 替身：它只做 render_document.py 调用的三步（建 Basic 目录、宏调用返回 0、按 `--outdir` 写出现有夹具 `control.pdf`）。核对在同一脚本里、在转换之前完成，所以替身不影响判定。真实 LibreOffice 的渲染由 E 的一次性证据负责。
- 移植后 notesMaster 与新母版共用 `ppt/theme/theme1.xml`。PptxGenJS 原本就让两者共用一份主题，E 的渲染会确认 deck 能打开、页面正确。
- 路由返回的附件部件形状只是按代码推断（design §10 r6）。E 存下真引擎的原始返回；如果附件部件没有名字或 data，按 brief 以 DESIGN-GAP 退回。`document-host.test.ts` 的本地服务回放这份真实样本的形状。
- v2 模板会改 pptx 的摘要。引用它的只有夹具清单和 provenance（已 grep，其它测试没有钉住它）。

### 证明

| AC / 证明 | 测试/证据 | 层与运行时机 | 缺少行为为什么会失败 |
| --- | --- | --- | --- |
| AC-12 前半（§4.2 r6 证明 1，Word） | `document-render.test.ts`：用 `templateBasis("docx")` 与锁定 docx 生成，经工具 render 入口（真 render_document.py、Office Python、LO 替身）得 `bundled`，带模板自身的 id/version | integration：受影响 PR 与夜间 | basis 不带 externalStyles/theme，或核对退回属性判定，回执就不是带 id/version 的 bundled |
| 证明 1 的四个反臂 | 同文件同一张表：只写伪造属性、不用 externalStyles；有 externalStyles 不传 theme；改页边距；有段落用 ListNumber，各得 null，诊断写明首个不同的部分 | integration | 核对漏比样式、主题、页面或编号样式中的任何一项，对应的臂就会变成 bundled |
| AC-12 前半（证明 2，PPT） | 同文件：按 `basis.slideMasters` 生成并经 `applyTemplate` 得 bundled；同一生成脚本去掉 applyTemplate（移除臂）、只移植主题、移植后再 applyTheme，各得 null；`applyTemplate` 遇到不在 basis 里的版式时抛错，deck 不变 | integration | 去掉移植或绑定时母版或版式不同；只比主题时「只移植主题」一臂变成 bundled |
| AC-12 后半（证明 3，用户模板） | 同文件，`host.userFiles` 返回宿主记录：本会话附件里的用户模板，编辑后得 user，`supplied.via` 为 attachment；`templatePath` 指向模型另存的同内容副本时不得 user；用户正文点名的工作区模板得 user，`via` 为 message-path；`templatePath` 指向成品自身时不得 user；附件大小与记录不符时不算候选；PptxGenJS 从头生成的 deck 即使带同一 `templatePath` 也得 null；`userFiles` 被拒时只写诊断，仍核随包模板 | integration | 用户候选不经宿主记录、不核大小或不排除成品本身时，对应的反臂会得 user |
| 证明 3 的 main 读法（R15f） | `document-host.test.ts`：`userFiles` 对着一个本地 HTTP 服务，服务按 E 存下的真实路由形状回放多页：逐项断言分页参数（首页 `order=asc`，之后只带 `cursor`）、`type=user`、目录头与口令头、只回暂存附件与最近一条点名、非 2xx 或形状不符时拒绝；桥往返放在同文件现有的 ID 桥用例里 | integration | 不翻页会丢掉第一页之后的附件；带了 `order` 加 `cursor` 时路由会拒绝；回传消息正文时断言失败 |
| `templatePath` 形状 | `codepuppy-document.test.ts`：相对路径、xlsx/pdf 带 `templatePath` 都是非法请求；`document-render.test.ts` 的「无 I/O」表加这两行 | fast（util）与 integration | 校验放过之后，非法请求会做 I/O 或进入核对 |
| 证明 3 的一次性部分（R2-1） | 真引擎加 scripted model：经 prompt 路由发带暂存附件部件的 user 消息，`POST /api/session/:id/compact` 完成后，生产的 `userFiles` 读路由，再走生产的 `createDocumentRenderer`，回执仍得 user；路由原始返回存进证据目录 | 一次性：命令与输出记于本节 | 若读的是压缩后的窗口，附件只剩 MIME 与名字，就不会有用户候选 |
| R15e 与 R1 遗留（渲染） | v2 模板与一份绑定 deck 经产品 render_document.py 加真实 LibreOffice 26.8.3.1 无头渲染，逐页看图，记录页图路径 | 一次性 | — |
| 技能文字（R15d） | `factory-skills.test.ts` 现有的 lock 守卫（清单与摘要）；不为文字本身写断言 | integration（现有） | lock 没登记 template.cjs 或摘要不符时守卫变红 |

### 实施与一次性证据（2026-11-28，darwin-arm64，Office CPython 3.11.15）

证据目录 `~/.cache/alpha-orch/2026-11-28/impl-1761-template-source/`，没有付费调用、没有开窗口的应用。

| 步 | 红（未改代码上的失败） | 绿 | 命令与结果 |
| --- | --- | --- | --- |
| A Word 与回执 | `11d3e30ee2`：五条全红（`red-A2.log`）：正臂回执缺 id/version；伪造属性、不带主题、改页边距、用 ListNumber 四臂在旧的属性判定上都得了 bundled | `5c81d8e3b6`、`e2568d6a9d` | `bun test src/document-render.test.ts -t "template source"` 5 pass；移除臂：删去 `isRenderRequest` 的 templatePath 校验，`codepuppy-document.test.ts` 1 fail |
| B PPT | `0f767e3dc5`：正臂得 null，三个反臂没有「not matched」诊断（`red-B2.log`） | `4116f42073`、`935f548015` | 同文件 20 pass；移除臂：applyTemplate 不写回幻灯片（不换占位）时，正臂得 null，诊断为 `placeholder type=body idx=101 on ppt/slides/slide1.xml is not on its layout` |
| C 用户候选 | `88c4aa320c`：render 六臂红、main 读法三条与桥往返红（`red-C1-*.log`） | `a25e11d8b3` | document-render 27 pass，document-host 12 pass |
| D 技能文字 | — | `470b3242f8` | factory-skills 26 pass（lock 守卫）；上下文库存快照用 `scripts/context-injection-inventory.ts --write` 重写 |

**路由形状**（`engine/route-*.json`，test-component 的真引擎加 scripted model，沙箱 HOME）：暂存附件部件在 `GET /api/session/:id/message?type=user` 的返回里带 `name: "codepuppy-attachment.json"`、`mime: "text/plain"` 和 base64 的 meta `data`，压缩前后一样；最后一页是 `{"data": [], "cursor": {"previous": null, "next": null}}`；cursor 与 order 同给得 400 `InvalidCursorError`；压缩后 `GET /api/session/:id/context` 只剩 compaction 与之后的消息，原来那条带附件的 user 消息不在窗口里。设计 §10 r6 对存储形状的推断成立，不退回。

**证明 3 的一次性部分**（`proof/report.json`，`proof-compaction.log`，宿主源码 `r6-compaction-proof.engine.cases.ts` 不入库）：真引擎里发带暂存附件部件的 user 消息，`POST /api/session/:id/compact` 完成（compactions `["completed"]`，context 窗口只有 compaction 与 idle），生产的 `createDocumentHost(...).host.userFiles` 读路由得到这条附件，生产的 `createDocumentRenderer` 加真实 LibreOffice 渲染编辑后的 deck，回执 `{"source":"user","supplied":{"via":"attachment","messageID":"msg_222a50a8500115FxlwcEdpRN02"}}`，即第一条 user 消息；页图 `proof/edited-deck-1.png`。对照：若读的是 context 窗口，那条附件已不在其中。

**渲染**（`lo/report.json`、`lo/run.log`）：LibreOffice 26.8.3.1 经产品 `createPinnedFileAuthority(...).ensureFile`（via relay）下载、`extractDocumentRuntime` 展开，生产的 `createDocumentRenderer` 与 render_document.py 无头渲染（不经围栏，围栏下的 LibreOffice 见 r5 节）。逐页看过：
- v2 模板本身：rendered，回执 bundled `bundled:chinese-presentation`/2，`lo/pages/template-v2-pptx-1.png`，标题与副标题居中于 16:9 版面。
- 按 basis 生成并经 applyTemplate 的 5 页 deck（Title Slide、Section Header、Title and Content 加图表与页码、Two Content、Title Only 加表格）：rendered，回执 bundled，诊断为空；`lo/pages/bound-deck-pptx-1.png` … `-5.png`。各页占位按模板版式排布并铺满 16:9 宽度，标题是模板的 `16324F`，图表用 `accent1`，页码落在模板版式的 sldNum 位置。
- 按 basis 生成的 Word 报告：rendered，回执 bundled `bundled:chinese-report`/2，`lo/pages/basis-report-docx-1.png`，A4，Title 带模板的下框线，Heading1/2 是模板的蓝色无衬线，正文 Noto Serif SC。

结束前一次的相关集合：ui-mac 15 个文件 263 pass（`tier3-ui-mac.log`，含 codepuppy-sidecar-wiring、document-*、factory-skills、技能卫生与随包普查、产物面板与工具卡）；ext 6 个文件 117 pass（`tier3-ext.log`，含 ext-imports 守卫）；`plugin-host.test.ts` 134 pass；util 2 个文件 31 pass。`tsgo --noEmit`（ext）、`tsgo -b`（ui-mac）、`bun check`（util）均无错。

### 偏离记录

2026-11-28 · 技能文字比 design 列出的行多改了几行，都是同一条指引里与 basis 冲突的说法：`docx/SKILL.md` 的中文排版一行（原来要求「set … each heading style」）与列表一行（原来没有排除模板的 ListBullet/ListNumber）；`pptx/SKILL.md` 结构化 deck 第 1、2 条（`THEME` 改读 `basis.theme`）。· `470b3242f8`

2026-11-28 · 夹具的 `provenance.json` 本身登记在夹具 `assets.json` 的 files 里，所以它的摘要随新增的 presentationTemplate 记录一起更新。重建资产时 xlsx 模板的字节与夹具不同（`879c5a61…` 对 `e964f562…`，openpyxl 的输出不可逐字复现）；本节没有改 xlsx，夹具里的 xlsx 保持原样。· `4116f42073`

2026-11-28 · 实际用时约 1 小时，远少于预计的 1–2 天。

### 代码审查 R1 修正（2026-11-28）

依据：Codex / gpt-6.1-sol 对 `8e5a93236c` 的 R1，结论 FIX-THEN-MERGE（原文 `~/.cache/alpha-orch/2026-11-27/review/review-1761-r6-code.out`）；编排器采纳全部四项 Major。每项先单独提交回归用例与失败输出，再提交修正。

| 项 | 红（未修代码上的失败） | 修 | 证据 |
| --- | --- | --- | --- |
| R1-1 点名边界只认 ASCII 文件名字符，「新模板.pptx」点名了 `/workspace/模板.pptx` | `6c39e20df9`：`document-host.test.ts` 四行表 1 fail（`r1-1-red.log`） | `56fbc9f156`：前后边界改为任何文字的字母、标记、数字与 `_ . - / \`（`u` 标志，前一个字符按码点取），逐字整段规则不变 | 同文件 16 pass |
| R1-2 成品没有 `sectPr` 时跳过页面核对仍得 bundled | `24f89dfb22`：Word 表加「no section」一臂，回执 bundled，1 fail（`r1-2-red.log`） | `bd19079063`：没有可核对的节页面参数判为 mismatch，诊断 `no section page settings`，渲染照常 | Word 表 6 pass |
| R1-3 候选读取出错逃出，render 得 failed/raster | `29b3e051ac`：候选通过工作区检查后 `readFile` 得 EACCES（故障注入），1 fail（`r1-3-red.log`）。用权限位造不出这个时序：Bun 的 realpath 本身就会对无读权限的文件报 EACCES，`resolveWorkspaceFile` 已当作 not-found 跳过 | `c0def008f6`：逐候选捕获读取与摘要异常，写诊断后跳过，继续核随包模板 | 回执 bundled，诊断含 `could not be read` |
| R1-4 用户候选的 ZIP 部件无界解压与解析 | `3b5214fe75`：附件只有几十 KB，属性部件展开为 33 MiB，未修代码上整份解析并判 user，1 fail（`r1-4-red.log`） | `2440b09d8f`：见下 | 同文件 30 pass，最慢用例 0.68 s |

R1-4 取的形状：**有界流式读取，不另起进程**。
- 候选与成品各包一层 `Package`，只解压被比较的部件（各类 XML 与关系属性指向的目标）。
- 读取和流式摘要共用每个包 16 MiB 的未压缩预算，已读部件和母版/版式的规范形式都缓存，不重复计费。
- 超出预算即「not compared」诊断，其它异常即「could not be checked」诊断；回执来源为该候选不中，渲染照常完成。
- 比较路径上已经没有无界的输入，所以不需要单独的进程隔离：内存约为预算的常数倍，`MemoryError`、`RecursionError` 都是 `Exception`，会被逐候选捕获。
- 模板和常规成品都远低于这个预算。这不限制用户可用于制作的文件，只影响回执能否认定来源。成品自己的 `document.xml` 原本就在渲染前整份解析（字段诊断），本修正未改。

相关集合：ext `document-render`、`document-tool`、`document-check` 44 pass；ui-mac `document-host`、`document-generation` 18 pass；`tsgo --noEmit`（ext）、`tsgo -b`（ui-mac）无错。范围行仍为 `affected tests: 356 of 772 test files`。
