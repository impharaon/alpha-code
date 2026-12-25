---
id: VERIFY-2026-12-24-native-installs
title: "批准安装之后，用户手里有没有能用的程序"
kind: verification
scope: native
status: active
summary: "用真实的包管理器从对话走到卡片、宿主、进程和下一条命令，按用户得到的结果逐条核对装在哪里、能不能用、问几次、批准管到哪里、停下和失败后怎样，并列出 35 条「有批准、无外部计划」记录的去向。"
owners: [owner]
last_reviewed: 2026-12-25
---

# 批准安装之后，用户手里有没有能用的程序

日期 2026-12-24 至 25，Refs impharaon/alpha-work#366。判据是 alpha-work `docs/specs/codepuppy-native-upgrade/execution-permissions.md`「权限生命周期」与「软件安装的两项验收」、同目录 `assets/permission-acceptance.json` 的场景编号，以及 `docs/specs/child-process-write-fence/spec.md` BR-07 至 BR-11。不以正式版的做法为准。

覆盖 brew、npm、pnpm、yarn、bun、pip、pipx、uv、cargo、go、gem，以及 nvm、fnm、volta、asdf、mise 管理的 Node 和 pyenv 管理的 Python。port 和 mas 本机没有，标为待证。扩展声明的附加安装由应用自带的 `npx`、`uvx` 执行，已是安装器表里的一行，用真实扩展走一遍仍待证。

## 怎样测的

- 用例 `codepuppy-desktop/tests/scenarios/real_installs.rs`，被测的是打包后的引擎。每条命令由对话发出，经卡片、宿主和围栏执行，再由下一条命令、新对话、应用内终端和用户自己的登录 shell 各调用一次。
- 每条用例有自己的主目录（`HOME`、`CFFIXED_USER_HOME`），放在 `/Users/Shared` 下。临时目录围栏本来就放行，放在那里会掩盖拒绝。
- 应用以系统图标启动时的环境启动：`PATH` 只有系统目录，用户的设置只在 `.zprofile`、`.npmrc` 和 `brew.env` 里。
- 包管理器都是本机真实程序的副本，放在用例自己的目录里。brew 的配方在本机 tap，npm、pnpm、yarn、bun 的包来自本机的注册表（`tests/support/registry.mjs`），pip、uv、pipx、cargo、go、gem 从用例写出的源码安装。不联网，不花钱。
- 应用与安装器只得到用例写给它们的环境变量，运行用例的人自己的变量不带进去。应用启动之前先核对环境变量、用户登录 shell 看到的变量与包管理器、以及各包管理器的配置文件，有一处指向用例目录以外的主目录、`/opt/homebrew` 或 `/usr/local` 就停下，什么都不启动；卡片上出现这样的目录时也停下，不点批准。
- 每轮前后比对本机的全局安装目录和主目录里各工具的目录，并查找 `/opt/homebrew` 与 `/usr/local` 下新写的文件。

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
| 8 | 批准过的安装失败了，再试不用再批 | 22:35 补充 B | 同一命令再问一次 | 同左 | 两端 | 批准保留到装成为止。成功、拒绝和用户停下后不保留（停下一项起初没有做到，见第 25 条） | `cp-other`、`cp-broken` 两步 |
| 9 | 知道装在哪里、能不能直接调用 | 第 3 点 | 只有安装器自己的输出 | 同左 | 两端 | 命令结束后核对目录，告诉模型程序名能否直接调用、要不要用完整路径、是否被同名程序挡住 | `a_program_that_does_not_answer_…` |
| 10 | 批准过但写法让宿主无法代执行时，知道怎么改 | 第 2 点 | brew 在围栏里报锁文件错误，没有原因 | 同左 | 两端 | 记为「留在沙盒内」，说明原因并请模型单独再跑，再跑不弹卡 | `cp-fifth` 一步 |
| 11 | 用户点拒绝，这一轮就停 | `docs/specs/unattended-run-permissions/design.md` P-12 | 引擎自己弹的卡是第一次拒绝时，助手继续做，读到的原因是空的 | 同左 | 两端 | 引擎自己的工具被拒也按用户叫停处理，历史里写「The user declined this tool call」 | `cp-sixth` 一步，`register-policy.test.ts` |

下面几行是其余安装器和生命周期。

| # | 用户应得到的结果 | 依据 | 正式版 | 原生端改动前 | 谁错了 | 处置 | 用例 |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 12 | 每个安装器都装到用户告诉它的地方，一次批准就装好 | 两项验收第 1、4 点 | 清单以外的目录先失败、再弹目录卡、再重跑 | 同左 | 两端 | 每个安装器在同一张表里一行：问它自己，或读它的变量和文件，写在卡上 | `every_manager_installs_where_its_user_told_it` |
| 13 | 应用的私有缓存不改变程序装到哪里 | 第 3 点 | 用户设的 `CARGO_HOME`、`PNPM_HOME`、`BUN_INSTALL`、yarn 全局目录被应用的值顶替 | 同左 | 两端 | 用户设了就用用户的，应用只给缓存 | 同上 |
| 14 | 更新和卸载时，先问目录再运行 | 本文裁决 4 | 失败一次后才弹目录卡，前半段会跑两遍 | 同左 | 两端 | 命令运行之前弹同一张目录卡，次数不变 | `the_folder_of_what_is_updated_or_removed_…` |
| 15 | 「运行命令」设为启用时，装到自己设定的目录不弹卡 | U-56、BR-09 | 第一次失败后弹目录卡 | 同左 | 两端 | 由用户自己的设置决定的目录按已同意处理。命令参数、命令里的变量或项目文件指定的目录，运行前弹目录卡。受保护的位置不放开 | `a_user_who_switched_commands_on_…` |
| 16 | fnm、asdf、mise、nvm、volta 的用户能直接用对话里的 `npm` 和装好的程序 | 第 2 点 | fnm 的 shell 里找不到 `npm`；asdf 换了目录时程序装上了却叫不出名字 | 同左 | 两端 | fnm 每次开 shell 要写的 `~/.local/state/fnm_multishells` 可写；asdf、pyenv 的 `shims` 与安装目录一起放开 | 各版本管理器的十条用例 |
| 17 | 命令前写了镜像变量时照样认得是安装 | 第 4 点 | 不认得，先失败再弹目录卡 | 同左 | 两端 | `npm_config_registry=… pnpm add -g x` 与不带变量的同样处理 | `destinations.rs` 单元用例 |
| 18 | 没装成的程序不说成装好了 | 第 3 点 | 不核对 | 把指向空处的链接当成装好的程序；同一结果说两遍 | 原生端 | 核对链接指向的文件，同一目录和程序只说一次 | `package_managers` 单元用例、pipx 两条 |
| 19 | 批准只管到那条命令，过后就结束 | BR-09，场景 `install`、`once`、`quit` | 安装卡只管这条命令 | 批准一次后目录永久记为已同意，重开应用、换账号仍然算数 | 原生端 | 「曾经放开过」只用来判断那里的程序可不可信，不再当作许可。许可只给这一次运行；「始终允许」按账号保存，并记下卡上写明的目录 | `what_the_user_allowed_ends_where_they_meant_it_to`，`installs.rs` 单元用例 |
| 20 | 失败后免问重试，只限同一对话、同一文件夹、同一命令 | 场景 `install`、`directory` | 没有这项保留 | `npm i -g ./x` 在另一个文件夹里也免问，那里的 `./x` 是另一个包 | 原生端 | 保留的批准记下文件夹 | `register-policy.test.ts`「an install that failed runs again…」 |
| 21 | 收回「始终允许」以后，下一次要问 | 场景 `revoke` | 规则收回后就问 | 靠规则运行而失败的安装被当成批准过，收回规则后仍免问 | 原生端 | 靠规则或「启用」运行的不留批准，由规则自己回答 | 同上 |
| 22 | 装过的程序重开应用后还叫得出名字 | 第 2 点 | 不承诺 | 目录不在用户 `PATH` 时，结果里说「以后按名字能找到」，重开应用后找不到 | 原生端 | 这些目录保存下来，下一个引擎的命令也能找到 | `what_the_user_allowed_ends_…`「重开」一步 |
| 23 | 引擎中途没了，它启动的安装也结束 | 场景 `engineRestart` | 围栏外的结束，围栏内的继续跑 | 同左，而且为它放开的目录一直开着 | 两端 | 宿主记下每次安装的 shell，引擎断开时连同它启动的全部进程一起结束。已经结束的命令留在后台的程序不动 | `an_installation_runs_once_…`，`an_installation_in_the_fence_ends_with_its_engine` |
| 24 | 安装被打断以后，先看装上没有，再决定要不要重跑 | 22:35 补充 B，场景 `cancel`、`engineRestart` | 只写「Tool execution interrupted」 | 同左 | 两端 | 告诉模型不知道装到哪一步，先查看，缺了才再装，看到之前不要说装好了。用户停下的当场就说，随引擎一起没了的由下一个引擎在请求里补上。拒绝过的和不是安装的命令不加这句 | `register-policy.test.ts`「an install that was cut off…」，两条「停止」步骤 |
| 25 | 用户停下的安装，再装要重新批准 | 场景 `cancel` | 没有保留，每次都问 | 停下被当成失败，批准保留，同一命令不弹卡就又跑起来 | 原生端（本任务前一次提交带进来的，当时的文档写反了） | 停下就收回批准，前面失败时留下的也一起收回 | `register-policy.test.ts`「an install that failed runs again…」，两条「停止」步骤 |
| 26 | 转到后台的长安装，结束时同样说明装在哪里、能不能用，失败了再试不用再批 | 22:35 补充 B | 只有安装器自己的输出，再试要再批 | 同左。超过时限的命令会自动转到后台，大的 `brew install` 都走这里 | 两端 | 结果回到对话时才算这次安装结束，说明和保留批准的规则与前台相同 | `register-policy.test.ts` 同一条用例的后台步骤，`what_npm_installs_…` 的 `cp-seventh` 一步 |
| 27 | 用户的账号本来就写不进的地方（如 `/usr/share`）不弹卡，但要说明原因 | 5 失败时读到真实原因 | 弹目录卡，批准后仍写不进 | 不弹卡，只写「系统拒绝了这次写入」，没有说是账号没有权限 | 两端 | 宿主对这种地方单独作答，模型和改文件工具的卡片都读到「这个账号在这台电脑上没有权限写那里，应用里批准也打不开」，并建议换一个自己的目录 | `register-policy.test.ts`「a folder the system keeps from this user…」，`production_composition_g6` 的 `a_starting_engine_is_answered_…`，`nobody_is_asked_to_open_a_folder_they_may_not_write` |
| 28 | 用户自己的文件放在别人的目录里（如管理员目录下的一份配置），仍然可以批准写入 | 「没有少掉能力」 | 弹卡，批准后能写 | 不弹卡，写不进 | 原生端（本任务 `57c58ca016` 带进来的） | 文件或目录有一个写得进就照旧问 | `wave1_engine_security` 的 `a_running_engine_learns_…`，`of-others/theirs.conf` 一行 |
| 29 | pyenv 里（conda 同理，待证）直接 `pip install x`，程序装进这个 Python 自己的目录，装完叫得出名字 | 第 1、2 点 | 不问，装到 `~/.local`，对话和用户的终端都叫不出名字，pyenv 下还以失败结束 | 同左 | 两端 | 运行前问这个 Python 自己的目录：平时弹一张目录卡，「请求审批」档写在命令自己的卡上，都只有一张，批准就放开。项目里的虚拟环境不问。系统自带的 Python 用户改不了，pip 仍装到家目录，装完说明这个目录不在 `PATH` 上（目录的判断有单元用例，用系统 Python 实装一遍待证） | `pip_installs_into_the_python_of_pyenv_it_runs_with`，`codepuppy-platform` 的 `pip_installs_into_the_python_it_runs_with` |

第 19 至 26 条和第 29 条先红后绿，红的是同一条用例：

- 第 19 条在 `d792bbe304` 的宿主代码上：批准装一次 `cp-tiny` 之后，`npm uninstall -g` 不问就删掉了。
- 第 29 条改动前用真实的 pyenv 和 pip 跑：一张卡都没有，`cp-wheel` 装进 `~/.local/bin`，命令以 `pyenv: cannot rehash` 失败。
- 第 20、21 条在改动前的策略代码上六问错三问，第 25 条四问错两问，第 26 条少了说明。
- 第 22 条用改动前的引擎包：重开应用后 `zsh: command not found: cp-other`。
- 第 23 条：引擎被强行结束后等了 120 秒，`npm i -g` 仍在运行。
- 第 24 条去掉接入的那一行，模型只读到「Tool execution interrupted: shell」。

4-02（场景 `directory`）在 `f15c9175ca` 之前的宿主代码上也是红的：`mkdir ~/newfolder` 的卡片写的是整个主目录 `home/*`，批准后还是写不进去。

第 11 条是 2026-11-26 加遮蔽层（alpha-code#1758）时带进来的，两端共用这段代码。此前正式版打包实测，拒绝后 50 毫秒内就停（`2026-11-12-1669-packaged-regression`）。`secret-mask.ts` 只从扩展自己弹的卡认得「拒绝」这个类，别处来的被当成普通失败。候选旅程里有一步按错误的表现写着「拒绝后助手接着答」，与同一旅程里目录卡那一步的说法相反，已改正。

改动前的红证据是同一批用例在 `cec32b190d` 上的运行：五条全红，npm 四条都是先报 `EPERM` 再弹第二张卡，brew 一条的卡片没有目录。第 3、5、7、8、10 条在用例里排在这第一处失败之后，改动前的结果来自当时的逐步记录。第 11 条在 `register-policy.test.ts` 先红后绿。

## 装完以后

| 场景 | 结果 |
| --- | --- |
| 同一对话的下一条命令、新对话、应用内终端、用户自己的终端 | brew 与 npm 都能按名字调用。目录在安装前不存在时也一样 |
| 目录不在用户 `PATH` | 对话里照样能调用，并请模型告诉用户完整路径 |
| 项目内 `npm install` 接 `npx` | 安装本身不弹卡，在沙盒内完成。用户打开的项目直接可写，写相对路径和完整路径都是 0 次询问（4-01） |
| 一次性 `npx -y` | 不弹卡，在沙盒内完成 |
| `brew upgrade`、`brew uninstall` | 与现行范围一致，不弹卡 |
| 装的过程中点停止 | 它启动的进程全部结束，下一次安装不受影响 |
| 包名不存在、包自己的脚本失败 | brew 与 npm 都让用户和模型读到安装器自己的原因，再试不用重启。brew 的包名不存在只在改动前的逐步记录里测过 |
| 断网 | npm 和 brew 都说明连不上，恢复后同一命令不再弹卡就装好 |
| 卸载 | 默认目录不弹卡。用户自己设定的目录按目录弹一次卡，运行前问 |
| 系统的 gem 目录 | 卡片写明账号不能写入，失败原因照实 |
| mise | 装好的程序要先 `mise reshim` 才叫得出名字，在用户自己的终端里也一样，这是 mise 自己的行为 |

只为安装放开的目录，别的命令写不进去（`touch` 一步）。

## 批准的生命周期

规则在 `codepuppy-permissions` 的 `installs.rs` 和 `write_locations.rs`，记录由 `codepuppy-storage` 的 `WriteLocationsStore` 一处写，策略端在 `packages/ext/src/policy/install-approval.ts`。

| 场景编号 | 结果 |
| --- | --- |
| `install`、`once` | 卡上写明的目录只为这次调用放开一次。两个窗口先后回答同一张卡，先到的算数，晚到的「始终允许」不留规则，命令只运行一次 |
| `cancel` | 用户点停止，进程全部结束，批准不保留，再装要问 |
| `revoke` | 收回「始终允许」后，下一次要问，包括上次靠它运行而失败的安装 |
| `switchAccount` | 应用不退出换了账号，前一个账号没装成的安装和「始终允许」都不算数 |
| `directory` | 同一命令换了文件夹要重新问 |
| `quit` | 重开应用后，只有保存过的「始终允许」有效，而且只管它的命令和卡上写明的目录 |
| `engineRestart` | 引擎中途没了，它启动的安装进程全部结束，安装不自己重跑。模型读到「不知道装到哪一步，先查看」，再装要问 |
| `unattended` | 没有人时不弹卡，未批准的目录照旧写不进去 |

## 35 条「有批准、无外部计划」的记录

记录在 `crates/codepuppy-platform/testdata/package-commands.json`。批准只说明用户看过这条命令，没有外部计划说明宿主不代执行，命令留在沙盒内。

| 去向 | 条数 | 记录 | 对用户 |
| --- | --- | --- | --- |
| 既有保护：命令给了 brew 允许清单以外的变量，可能让它加载别处的代码或换掉程序 | 14 | `RUBYOPT`（前缀、`env`、`export` 三种）、`DYLD_INSERT_LIBRARIES`、`LD_PRELOAD`、`HOMEBREW_RUBY_PATH`、`HOMEBREW_LIBRARY`、`HOMEBREW_CURL_PATH`、`SUDO_ASKPASS`、`NODE_OPTIONS`、`PYTHONPATH`、`PATH`（两种）、`(export FOO=1; …)` | 保持不代执行。brew 装不成时现在说明原因，去掉变量再跑即可（第 10 条） |
| 未支持的组合：brew 在 `if`、`for`、`$(…)` 里，或前面有 `exec`、`/usr/bin/time`、`nohup`、`sudo` | 7 | 第 12 至 18 条 | 真实缺陷是没有原因，已修（第 10 条）。不扩大代执行的范围 |
| 未支持的组合：pipx 前面有变量、`sudo`、`env`、`command`、`exec`、`time`，或在 `$(…)`、`if` 里 | 10 | 第 22 至 29、31、32 条 | 宿主不代执行，在沙盒内按卡上写明的目录装成，一张卡。变量在前和 `if … fi` 两种写法实测可用（`what_pipx_installs_…`），其余八种同一条路，未逐条实测 |
| 正常留在沙盒：`export PIP_INDEX_URL=…; pip install --user` | 1 | 第 30 条 | pip 在沙盒内装，`pip3 install --user` 实测装好、能调用 |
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

弹卡前先用 `xcode-select -p` 判断，没有开发者工具时不启动 `/usr/bin` 下的 `python3` 和 `pip3`。卡片之后运行的命令由安装器自己决定用哪一个，和在用户自己的终端里相同。没有装开发者工具的 Mac 上的真实运行待证。

## 已经裁决的事

1. BR-09 已订正：固定清单继续有效，不再是上限。
2. 「运行命令」设为启用，视为同意装到用户自己设定的目录（第 15 条）。
3. 在应用内终端里直接 `brew install` 是新能力，不进 0.4.0。
4. `npm update -g` 与 `npm uninstall -g` 的询问次数不变，改为运行前问（第 14 条）。
5. `/opt/homebrew/bin` 仍在常用目录清单里，是否收紧由用户决定。

## 需要裁决或更新的事

下面几项没有改动。

1. **pip 前面换过环境时问不出目录。** 同一行里先 `source …/activate`、`export`、`conda activate` 或 `pyenv global` 再 `pip install`，运行前不知道是哪一个 Python，照旧不问，装到哪里只有 pip 自己的输出说明。`cd 目录 && pip install` 按那个目录问。
2. **port、mas 待证**，本机没有装。conda 同样没有装，第 29 条只在 pyenv 上测过。
3. **yarn 第一次联网多一张网络卡。** `registry.yarnpkg.com` 不在随应用发布的已知站点里，`registry.npmjs.org` 在。卡片可以记住，是否列入由 owner 决定。
4. **cargo 配置文件里的 `install.root` 没有读**，写在那里的目录仍是失败一次再弹目录卡。
5. **三种情况没有测，待证。** 用户的系统代理指向一个关掉的端口（宿主读的是本机网络设置，用例不改它）；应用自己在安装中途崩溃；没有装苹果开发者工具的 Mac。
6. **候选检查还不跑这些用例。** 已定由候选证据那条线接入，用 `CODEPUPPY_CANDIDATE_APP` 调用 `real_installs`。
