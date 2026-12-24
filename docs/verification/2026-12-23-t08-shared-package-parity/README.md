---
id: VERIFY-2026-12-23-t08-shared-package-parity
title: "T08：同一批插件包在内核、引擎与原生桌面的对照"
kind: verification
scope: native
status: active
summary: "用同一份包语料对照内核与 Rust 桌面的摘要、准入、拒绝和转换结果，另用其中一部分定义检查引擎 ext 的快照读取器，修复桌面放行畸形包与误拒有效包的差异，并给出同步、异步、字节、诊断、版本顺序与 Wasm 的结论。"
owners: [owner]
last_reviewed: 2026-12-23
---

# T08：同一批插件包在内核、引擎与原生桌面的对照

产品基线 `alpha-code@6901d04a06`，规格 `alpha-work@23034d5`，macOS arm64，实际运行于 2026-12-22。机器可读回执见 [t08-evidence.json](t08-evidence.json)。

## 结论

<!-- 结论开始：由 t08-evidence.json 的 consumers 生成，t08-consumers.ts 逐字核对 -->
**对语料里的每一例，`@codepuppy/kernel` 与 Rust 桌面的 `codepuppy-extensions` 给出同一个摘要、同一个准入结果和同一组拒绝原因，10 处具名差异除外。** 这是这两者在语料范围内的等价。引擎 `ext` 的快照读取器只核对了其中 28 份定义，与前两者不等价。

| 消费者 | 跑过什么 | 没跑什么 |
| --- | --- | --- |
| `@codepuppy/kernel` | 整份语料：89 份定义、12 份目录、51 个登录回调地址、8 个转换、2 个暂存后被改动的情形 | — |
| Rust 桌面 `codepuppy-extensions` | 同一份语料，由另一套原生代码判断 | 不转换，只核对转换器记录下来的结果 |
| 引擎 `ext` 的快照读取器 | 最初的 22 份有效定义（全部读入）和 6 份曾被桌面装上的畸形定义（跳过 3 份，读入 3 份） | 后来增加的定义、目录、转换和暂存。它信任安装时账本里的校验结果，自己不重做这些检查，所以会读入那 3 份畸形定义 |
<!-- 结论结束 -->

首次对照时有 86 份定义，修复前其中 64 份结果不一致，6 份畸形定义会被桌面装上。

内核与桌面之间是**语料范围内的等价**，不是同源。内核冻结，是包规则的规范。`codepuppy-extensions` 是另写的一份原生解码器，用共用语料交叉验证，不是同一份源码编译出来的，也不是 Wasm 产物。语料没有覆盖的输入，本文不作保证。是否改用同源实现由 U-22 另行决定。

| AC / 门禁 | 结论 | 依据 |
| --- | --- | --- |
| AC-14 | **本任务的部分已核。** 摘要、来源、准入、拒绝和转换用同一批文件核对。卸载、中断回滚和重启恢复由桌面既有测试复跑。必填设置还不能在桌面填写 | 语料、下文“没有证明的” |
| AC-17 | **本任务的部分已核。** 内核与桌面在整份语料上结果相同或差异具名，引擎读取器只核对了上表那 28 份定义。据此保留的自有部分见“Wasm 还是原生 Rust” | 对照表 |
| U-22 第 ③ 项 | **语料范围内的等价已取证。** 是否改用同源实现仍需另行决定 | 同上 |

遵循的有效条款：外部插件在安装时转换并保留来源（ADR-023#import），不隐式继承凭据（ADR-024#inheritance），来源校验与严格解码（ADR-028#source），宿主代码须经同意（ADR-040#host-code），统一包与账本（ADR-052#package），业务域独写（ADR-060#boundaries），按有效条款引用（ADR-062#governance）。

## 复现

```sh
# 内核
(cd packages/codepuppy-kernel && bun test src/decoder.test.ts src/plugin-conversion.test.ts)
# 原生桌面，cargo 须在 PATH
gate slot -- cargo test --manifest-path codepuppy-desktop/Cargo.toml --locked --offline -p codepuppy-extensions
```

两边读的是同一批文件，都在 [corpus](corpus/)。测试写在各模块原有的测试文件里。

| 文件 | 内容 |
| --- | --- |
| [definitions.json](corpus/definitions.json) | 89 份包定义（内核接受 23，拒绝 66）、12 份目录和 51 个登录回调地址（接受 27）。定义写明内核的错误码与位置，或定义的 SHA-256；桌面回答不同时写明 `native` 与原因。目录被拒时，`native` 写明桌面报出的具体原因和是哪个包，测试逐例核对，不接受“反正拒绝了” |
| [conversions.json](corpus/conversions.json) | 8 个外部插件转换和 2 个暂存后被改动的情形，记录转换器的原始输出字节 |
| [record-conversions.ts](corpus/record-conversions.ts) | 有意修改转换器之后，重写上一文件里的 `recorded` 部分 |

转换样本取自仓库已固定来源的 `codex:temporal` 与 `claude:grafana-mcp`（[provenance.json](../../../packages/ui-mac/test-fixtures/plugin-helper/standard/provenance.json)），其余为受控变体。预期的错误码、调用策略和密钥都是手写的，不是从被测程序抄来的。

## 覆盖

| 要求 | 怎么核的 |
| --- | --- |
| 规范 JSON 与摘要 | 23 份有效定义的 SHA-256、8 份转换结果的逐字节 JSON 和内容树摘要 |
| 多组件包与单组件 | 九种组件的包可装。其中的技能单独成包时，组件摘要不变 |
| `openai.yaml` 的 `allow_implicit_invocation: false` | 真实文本转换后策略为否，去掉文件后为是，文件损坏时给出诊断 |
| 普通设置与敏感设置 | 留在来源里的密钥值不出现在定义和任何文件中，只留下名称 |
| JSONC、YAML 与畸形输入 | 允许注释的地方接受，普通 JSON 拒绝并给出诊断，清单中断时其余技能保留 |
| 摘要不符、路径越界、链接逃逸 | 摘要 2 例、路径 5 例、链接 4 例，按内核的错误码和位置拒绝 |
| 更高的 `kernelRevision` | 只报版本一项，不解释其余字段。目录里的其他包照常可用 |
| 整数的上限 | 目录修订、信封修订和下载大小以 2^53−1 为界，与 `Number.isSafeInteger` 相同，超出即拒绝 |
| 登录回调地址 | 按 WHATWG URL 读主机：`http://127.1:4321/callback` 是 127.0.0.1 的合法写法，接受；`https://xn--/cb` 的 Punycode 是空的，拒绝 |
| 未经审核的 session grant | 写进定义是未知字段，安装时另行索取是 `UndeclaredGrant`，导入者自称已审核是 `ClaimsStanding`。客户端会话授权的拒绝由 `ext-session-grants.test.ts` 复跑 |
| 暂存内容损坏 | 转换后文件被改或丢失时不产生包。账本在提交前中断会回滚 |

## 修复了什么

| 差异 | 修复前 | 修复后 |
| --- | --- | --- |
| 畸形定义 | 6 种会被安装：未知字段、写入定义的 session grant、文本形式的调用策略、没有正文的技能、不存在的引擎插件文件、浮动的 npm 版本 | 按内核的语法拒绝，错误码与位置相同 |
| 有必填设置的包 | 拒绝安装，真实的 `claude:grafana-mcp` 装不上 | 可以安装，设置之后再填 |
| 数字与键序 | `1.0`、`1e2` 等写法和部分非 ASCII 键的摘要与内核不同，小数设置不可读 | 按 JavaScript 的写法计算 |
| 版本、长名称、作者、设置名 | 桌面独有的格式限制会拒绝有效包 | 与内核相同 |

这些畸形包装上之后并不能用。把 6 份定义交给引擎真实的快照读取器，3 份被整包跳过，只在日志里留下 `package_invalid`，用户却会看到“已安装”。另外 3 份会被读入。

桌面的规则在 [decoder.rs](../../../codepuppy-desktop/crates/codepuppy-extensions/src/decoder.rs)，逐条对应内核的 `decodePluginPackageV2`。为检查移植有没有漏项，另做了一次性对照：对 6 份基础定义和 22 份有效定义的每个位置做删除、替换和追加，得到 69,408 份变体，内核拒绝其中 60,934 份。两边只有 180 份不同，全部是非 ASCII 文件名排序无法判断、因而没有报摘要不符的情形，桌面在安装时以 `PathCollationUnsupported` 拒绝。

登录回调地址另做了一次性对照：146,531 个生成的地址里，只含 ASCII 的没有一个不同。含国际化域名时没有唯一的标准答案：Bun 1.4.4 与 Node 22.22.3 之间就有 4,705 个不同。例如 `xn--abc-`，Bun 与现行规范拒绝，Node 接受，桌面随规范拒绝。桌面有 393 个地址比两者都宽，原因见下表最后一行；有 2 个比两者都严（切罗基文大写字母），当场修正，修正后由语料核对，没有重跑整个对照。

## 桌面与内核仍然不同的地方

| 情形 | 内核 | 桌面 | 原因 |
| --- | --- | --- | --- |
| 分平台可执行文件 | 接受 | 拒绝 `platformTrees` | 桌面准入还没有对应的模型 |
| 链接到本机目录的包 | 接受 | 拒绝 `materialization` | 没有可核对的内容树 |
| 云端任务 | 接受 | 目录可见，安装时拒绝 `entries` | 共享契约没有云端组件 |
| 非 ASCII 文件名的排序与码位顺序不同，如韩文与汉字并列 | 接受 | `PathCollationUnsupported` | 排序需要完整的 Unicode 排序表，桌面不猜 |
| 只差大小写的两个路径 | 接受 | `CaseCollision` | 在不区分大小写的磁盘上会互相覆盖 |
| 路径里有控制字符 | 接受 | `InvalidArchivePath` | Windows 存不下 |
| 宿主代码包里的链接 | 接受 | `SymlinkInHostCodePackage` | 沿用桌面原有规则 |
| 敏感设置带明文默认值 | 接受 | `SensitiveOptionDefault` | 明文会进入账本与普通配置 |
| 分解形式的本地化文字 | 拒绝 | 接受 | 判断需要 Unicode 规范化表 |
| 登录回调地址的域名里有需要 Unicode 映射表才能判断的字符，如 `https://xn--a-ecp/cb` | 拒绝 | 接受 | 判断需要 UTS #46 的映射表，桌面没有。纯 ASCII 域名和 IP 地址不受影响 |

这些都是原有行为，本次没有新增限制。另有一处在目录层：下载信息只写了一部分时，内核接受目录、只让那次安装失败，桌面拒绝整份目录。

## 消费者对照

| 项目 | TypeScript 内核 | Rust 桌面 | 结论 |
| --- | --- | --- | --- |
| 同步与异步 | 定义、目录和 MCP 登记的解码是同步的。只有转换是异步的，因为 `readFile` 与 `readDirectory` 由调用方提供 | 全部同步，输入已在内存 | 校验可以同步调用，不需要新的回调约定 |
| 字节 | `canonicalJson` 与 `pluginTreeDigest` | 相同 | 语料内逐字节相同 |
| 诊断 | `code`、`path`、`detail` | 相同的 `code` 与 `path`，可附带桌面自己的原因 | 按去重后的集合比较。`detail` 是给人看的文字，不比较 |
| 版本顺序 | `catalogVersionLess` | `version_less` | 21 个版本两两比较，441 组相同 |
| 语法版本 | `KERNEL_REVISION` 9 | 9 | 更高的一律只提示更新 |
| 转换 | 唯一的转换器 | 不转换，只核对结果 | 没有第二个转换器 |

引擎 `ext` 用内核的 `validatePluginStructure` 逐个检查快照里的组件，不做目录、转换和暂存检查。最初的 22 份有效定义经它真实的快照读取器全部读入，旁边的包不受影响。后来增加的定义没有再经它跑过。

## Wasm 还是原生 Rust

**现在保留原生 Rust 校验和 TypeScript 内核，用共用语料约束两者，不改用 Wasm。**

- 内核与桌面都能同步得到同样的结果，引擎本来就调用内核，换成 Wasm 不增加能力，却要给 TypeScript 一侧加上模块加载。
- Rust 一侧还缺 Unicode 排序、规范化和国际化域名映射。现在让它成为唯一实现，会丢掉内核已有的三项判断。
- 代价是同一套规则有两份代码，也就是设计里“双份包校验”的反例。语料能发现已覆盖规则的偏移，不能消除重复。

本机工具链没有 `wasm32-unknown-unknown`，因此**没有构建或测量 Wasm**，以上结论来自接口和差异，不含体积与速度数据。若要改成同源实现，需先补上这三张 Unicode 表并取得跨仓批准。

## 没有证明的

- 只在 macOS arm64 上运行，没有跑 Windows，也没有打开安装后的应用。
- 没有跑内核包的全部测试，只跑了改动的、相关的和选择器选中的文件，全部通过。
- 桌面还没有写入包设置的入口。带必填设置的包能装上，但无法在桌面填写，也不会因此显示“待配置”（按代码阅读，`connector_definitions` 只统计连接器自己的密钥）。
- 桌面写出包文件时只写普通文件（`extensions_host.rs` 的 `write_tree`），包内链接不会落盘（按代码阅读）。
- 有效数字达到 16 位的小数，在 Rust 一侧解析可能差最后一位，摘要会随之不同。修正需要 `serde_json` 的 `float_roundtrip`，要改 `Cargo.toml`。
- 一个对象有多个未知字段时，两边都会拒绝，组件内部报出的那一个可能不同。

需要内核另行决定的两处，本次没有改动内核产品代码：

1. `packages/codepuppy-kernel/src/plugin-package.ts:356` 用不带语言的 `localeCompare` 排序，摘要随运行环境的语言变化。Node 22.22.3 在 `zh_CN.UTF-8` 下把 `docs/中文.md` 排在 `docs/readme.md` 之前，在 `en_US.UTF-8` 下相反。Bun 1.4.4 在两种语言下都按英文排序。
2. 内核允许敏感设置带明文默认值，桌面拒绝。
