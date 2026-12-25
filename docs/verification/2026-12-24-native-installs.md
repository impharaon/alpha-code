---
id: VERIFY-2026-12-24-native-installs
title: "批准安装之后，用户手里有没有能用的程序"
kind: verification
scope: native
status: active
summary: "用真实的 brew 与 npm 从对话走到卡片、宿主、进程和下一条命令，按用户得到的结果逐条核对装在哪里、能不能用、问几次、停下和失败后怎样，并列出 35 条「有批准、无外部计划」记录的去向。"
owners: [owner]
last_reviewed: 2026-12-24
---

# 批准安装之后，用户手里有没有能用的程序

日期 2026-12-24，Refs impharaon/alpha-work#366。判据是 alpha-work `docs/specs/codepuppy-native-upgrade/execution-permissions.md`「软件安装的两项验收」和 `docs/specs/child-process-write-fence/spec.md` BR-07 至 BR-11，不以正式版的做法为准。

本篇覆盖 brew 与 npm。pnpm、yarn、bun、pip、pipx、uv、cargo、go、gem、port、mas、版本管理器和扩展声明的附加安装标为待证，由下一次返回补上。

## 怎样测的

- 用例 `codepuppy-desktop/tests/scenarios/real_installs.rs`，被测的是打包后的引擎。每条命令由对话发出，经卡片、宿主和围栏执行，再由下一条命令、新对话、应用内终端和用户自己的登录 shell 各调用一次。
- 每条用例有自己的主目录（`HOME`、`CFFIXED_USER_HOME`），放在 `/Users/Shared` 下。临时目录围栏本来就放行，放在那里会掩盖拒绝。
- 应用以系统图标启动时的环境启动：`PATH` 只有系统目录，用户的设置只在 `.zprofile`、`.npmrc` 和 `brew.env` 里。
- brew 是 `/opt/homebrew` 的只读副本，放在自己的前缀里，配方在本机 tap。npm 是真实的 npm，包来自本机的注册表（`tests/support/registry.mjs`）。不联网，不花钱。
- 每轮前后比对 `/opt/homebrew`、`/usr/local`、用户的全局 npm、pnpm 和 `~/.local/bin`，没有变化。

没有设 `CODEPUPPY_CANDIDATE_APP` 时这些用例不运行，只打印一行说明。

## 发现与处置

「正式版」一列依据同一份源码：引擎侧两端共用，主进程侧的规则由正式版函数产出的样本锁定（`free-writes.v1.json`、`package-commands.json`）。旧端自身没有改动，也没有实机运行。

| # | 用户应得到的结果 | 依据 | 正式版 | 原生端改动前 | 谁错了 | 处置 | 用例 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 1 | 自定义 npm 前缀时，批准一次就装好 | 两项验收第 4 点 | 先失败，再弹目录卡，再重跑 | 同左 | 两端 | 弹卡前先问 npm 目录，卡片写明，批准只为这条命令放开它 | `what_npm_installs_…` |
| 2 | Homebrew 的 Node 也一样 | 同上 | 目录卡批准后在 `bin` 再失败一次 | 同左 | 两端 | 一次放开 npm 要写的三处：`lib/node_modules`、`bin`、`share/man` | `a_program_from_homebrew_…` |
| 3 | 带手册页的包能装上 | BR-09 | `share/man` 不在清单，nvm 下也失败 | 同左 | 两端 | 同上 | `cp-manual` 一步 |
| 4 | 装到用户自己终端会装的地方 | 第 1、3 点 | 丢掉用户设的 `NPM_CONFIG_PREFIX`，装到别处 | 同左 | 两端 | 用户设的前缀和注册表带进对话，含账号密码的地址不带 | `npm_installs_where_the_variables_…` |
| 5 | brew 从用户选的镜像取包 | 第 1 点 | 丢掉 `HOMEBREW_BOTTLE_DOMAIN` 等 | 同左 | 两端 | 同上 | `brew config` 一步 |
| 6 | 自己无权写的目录，不请用户批准 | 第 3 点 | 弹卡，批准后说「现在可写了」，再试仍失败 | 同左 | 两端 | 卡片写明账号不能写入那里，失败原因照实告诉模型，不再弹目录卡 | `nobody_is_asked_to_open_…` |
| 7 | 「始终允许」对同一个安装一直有效 | U-51 | 换个写法或后面接着调用就再问 | 同左 | 两端 | 按安装认，不按字面认。另一个包仍然要问 | `cp-third`、`cp-fourth` 两步 |
| 8 | 批准过的安装失败了，再试不用再批 | 22:35 补充 B | 同一命令再问一次 | 同左 | 两端 | 批准保留到装成为止。成功、拒绝和用户停下后不保留 | `cp-other`、`cp-broken` 两步 |
| 9 | 知道装在哪里、能不能直接调用 | 第 3 点 | 只有安装器自己的输出 | 同左 | 两端 | 命令结束后核对目录，告诉模型程序名能否直接调用、要不要用完整路径、是否被同名程序挡住 | `a_program_that_does_not_answer_…` |
| 10 | 批准过但写法让宿主无法代执行时，知道怎么改 | 第 2 点 | brew 在围栏里报锁文件错误，没有原因 | 同左 | 两端 | 记为「留在沙盒内」，说明原因并请模型单独再跑，再跑不弹卡 | `cp-fifth` 一步 |
| 11 | 用户点拒绝，这一轮就停 | `docs/specs/unattended-run-permissions/design.md` P-12 | 引擎自己弹的卡是第一次拒绝时，助手继续做，读到的原因是空的 | 同左 | 两端 | 引擎自己的工具被拒也按用户叫停处理，历史里写「The user declined this tool call」 | `cp-sixth` 一步，`register-policy.test.ts` |

第 11 条是 2026-11-26 加遮蔽层（alpha-code#1758）时带进来的，两端共用这段代码。此前正式版打包实测，拒绝后 50 毫秒内就停（`2026-11-12-1669-packaged-regression`）。`secret-mask.ts` 只从扩展自己弹的卡认得「拒绝」这个类，别处来的被当成普通失败。候选旅程里有一步按错误的表现写着「拒绝后助手接着答」，与同一旅程里目录卡那一步的说法相反，已改正。

改动前的红证据是同一批用例在 `cec32b190d` 上的运行：五条全红，npm 四条都是先报 `EPERM` 再弹第二张卡，brew 一条的卡片没有目录。第 3、5、7、8、10 条在用例里排在这第一处失败之后，改动前的结果来自当时的逐步记录。第 11 条在 `register-policy.test.ts` 先红后绿。

## 装完以后

| 场景 | 结果 |
| --- | --- |
| 同一对话的下一条命令、新对话、应用内终端、用户自己的终端 | brew 与 npm 都能按名字调用。目录在安装前不存在时也一样 |
| 目录不在用户 `PATH` | 对话里照样能调用，并请模型告诉用户完整路径 |
| 项目内 `npm install` 接 `npx` | 安装本身不弹卡，在沙盒内完成。这条分支上项目自己的文件夹还会先问一次，那是 4-01，由 WORK 修 |
| 一次性 `npx -y` | 不弹卡，在沙盒内完成 |
| `brew upgrade`、`brew uninstall` | 与现行范围一致，不弹卡 |
| 装的过程中点停止 | 它启动的进程全部结束，下一次安装不受影响 |
| 包名不存在、包自己的脚本失败 | brew 与 npm 都让用户和模型读到安装器自己的原因，再试不用重启。brew 的包名不存在只在改动前的逐步记录里测过 |
| 断网 | npm 说明连不上，恢复后同一命令不再弹卡就装好。brew 的配方在本机，断网没有测 |

只为安装放开的目录，别的命令写不进去（`touch` 一步）。

## 35 条「有批准、无外部计划」的记录

记录在 `crates/codepuppy-platform/testdata/package-commands.json`。批准只说明用户看过这条命令，没有外部计划说明宿主不代执行，命令留在沙盒内。

| 去向 | 条数 | 记录 | 对用户 |
| --- | --- | --- | --- |
| 既有保护：命令给了 brew 允许清单以外的变量，可能让它加载别处的代码或换掉程序 | 14 | `RUBYOPT`（前缀、`env`、`export` 三种）、`DYLD_INSERT_LIBRARIES`、`LD_PRELOAD`、`HOMEBREW_RUBY_PATH`、`HOMEBREW_LIBRARY`、`HOMEBREW_CURL_PATH`、`SUDO_ASKPASS`、`NODE_OPTIONS`、`PYTHONPATH`、`PATH`（两种）、`(export FOO=1; …)` | 保持不代执行。brew 装不成时现在说明原因，去掉变量再跑即可（第 10 条） |
| 未支持的组合：brew 在 `if`、`for`、`$(…)` 里，或前面有 `exec`、`/usr/bin/time`、`nohup`、`sudo` | 7 | 第 12 至 18 条 | 真实缺陷是没有原因，已修（第 10 条）。不扩大代执行的范围 |
| 未支持的组合：pipx 前面有变量、`sudo`、`env`、`command`、`exec`、`time`，或在 `$(…)`、`if` 里 | 10 | 第 22 至 29、31、32 条 | 待证 |
| 正常留在沙盒：`export PIP_INDEX_URL=…; pip install --user` | 1 | 第 30 条 | pip 本来就在沙盒内装，能否用上待证 |
| 既有保护：给附加安装换了来源，或包在 `$(…)` 里 | 3 | 第 33 至 35 条 | 待证 |

「留在沙盒内」与「被拒绝」现在是两种记录：前者命令照常运行，结果里写明 `brew stayed in the sandbox` 和下一步。后者不运行，历史里写 `The user declined this tool call`，策略拒绝则写规则自己的原因。

## 没有苹果开发者工具的 Mac

只读代码，没有启动任何会弹系统对话框的程序，本机也装着开发者工具，所以结论待证。

`/usr/bin` 下的 `python3`、`pip3`、`git`、`cc`、`make` 在这种机器上是同一个占位程序，一运行就请系统弹出安装开发者工具的对话框。

| 安装器 | 会用哪一个 | 用户读到什么 |
| --- | --- | --- |
| pipx | 自己所在的 Python，不会碰占位程序 | 不受影响 |
| uv | 没有自己装的 Python 时会逐个试 `PATH` 上的，程序里没有对占位程序的识别 | 对话框弹出，uv 可能改用自己下载的 Python，原因没有说 |
| pip | `/usr/bin/pip3` 本身就是占位程序 | 只有占位程序自己的英文提示 |
| brew | 先用 `xcode-select -print-path` 判断，不碰占位的 `git` | brew 自己说明 |

处置随 pip、uv 一起做：弹卡前不启动占位程序，用 `xcode-select -p` 判断，结果里写明缺的是苹果开发者工具以及怎样安装。

## 需要裁决或更新的事

下面几项没有改动。

1. **BR-09 的「固定清单」一句与新决定不一致。** 清单仍有效，但不再是上限，规格需要跟上。
2. **「运行命令」设为启用时没有卡片**，所以没有写明目录，也不预先放开。自定义前缀的第一次安装仍会失败一次再弹目录卡。可以改为把「启用」视为对该安装目录的同意。
3. **应用内终端里直接输入 `brew install` 会失败**，报锁文件错误。终端在围栏里，也没有卡片。可以给终端同一条代执行的路，这是新能力。
4. **`npm uninstall -g` 与 `npm update -g`** 在自定义前缀下仍按目录询问，与今天相同。
5. **`/opt/homebrew/bin` 在常用目录清单里**，沙盒内的命令可以往里写。brew 自己的程序、`Cellar` 和 `opt` 受保护。
6. **候选检查还不跑这些用例。** 需要在 `scripts/native-package/verify-t22-t25.ts` 里带上 `CODEPUPPY_CANDIDATE_APP` 调用 `real_installs`。
