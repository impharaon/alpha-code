---
id: VERIFY-2026-12-22-t09-t23-candidate-g10
title: "T09 / T23 原生候选包与 G10"
kind: verification
scope: native
status: active
summary: "构建并脱离源码树运行自包含的 0.4.0 macOS arm64 候选包，把真实的 0.3.10 原地升级到它，验证纯净数据根、在线账本备份、旧数据不变、测试签名的发布清单与 SBOM 及 G10 双平台诚实校验。"
owners: [owner]
last_reviewed: 2026-12-24
---

# T09 / T23 原生候选包与 G10

候选包是正式渠道的 0.4.0，由干净工作树的一个提交构建，交付的是 `native267`（TypeScript AI SDK）。同一提交还构建 `native267RustAi`，只把 AI SDK 换成 Rust。提交、整包摘要和逐项结果见 [g10-evidence.json](g10-evidence.json)、[upgrade-evidence.json](upgrade-evidence.json) 和 [candidates.json](candidates.json)，发布文件样本见 [release/](release/)。引擎 2.2.5 的两份 0.1.0 候选包（`6692a3b5fa`、`a0cf8108e1`）已被取代。依据 ADR-059#runtime、ADR-060#boundaries、ADR-061#rust、ADR-062#governance、ADR-063#entry。

## 各平台结论

| 平台 | 状态 | 含义 |
| --- | --- | --- |
| macOS arm64 | `verified-detached-candidate` | 候选包已构建，发布清单用一次性测试密钥签名，从压缩包解出后脱离仓库运行通过。没有 Apple Developer ID 签名和公证，等待发布授权 |
| Windows x64 | `contracts-verified` | 只核对了跨平台边界（G4/E5）与 DACL、Job Object、薄启动器、内嵌 SQLite 备份的合同。没有构建 Windows 程序，没有 Authenticode 签名，没有在 Windows 设备上运行。本机只装了 `aarch64-apple-darwin` 目标，`cfg(windows)` 的代码也没有编译过 |

macOS 的结果不能代替 Windows。G10 会拒绝没有本平台主机事实的「已验证」，也会拒绝把 macOS 的记录改几个字段后当作 Windows 的：平台、主机、候选包、安装来源、程序路径和扩展名，以及签名清单里的产物平台、大小与摘要必须全部对得上。

| AC | 结论 | 依据 |
| --- | --- | --- |
| AC-02 | macOS 部分通过 | 随包引擎由桌面程序自己找到并启动，全程只有桌面程序和随包 Node 两种进程。账户、扩展安装和对话的旅程，以及第二个桌面进程的重开，见 [T22](../2026-12-22-c6-t24-t25-t26-readiness/README.md)，那里的桌面一侧是测试程序里的发布构建，不是包里的程序。没有在屏幕上开窗 |
| AC-13 | 只覆盖凭据隔离 | 旧端的登录和密钥不进入原生数据根。换号与续期由 [G8 旅程](../2026-12-22-c5-product-entrypoints/README.md)证明 |
| AC-16 | macOS 通过 | 0.3.10 原地升级后，旧数据逐字节未变。渠道数据根相互隔离，模拟的旧端文件逐字节未变，旧端账本一直可写，两端同时到期的任务各归各，原生任务只运行 1 次。与真实 Electron 0.3.10 并行的核对见 [T09](../2026-12-23-t09-clean-root-coexistence/README.md)，那里的原生端是调试构建，不是本候选包 |
| AC-21 | 部分通过 | 干净安装、从 0.3.10 升级、重启、在线备份与损坏拒绝、签名校验通过。没有正式签名，没有 Windows 候选包 |

## 命令

一条命令构建两个候选包，依次做完校验、随包服务、升级、性能和旅程，并跑完 T24 引用的用例和 88 项决定的证明用例。全部通过，而且 T24 认可每一项之后，才更新本目录和 [T22 / T25](../2026-12-22-c6-t24-t25-t26-readiness/README.md) 的记录与页面，不需要再手工改。期间不要改动源码：

```sh
export CARGO_TARGET_DIR=<工作树以外的目录>   # bun 须在 PATH，工作树须干净；Node 由脚本按固定版本和摘要取得
bun scripts/native-package/prove-candidates.ts --out <工作树以外的目录> --released <0.3.10 的 codepuppy-mac-arm64.zip> --journeys 10 --records
```

一步失败不会重试，也不挡住后面的步骤，最后列出每一步的结果。每一步也可以单独运行：`build-candidate.ts`、`verify-candidate.ts`、`verify-services.ts`、`verify-upgrade.ts`、`verify-cases.ts`、`run-benchmarks.ts`、`verify-t22-t25.ts`。`verify-services.ts` 第一次运行要按 `packages/ext/resources/pinned-files.json` 下载约 0.7 GB，之后取自构建缓存。

用例从这里运行：

```sh
cargo test --manifest-path codepuppy-desktop/Cargo.toml -p codepuppy-desktop --test candidate_packaging_and_backup
(cd scripts && bun test ./native-architecture/gates.fast.test.ts ./native-architecture/gates.test.ts)   # G9、G10 与候选包校验
```

## 两个候选包

<!-- candidates: prove-candidates.ts --records -->

|  | `native267` | `native267RustAi` |
| --- | --- | --- |
| 应用 | 240.9 MB，56 个文件 | 245.5 MB，57 个文件 |
| 其中桌面程序 | 49.4 MB | 49.4 MB |
| zip / dmg | 81.6 MB / 81.1 MB | 83.6 MB / 83.1 MB |
| `build` | 1/1 通过，33 秒 | 1/1 通过，33 秒 |
| `verify` | 1/1 通过，28 秒 | 1/1 通过，28 秒 |
| `upgrade` | 1/1 通过，90 秒 | 1/1 通过，101 秒 |
| `benchmarks` | 1/1 通过，399 秒 | — |
| `journey` | 10/10 通过，43–56 秒 | 10/10 通过，46–52 秒 |

<!-- /candidates -->

`journey` 是核心旅程加 `first_scenes_c5` 的两个场景，每次都从新的数据根开始，失败也计入次数。

## 候选包

`Code Puppy.app` 里最大的一块是独立的 Node。

| 位置 | 内容 |
| --- | --- |
| `Contents/Info.plist` | 与已发布客户端相同的名称、标识 `com.tide.codepuppy` 和 `codepuppy://`，版本 0.4.0 |
| `Contents/MacOS/Code Puppy` | release 构建，不含构建机的目录 |
| `Contents/Resources/runtimes/engine/` | 独立 Node 24.24.0、`engine.mjs`（OpenCode 2.6.7）、`sidecar.js`、文件执行器、`assets/`、`codepuppy-ext/`、围栏插件、`office-mcp/tools.json`、逐文件摘要 `runtime-manifest.json`。`native267RustAi` 多一个 `codepuppy-engine-native.node` |
| `Contents/Resources/sbom.cdx.json` | CycloneDX 1.6：桌面的 crate、引擎文件、引擎与 Node；Rust 版另列 AI SDK 的 crate |

- 全部 Mach-O 文件链接的库都属于 macOS。
- 构建按白名单收文件。Electron、`app.asar`、Chromium 资源、preload、TypeScript 宿主、渲染层、源码映射、`ELECTRON_RUN_AS_NODE` 赋值以及构建机目录，出现任何一项即失败。
- 引擎的出网只经过策略代理。
- 应用只运行自己包里的引擎，数据根里放着另一个引擎也不会启动它。只有不在应用里的开发程序才用数据根的引擎。

## 脱离仓库运行

校验的对象是从 `release/` 压缩包解出的应用，放在临时目录里，环境变量只有 `HOME`、`PATH`、`TMPDIR` 和空的 `NODE_PATH`。同一个 `HOME` 里放着一个旧端数据根，它的 SQLite 账本在全程被持续写入。

| 步骤 | 结果 |
| --- | --- |
| `--headless-smoke` 三次：首次、重启、另选数据根 | 退出码 0，说出的版本是 0.4.0。运行时由 Seatbelt 禁止读写开发者主目录与仓库 |
| `--engine-smoke` | 桌面程序启动随包引擎，引擎自报 2.6.7、Node 24.24.0 和构建名，程序与入口都在这个应用里，然后结束它，退出码 0。数据根里事先放好的另一个引擎没有启动 |
| 一轮会话 | 无口令 401，有口令 200；`codepuppy.ext` 为 `active`；对本机零费用 SSE 模型只发 1 次请求，且只经策略代理；第二轮读一个文件，正好 2 次请求。Rust 版的 3 次都由已加载的 Rust 模块计数；退出码 0 |
| 打开的文件与变量 | `ps` 与 `lsof` 采样：开发者目录 0 个，Electron 0 个，没有 `ELECTRON_RUN_AS_NODE` |
| 引擎的身份与行为说明 | 桌面程序启动引擎前写出 `state/engine/codepuppy-identity.md` 和 `codepuppy-behavior.md`。前者写明运行在 Code Puppy 里，后者与源码逐字节一致。只证明文件已写出，没有核对模型请求里带着它们 |
| 退出后残留的子进程 | 0 |
| 留下的文件 | 只在 `com.tide.codepuppy.native` 里，另有一个空的 `~/code-puppy` 项目目录 |

没有窗口时，只有 `--engine-smoke` 能证明桌面程序自己找到并停掉了随包引擎。

**先校验，后解包和运行。** `detached.ts` 的 `openCandidate` 在解包或启动任何东西之前核对清单签名与信任、物料清单、运行时逐文件摘要和整个应用的摘要（`candidate.json` 的 `bundleSha256`），解包前再对压缩包核对一次。任何一项不符就退出，不执行包里的程序。旅程和性能脚本走的是同一道校验。`detached.cases.ts` 用一份会留下痕迹的小候选包逐项改坏来确认：每次都被拒绝，程序没有运行过。

为确认校验能查出问题，改坏三份副本各跑一次，全部失败：放入 `app.asar`、改动更新源里的文件大小、删掉文件执行器。

## 从 0.3.10 原地升级

`verify-upgrade.ts` 取已发布的 0.3.10 压缩包，在临时目录里解出一份副本，让它经自己的更新器换成候选包。结果见 [upgrade-evidence.json](upgrade-evidence.json)，G10 逐项核对，并要求它与上面的候选包是同一个。

| 核对项 | 结果 |
| --- | --- |
| 更新器 | 副本保留发布版自己的 Electron、Squirrel 和 `electron-updater`，从本机的更新源得到 0.4.0 |
| 替换 | 同一路径 `Code Puppy.app`，换后只有一个能启动的应用 |
| 标识不同的包 | 被旧端拒绝，旧应用不变 |
| 旧数据 | 被拒的更新、中途失败的更新、两次更新和每次启动之后，逐文件比对都没有变化 |
| 原生端不读旧数据 | 旧数据目录对它关闭（窗口一读就被内核结束，引擎一侧的目录没有权限），两次启动和引擎都正常 |
| 留在机器上的痕迹 | 更新器写的偏好文件和临时目录都已删除 |

不同于真实升级的地方：两端都换成本次运行的测试标识和临时签名，发布版自己的清单校验由脚本代替（它只认正式密钥，另有用例 `updater-wiring.cases.ts`）。没有碰 `/Applications`、真实数据、钥匙串和真实更新源。

## T09 数据根、备份与共存

用例都在 [`candidate_packaging_and_backup.rs`](../../../codepuppy-desktop/tests/integration/candidate_packaging_and_backup.rs)。

| 用例 | 观察到的结果 |
| --- | --- |
| `every_channel_starts_on_a_clean_owner_only_root_of_its_own` | 三个渠道各用自己的目录，首次启动显示默认值。旧端目录和放进自己目录的 `default.dat` 都没有被采用或改动。目录 `0700`，设置与登录文件 `0600`。放在旧端目录里的数据根被拒绝 |
| `a_ledger_in_use_is_backed_up_whole_and_a_damaged_one_is_refused` | 另一连接持续写入时连做 4 次备份，每份都通过 `PRAGMA integrity_check`，包与组件成套。损坏的账本不备份、不打开，损坏的备份不恢复 |
| `an_older_client_and_the_native_desktop_share_no_state_and_run_each_task_once` | 见 AC-16 |
| `the_windows_side_of_a_root_an_engine_and_a_launcher_is_the_owners_alone` | Windows 侧的参数与描述合同 |
| `a_release_is_accepted_only_as_it_was_signed_and_today_s_client_can_update_to_it` | 见下节 |
| `a_packaged_desktop_runs_the_engine_of_its_own_bundle_and_no_other` | 真实程序只使用应用包内的引擎，进程随后消失 |

备份改为在一个读事务里一次复制全部页面。原先分步复制，其他连接一写入就要从头再来。

## 发布文件

- 清单沿用现有 `ReleaseManifestV1` 与 ed25519 精确字节签名。原生校验器接受脚本写出的原文，拒绝多一个换行、改一个版本号、已吊销的密钥和已撤回的清单。
- 密钥每次构建时生成，私钥不落盘。[正式信任文件](../../contracts/desktop-release-manifest.trust.json)不认这份清单。
- 同样的输入得到逐字节相同的 SBOM，与顺序和时间无关。
- G10 每次都用候选包自己的 `Cargo.lock` 重算 SBOM，并与签名清单里的摘要比对，没有跳过的情形。`g10-evidence.json` 记下 `cargoLockSha256` 与 `candidateBuildCommit`。工作树的 `Cargo.lock` 变了之后，G10 改用[随证据保存的原文件](release/Cargo.lock)，摘要不符即失败。
- 原文件由 `verify-candidate.ts` 与其他发布样本一起写出。压缩合并后取不到构建候选包的提交，也不影响核对。
- `latest-mac.yml` 由仓库自带的 `electron-updater` 6.8.9 解析，选中 arm64 压缩包。`latest.yml` 用样本文件核对了格式。

## 没有证明的

1. **带正式签名的升级**。真实的更新器只接受 Developer ID 签名满足旧端要求的包，候选包是临时签名。签名、公证和发布需要授权。
2. 屏幕上的真实窗口。候选包只跑了无窗口模式。
3. 引擎的文件访问是采样观察。引擎要给子进程套沙箱，而 macOS 的沙箱不能嵌套，所以不能像桌面程序那样由内核禁止。
4. 一轮会话由校验脚本按宿主的管道协议驱动，不经过桌面窗口。
5. SBOM 不列出打包进 `engine.mjs` 等文件的 JavaScript 依赖，只有这些文件本身的摘要。
6. Office、视频与 `cua-driver` 连接器没有随包，`office-mcp/tools.json` 为空表，也没有随带技能和出厂命令层。CLI 安装器与崩溃诊断不在本批。

## 留给后续

- **Canary 渠道**：派单写了 Dev / Canary / Beta / Stable 四个渠道，冻结契约 `BuildChannel` 只有 `Dev`、`Beta`、`Prod`。用例覆盖契约里的全部渠道，新增渠道要先改契约。
- **账本备份没有自动触发**：宿主入口 `DesktopHost::back_up_ledger` 已可调用，T22 在一轮对话进行中用它备份并核对了副本。界面上没有按钮，应用也不会自己调用。何时备份、保留几份需要另行决定。
