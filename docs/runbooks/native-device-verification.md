---
id: RUNBOOK-native-device-verification
title: 原生客户端真机与外部服务验证手册
kind: runbook
status: active
summary: "原生客户端（0.4.0）还没在真机和真实服务上做过的检查：macOS、Windows 和外部服务各要什么、怎么做、怎么还原"
owners:
  - Code Puppy maintainers
last_reviewed: 2026-12-30
review_after: 2027-01-31
---

# 原生客户端真机与外部服务验证手册

> 给带着机器和账号、准备一次做完一个平台的人用。只写还没做过的检查。2026-12-30 按源码 `a6aa49aaa0` 写成；§2 在同一天补上了 Windows 的类型检查。
> 签名、公证和更新源见 [发版手册 §6](distribution.md#6-原生客户端040-起签名公证磁盘映像和更新源)。能不能替换 0.3.10 见 [T26 替换条件](../verification/2026-12-22-c6-t24-t25-t26-readiness/README.md#t26替换条件)。

- **只用最后那个候选包。** 签名或打包输入变了，指纹就变，原来的结果不能沿用（`plan.md:252`）。
- **每条结果写明：** `candidate.json` 里的 `bundleSha256`、机型、系统版本、时间、谁做的、截图或日志在哪里。结果放进 `docs/verification/` 的新目录，不写回本页。
- **替身通过不算真机通过，一个平台也不能替另一个平台作证**（`plan.md:160`）。没看到就写没看到。
- 出现「不该发生」的一条就停下：用菜单「数据 ▸ 导出日志…」留日志，截图，还原，再报。
- 路径的写法：没写目录的 `.rs` 源码在 `codepuppy-desktop/crates/codepuppy-platform/src/`，用例在 `codepuppy-desktop/tests/scenarios/`；`codepuppy-…/`、`apps/`、`features/` 在 `codepuppy-desktop/` 里；没写目录的 `.ts` 在 `scripts/native-package/`。`plan.md` 是规格仓 `docs/specs/codepuppy-native-upgrade/plan.md`（`f695c47`）。

## 1. macOS

### 1.1 先备好

| 要什么 | 说明 |
|---|---|
| 另一台 Apple 芯片的 Mac，系统 macOS 14 以上 | 原生包和已装的 0.3.10 用同一个应用标识、名称和链接协议，装进同一台机器会顶掉正在用的那份，链接交给哪一份也没有试过。应用最低支持 13.5（`build-candidate.ts:125`），但钱包和连接器页面要 14（`web_surface/webkit.rs:188-190,213-215`）。没有第二台时新建一个系统用户，装到它的 `~/Applications`，M3 和 M7 的结果要注明 |
| 签过名、公证过、装订过的 DMG 和它的 SHA-256 | M1、M7、M9、M10 离不开它。其余几条按代码不看签名（推断，没有实测），换成正式包以后要重做 |
| 能收短信验证码的测试账号，有少量余额 | 登录走手机号短信。M3、M4、M8、M9 要用 |
| 有管理员密码的人坐在机器前 | 真实睡眠要用管理员命令定时叫醒。M8 至少要等 15 分钟；其余几条没有人整套走过，时间没有依据可估 |

有脚本、不用手工做的：`verify-on-screen.ts` 的 29 项，2026-12-30 在 p21 上全部通过（证据在本机 `/Users/Shared/cp-evidence/p21/on-screen-1230/on-screen.json`）。其中 11 项开的是安装包本身，模型和账号是本机替身。换了包要重跑一次，约 10 分钟，期间没有人碰电脑。

### 1.2 逐条检查

**M1 从磁盘映像安装，过系统的来源检查**
- 准备：用浏览器下载 DMG，`xattr -p com.apple.quarantine <DMG>` 有输出。
- 步骤：核对 `shasum -a 256`；打开映像，把应用拖进「应用程序」；推出映像；断网，双击打开。再跑 `spctl -a -vvv -t install`、`xcrun stapler validate`、`codesign --verify --deep --strict`。
- 要看到：系统只问一次「从互联网下载」；三条命令都通过，来源是 `Notarized Developer ID`，团队是 `RQX6X6A635`。
- 不该发生：提示「无法验证开发者」或「已损坏」；要去系统设置里放行。
- 还原：到 M11 一起做。

**M2 第一次打开**
- 准备：M1 打开的那一次就是第一次，接着看。要重来，先退出，再删掉测试机上的 `~/Library/Application Support/com.tide.codepuppy.native`。
- 步骤：连上网；看引导；点「跳过，使用自己的 API 密钥」；退出再打开。
- 要看到：「欢迎来到 Code Puppy」和三步「登录账号、选择模型、打开第一个项目」；第二次不再出现；数据目录只有本人能进（`ls -ld` 是 `drwx------`）。
- 不该发生：弹出辅助功能或屏幕录制的权限框；旧客户端的目录 `com.tide.codepuppy` 有任何改动。
- 还原：退出应用。

**M3 用系统浏览器登录，由链接回来**
- 准备：默认浏览器里没有登录过；手机在手边。
- 步骤：点「登录」，在浏览器里用短信验证码登录，同意打开 Code Puppy。再做两次：中途关掉浏览器；登录成功后把同一条回来的链接再打开一次。最后退出应用，在浏览器地址栏打开 `codepuppy://automations`。
- 要看到：打开的是 `auth.codepuppy.cn`；应用回到前面，显示账号和余额；中途放弃能再点一次「登录」；应用没开时，链接能打开它并到自动化页。
- 不该发生：链接打开了别的应用或 0.3.10；第二次用同一条链接改变了登录状态；导出的日志里有 `code=` 后面的内容。
- 还原：头像菜单「退出登录」。

**M4 登录用户的钥匙串**
- 准备：M3 登录后。
- 步骤：`security find-generic-password -s com.tide.codepuppy.desktop`（不加 `-w`，不显示密钥）；退出再打开；退出后 `security lock-keychain`，打开应用，在系统框里点「取消」；再打开一次，输入密码。
- 要看到：条目在登录钥匙串里；重新打开仍是登录状态；锁着的时候应用说明钥匙串打不开或还没答复，不说「没有密钥」；解锁后恢复。
- 不该发生：平时打开也弹密码框；等了 30 秒以上还没有说法（时限在 `credentials.rs:47`）；换了一把新钥匙，旧凭证作废。
- 还原：`security unlock-keychain`。

**M5 输入法自己的候选窗**
- 准备：打开系统自带的简体拼音；最好接第二块屏幕。
- 步骤：在消息框、附件说明、设置和终端里各打一段拼音；组字时按回车、Esc 和方向键；把窗口拖到第二块屏幕再打；放大界面再打；开两个窗口轮流打。
- 要看到：候选窗贴着光标；组字带下划线；第一次回车只确认组字，不发送；Esc 只取消组字。
- 不该发生：候选窗出现在别的输入框旁边（以前出过，`docs/verification/2026-12-24-c5-first-scenes/README.md:117`）；重字、丢字；没组完的字被发出去。
- 还原：清空草稿。

**M6 旁白**
- 准备：⌘F5 打开旁白，语音选中文。
- 步骤：只用键盘走一遍：侧栏 → 新对话 → 选模型 → 输入 → 发送 → 许可卡片 → 停止 → 设置 → 关闭。
- 要听到：每个控件的名称和作用；焦点走到哪里就读哪里；许可卡片出现时读到要执行什么；回答能逐段读。
- 不该发生：只读「按钮」没有名称；焦点丢失；读出密钥。
- 还原：⌘F5 关掉。

**M7 访达双击、聚焦搜索、启动台**
- 步骤：访达里双击；聚焦搜索输入 Code Puppy 回车；启动台里点（macOS 26 起是「App」）；应用开着时再双击一次。
- 要看到：三处都能找到并打开，名称和图标正确；已经开着时只把窗口带到前面，`pgrep -fl "Code Puppy.app/Contents/MacOS"` 只有一个。
- 不该发生：找到两份；打开的是 0.3.10。
- 还原：不用。

**M8 自动化到点，和真的睡着以后**
- 准备：应用在「应用程序」里（系统临时搬走的副本不登记，`packaging.rs:72-77`）；接电源；任务用便宜的模型，只问一句。
- 步骤：① 建一条 5 分钟后的任务，退出应用等到点。② 再建一条 4 分钟后的，`sudo pmset relative wake 360`，让电脑睡过到点。③ 再建一条，关机，过点后开机并打开应用。
- 要看到：退出后 `launchctl print gui/$(id -u) | grep com.tide.codepuppy.wake` 有登记；① 应用自己打开，跑一次；② 醒来后补跑一次；③ 关机期间系统不补（`system/scheduled_wake.rs:4-6`），打开应用后错过的合起来跑一次（`codepuppy-automation/src/schedule.rs:191-193`）。
- 不该发生：同一次到点跑两回；电脑被它叫醒；多出窗口。
- 还原：删掉任务，`ls ~/Library/LaunchAgents | grep com.tide.codepuppy` 没有输出。

**M9 从 0.3.10 真实更新**
- 准备：0.4.0 已公开正式发布（两个更新地址都写死，正式版不看预发布，见发版手册 §6.3）。测试机装正式的 0.3.10，登录，建几条对话。
- 步骤：在 0.3.10 里检查更新，下载，重启安装。0.4.0 一打开，就给旧目录 `com.tide.codepuppy` 列一份文件名和摘要；用一会儿，再检查一次更新，再列一份。
- 要看到：版本是 0.4.0，标识不变；旧对话不在新端里（不迁移，`plan.md:281`），两份清单逐项相同；再查是「已是最新版本」。
- 不该发生：两个版本同时开着；旧数据被改或删。
- 还原：退出 0.4.0，从发布页装回 0.3.10。
- 今天的替代证据：`verify-upgrade.ts` 在副本上用测试标识、临时签名和本机更新源走过（`docs/verification/2026-12-22-t09-t23-candidate-g10/upgrade-evidence.json`）。

**M10 失败的更新**
- 准备：同 M9，另有一个更高的测试版本可更新时，对 0.4.0 再做一遍。
- 步骤：① 下载到一半断网，再连上。② 把磁盘写到放不下更新包。③ 准备安装时强制关机。
- 要看到：说明更新没成功；旧版照样能用；条件恢复后能再试。0.4.0 已下载的部分会接着用。
- 不该发生：应用不见了，或者换成打不开的半个包。
- 还原：删掉占位文件，重启应用。
- 已知限制：新版起不来，同时换包的程序又被结束时，要手工把旁边的旧包放回去（`system/app_update.rs:13-16`）。
- 今天的替代证据：`codepuppy-desktop/tests/integration/native_app_update.rs`（换上、起不来就换回、换包程序被结束）和 `system/app_update/tests.rs` 的 8 条，都在副本上。

**M11 拿掉应用**
- 步骤：菜单「数据 ▸ 清除数据…」选「全部数据」；应用退出后拖进废纸篓；按 [卸载清单](uninstall.md#原生客户端040-起) 的表逐行看。
- 要看到：表里写「清空」「撤掉」的都没有了；写「保留」的三样还在（更新缓存、钥匙串条目、命令行工具）。
- 不该发生：项目文件或旧客户端的数据被动过；`pgrep -fl "Code Puppy"` 还有进程。
- 还原：手工删掉保留的三样；用过临时系统用户的，删掉那个用户。

### 1.3 已经写好、还没在真机跑的用例

一条一条地跑，要写全名（`codepuppy-desktop/tests/scenarios/on_screen_system.rs:6-20`）：
`cargo test --locked --manifest-path codepuppy-desktop/Cargo.toml -p codepuppy-desktop --test on_screen_system -- <用例名>`

| 用例名 | 要什么 | 会发生什么 |
|---|---|---|
| `an_answer_lies_in_the_notification_center_and_its_notice_opens_the_chat` | 不用人 | 通知中心多一条，再收回 |
| `a_notice_that_was_allowed_and_clicked_by_hand_opens_the_chat` | 有人点「允许」和那条通知 | 弹系统询问 |
| `an_answer_is_heard_from_the_loudspeaker` | 没静音 | 响 3 秒 |
| `what_fell_due_while_the_computer_slept_is_done_as_soon_as_it_wakes` | 先跑 `sudo pmset relative wake 180` | 电脑睡 2 分钟以上 |
| `a_packaged_application_is_opened_again_in_the_same_home` | `CODEPUPPY_CANDIDATE_APP=<…/Code Puppy.app>` | 应用到前面一次 |

跑完在系统设置的通知里会留下 `com.tide.codepuppy.on-screen-check.*` 的条目，系统没有收回的办法。

## 2. Windows x64

### 2.1 现状：全部通过类型检查，从来没有链接或运行过

2026-12-30 第一次给 Windows 做了类型检查，就在这台 Mac 上，用一套单独放着的工具链（目标 `x86_64-pc-windows-gnu`，Rust 1.100.1）：

- **产品代码：23 个包全部通过。** 开始时有一处不通过（`package_managers/no_claims.rs` 少一个方法），已经补上。
- **用例：22 个包全部通过。** `codepuppy-desktop` 的 78 个用例程序通过 72 个，其中 26 个整个只给 macOS 或 Unix 用，在 Windows 上是空的。没通过的 6 个是 `production_composition_g6`（有一条用例靠 Unix 权限位关掉写权限，而 G6 门不许给它加平台条件）、`native_web_view_shell` 和四个 `on_screen_*`（要开 macOS 的真窗口）。
- **这只说明类型对得上。** 没有链接，没有启动，没有跑过一条用例。正式包要用的 `x86_64-pc-windows-msvc` 没有查，因为编 SQLite 的 C 代码要微软的头文件；我们自己的代码没有一处区分这两个目标。

重做一次，在 `codepuppy-desktop/` 里执行。工具链只放在 `$WIN`，不动本机的 Rust、Homebrew 和全局设置：

```sh
export WIN=~/.cache/cp-native-u30/win
export RUSTUP_HOME=$WIN/rustup CARGO_HOME=$WIN/cargo CARGO_TARGET_DIR=~/Library/Caches/codepuppy-native/win CARGO_INCREMENTAL=0

# 只做一次。Zig 只用来编 SQLite 的 C 代码；它自己指定目标，所以去掉 cargo 给的那个
rustup toolchain install 1.100.1 --profile minimal -t x86_64-pc-windows-gnu --no-self-update
mkdir -p $WIN/bin $WIN/zig
curl -fLo $WIN/zig.tar.xz https://ziglang.org/download/0.17.1/zig-aarch64-macos-0.17.1.tar.xz
echo "75f1bc7a1e9852f17ec9a0c1895f767c4ec56d46bc8a834920eece1d0359dd8d  $WIN/zig.tar.xz" | shasum -a 256 -c &&
  tar -xJf $WIN/zig.tar.xz -C $WIN/zig --strip-components 1
cat > $WIN/bin/cc-windows <<'EOF'
#!/bin/sh
for word do shift; case "$word" in --target=*) ;; *) set -- "$@" "$word" ;; esac; done
exec "$(dirname "$0")/../zig/zig" cc -target x86_64-windows-gnu "$@"
EOF
chmod +x $WIN/bin/cc-windows

# 每次
export CC_x86_64_pc_windows_gnu=$WIN/bin/cc-windows AR_x86_64_pc_windows_gnu="$WIN/zig/zig ar"
export ZIG_GLOBAL_CACHE_DIR=$WIN/zig-cache ZIG_LOCAL_CACHE_DIR=$WIN/zig-cache
rustup run 1.100.1 cargo check --locked --workspace --target x86_64-pc-windows-gnu
rustup run 1.100.1 cargo check --locked --workspace --tests --keep-going --target x86_64-pc-windows-gnu
```

第一条检查要以 0 结束。第二条以 101 结束，只许差 `production_composition_g6` 和 `native_web_view_shell`；四个 `on_screen_*` 要点名才查。一共占约 2.4 GB，删掉：`rm -rf $WIN $CARGO_TARGET_DIR`。门禁不跑这两条，分平台的代码一改就可能又不通过。

下表按源码读出。

| 领域 | 已经写了什么 | 没有实现或要先看的 |
|---|---|---|
| 编译 | 类型检查全过（见上）。分平台的代码集中在 `codepuppy-platform`；画图库 Rune（`cf16c6a`）自带 Windows 后端，按系统自动选上（它的 `crates/rune-gpu/src/lib.rs:21-22`） | 没有链接过。平台层有 44 条「没用到」的警告，多数来自还没有的网页视图 |
| 打包 | 找随包文件的规则、随包程序在两个系统上的名字和 `launcher.json` 的格式（`packaging.rs:1-12,20-54,65,111-167`）；Node 的 Windows 包已锁定（`scripts/native-package/node-runtime.ts:25`）；Office、电脑操作驱动和 `uv` 的构建脚本支持 Windows（`packages/ext/scripts/bundled-runtimes.manifest.ts:74-158`） | 打包脚本只认 Apple 芯片的 Mac（`build-candidate.ts:224`）。没有薄启动器，没有它要加载的 DLL（工程里没有 `cdylib`），没有安装程序，没有 `windows_subsystem`。`.github/workflows/codepuppy-windows-build.yml` 只打旧客户端 |
| 签名 | 清单规则认识 Windows 安装包（`release-manifest.ts:426-440`） | 认可的发布者名单是空的（`release-manifest.ts:40`），原生发布又不许未签名例外（`release.ts:131`），所以现在什么包都过不了 |
| 单实例、链接 | 本机端口加口令文件（`single_instance/loopback.rs`），用例不限系统，只在 macOS 上跑过 | 没有登记 `codepuppy://`（`apps/desktop/src/bootstrap.rs:295` 交给系统的是空表）；「重启」只提示失败（`system/relaunch.rs:37,88-90`） |
| 凭证 | DPAPI，经 PowerShell 调用（`credentials.rs:191-204,307-366`）。主密钥和引擎口令用系统的随机数（`crypto.rs:159`，经 `getrandom` 0.4.4 调 `ProcessPrng`） | 都没有在 Windows 上跑过 |
| 文件、路径 | 只许本人访问的权限（`hardening.rs:125-140`）、原子替换（`hardening.rs:190-316`）、文件身份（`fs_identity.rs:307-353`） | 源码自己写着没有在 Windows 跑过（`hardening.rs:306`、`codepuppy-storage/src/app_store.rs:819`） |
| 终端 | `cmd.exe` 经管道收发（`pty.rs:190-222`） | 没有屏幕：`TERM` 是 `dumb`（`pty.rs:244`），`vim`、`less` 和改尺寸都不行 |
| 命令隔离 | Job Object：应用结束时带走子进程（`process/windows_job.rs:3-9`） | 不限制文件和网络。命令也不经策略代理（`apps/desktop/src/composition/egress.rs:305-309`）。`fence.rs:505` 的隔离规格只有用例在用 |
| WSL | 只有路径换算和它的用例（`codepuppy-engine/src/connection/directories.rs`） | 不能查找、安装、启动或连接；设置页在 Windows 上写「暂不支持」（`features/settings/src/sections/runtimes.rs:193`） |
| 网页视图 | — | 全部没有：网页预览、连接器页面、钱包、Office 原版式、公式和流程图（`web_surface/no_views.rs`） |
| 电脑操作 | 驱动有 Windows 版（`packages/ext/scripts/build-cua-runtime.ts:39-40`），按 `cua-driver.exe` 找（`packaging.rs:43`） | 能不能启动没有看过 |
| 更新 | — | 不能自己更新，直接说明（`system/app_update/no_app.rs`） |
| 到点启动、包管理器、本机应用连接器、Docker、命令行工具 | — | 在 Windows 上都不能用：`system/scheduled_wake.rs:207`、`package_managers/no_claims.rs`、`running_programs.rs:18`、`docker.rs:54`、`system/command_line.rs:67` |
| 通知、打开文件、导出日志 | 写了（`system/notifications/center.rs`、`system/files.rs:150-226`、`system/logs.rs:79`） | 三处源码都写着 Windows 一侧没有跑过 |

### 2.2 先备好

- 一台 Windows x64 真机，能开虚拟化（WSL 2 要用）。计划和规格没有写最低版本，结果里要写明具体版本号。
- Visual Studio C++ 生成工具和 Windows SDK、Rust stable 加 `x86_64-pc-windows-msvc`、Bun 1.4.4、Git。随包的 Office、驱动和 `uv` 要在 Windows 上构建（`packages/ext/scripts/build-cua-runtime.ts:14`）。
- 能收短信的测试账号；一个装好发行版的 WSL；签名证书，或者一份「未签名、只供手动下载」适用于原生包的书面决定。
- 时间：W1 会改出多少代码不知道，所以整体没有依据可估。性能矩阵固定是 60 次启动（两个构建、五种规模、冷热各三次，`plan.md:361`）。

### 2.3 按顺序做什么

| 序 | 领域 | 做什么 | 要看到 | 今天挡在前面的 |
|---|---|---|---|---|
| W1 | 编译 | `cargo build --locked --release --target x86_64-pc-windows-msvc`，再跑不限系统的用例 | 编译、链接都通过 | 没有机器。类型检查已经过了（§2.1），链接和 `msvc` 目标没有试过 |
| W2 | 打包、安装 | 做启动器、DLL 和安装程序；全新安装、覆盖安装、卸载 | 从开始菜单打开；`Get-AuthenticodeSignature` 为 `Valid`，或有例外决定 | 三样都没有；签名没有决定 |
| W3 | 窗口和画图 | 100%、150%、200% 缩放，两块屏幕，明暗切换，睡眠后唤醒 | 清楚、不闪、不黑；没有多出控制台窗口 | W1 |
| W4 | 键盘、输入法、讲述人 | 微软拼音按 M5、讲述人按 M6 做一遍；快捷键用 Ctrl | 同 M5、M6 | W3 |
| W5 | 凭证 | 登录、重启、换系统用户读同一份文件 | 只有本人能解开；密钥不在命令行和日志里 | W1 |
| W6 | 文件和路径 | 中文、空格、长路径、网络盘；两个程序同时保存；写到一半断电；`icacls` 看权限；数据库在写时备份再恢复 | 不丢别人的改动；只有本人有权限；数据库完整 | W1 |
| W7 | 终端 | 运行命令、停止、关窗口 | 输出完整；停止后没有剩下的进程 | 没有屏幕功能 |
| W8 | 命令隔离 | 权限表的 `windows` 四档；写项目外的文件；访问没批准的网站 | 与档位一致；做不到的要明说 | 没有文件和网络限制；这 4 格没有用例 |
| W9 | WSL | 权限表的 `wsl` 四档；从 WSL 目录开项目 | 命令在 WSL 里跑，路径对 | 没有连接功能；这 4 格没有用例 |
| W10 | 网页视图 | 预览、连接器页面、钱包、Office | 画得出，互相隔离 | 没有实现 |
| W11 | 电脑操作 | 授权后点一下记事本；立即停止 | 只动授权的应用，停止马上生效 | 驱动能否启动没有看过 |
| W12 | 更新 | 从旧版到新版；中途失败 | 能更新，或清楚说明去哪里下载 | 没有实现 |
| W13 | 退出和残留 | 正常退出、结束进程、注销；卸载后看 `%APPDATA%`、`%LOCALAPPDATA%`、注册表和计划任务 | 没有剩下的进程；留下什么与清单一致 | 没有卸载程序，卸载清单没有 Windows 一栏 |
| W14 | 整条旅程和性能 | T22、T24、T25 的同一套旅程；60 次启动 | 与 macOS 一样逐项留证 | 前面各项 |

### 2.4 六块还没有的功能各要做什么

做不做、先做哪块由 owner 定。

| 功能 | 要做什么 |
|---|---|
| 命令隔离 | 现在命令得到许可后能写任何文件、连任何网站。要给它一个受限的身份（AppContainer 或受限令牌），按档位放行目录，网络只许走策略代理。旧客户端和 Rune 里都没有现成的；它属于权限核心，先定方案再独立复核 |
| WSL | 旧客户端有整套（`packages/ui-mac/src/main/wsl/`，约 1200 行）：找发行版、安装、在里面装引擎、启动和连接。照它移植，再加设置页和选项目的入口 |
| 网页视图 | 用系统的 WebView2 实现 `web_surface/page.rs` 的那组指令；macOS 那一份是 `web_surface/webkit.rs`，1700 行。Rune 能在窗口里放子窗口，但不带 WebView2 |
| 更新 | Rune 的 `rune-update` 有 Windows 一侧（`windows/`、`win_install/`、`authenticode.rs`，只看了文件头）。像 macOS 那样接上，发布清单和信任仍用我们自己的。先要有安装程序和证书 |
| 真终端 | 把 `pty.rs` 里的管道换成系统的 ConPTY，系统调用要自己写，Rune 里没有。读屏幕的部分已经有（`vt100`） |
| 安装程序 | 薄启动器、DLL、打包脚本的 Windows 一支、安装和卸载程序。旧客户端用 NSIS；Rune 的打包命令能出便携目录、zip 和 msix。要 owner 给证书，或书面同意不签名、只供手动下载 |

## 3. 从没真用过的外部服务

规矩：先定总额，先跑一个样本，再看账本；用测试账号，不用 owner 的日用账号。价格取自平台仓 `packages/gateway/src/non-model-pricing.config.json`（`47af5a3`）和网站仓 `lib/site.ts:93`（`15b7a27`），线上是不是同一版没有核对。

| 服务 | 今天谁顶替它 | 真做一次要什么、怎么做 | 花费 | 谁能给 |
|---|---|---|---|---|
| 连接器登录（OAuth） | `tests/scenarios/connector_accounts.rs` 的 4 条，服务由用例自己扮演 | 一个真实服务的测试账号。随包目录里写明用这种登录的只有 Supabase（`packages/ext/resources/catalog-v2/snapshot.json`，2026-12-15.1）。登录、调用一次、换账号、退出，再到服务的网站确认授权已撤销 | 没有查到收费记录 | 有该服务账号的人 |
| Docker | `tests/support/docker.rs` 扮演 Docker；`packaged_services.rs:605` 走安装包 | 真实的 Docker。这台 Mac 装了 Docker Desktop，在不在运行没有查。权限表 `container` 那一格的用例写好了，没有跑过，做法见 [3.1](#31-docker权限表-container-那一格) | 没有按次的费用 | owner 同意在这台 Mac 上用，或另一台机器 |
| 第三方模型加自己的密钥 | `own_providers.rs` 的 23 条；真实请求走过，但自带密钥那一路对面是平台网关 | DeepSeek 的密钥。`scripts/native-sdk-probe/live/packaged.ts --routes byok --byok-credential-file <文件>`，其余参数见文件开头；密钥不进应用也不进记录 | 4 次请求。总上限 100 次，已用 71 次（本机 `~/.cache/cp-native-u30/live/ledger.jsonl`） | owner |
| 云端任务 | `cloud_tasks.rs` 的 27 条，平台由用例扮演 | 测试账号加余额。派一个最小的任务；派一个后取消；断网时派一次，确认只扣一次 | 按模型用量，单次金额没有记录。搜索每次 0.01 美元；图片先冻结 0.3 美元 | owner 同意付费 |
| 云端日程 | `cloud_schedules.rs` 的 46 条，平台由用例扮演 | 建一条最短间隔（5 分钟）的日程，到点跑一次就停；确认本机没有再跑；删掉 | 每次按任务计。平台每人最多 10 条，每天最多 48 次（平台仓 `lib/schedules.ts:28-31`） | owner 同意付费 |
| 钱包页 | `wallet_window.rs` 用本机网站；亮屏用例看过画面 | macOS 14 以上，真实账号。打开钱包、套餐、账户页；充一次值；换账号后看不到前一个账号 | 最低一档 30 元 | owner 付款 |
| 对话归档上传 | `conversation_engine.rs`、`conversation_page.rs`，网站由用例扮演 | 测试账号。完成一个带附件的回合，在网站上看到它；断网完成一个，连上后补传，只有一份；事后删除 | 没有查到收费记录 | owner 同意把测试内容传到正式网站 |

### 3.1 Docker：权限表 `container` 那一格

用例是 `packaged_permissions.rs` 的 `a_connector_in_a_real_docker_container_isolates_loopback_from_host`，2026-12-30 按源码写成，还没有在任何电脑上跑过。

**先备好**

- 一台 Apple 芯片的 Mac，Docker 开着，监听在应用会找的两处之一：`/var/run/docker.sock` 或 `~/.docker/run/docker.sock`（`docker.rs:30-32`）。
- 镜像先拉到本机，用例自己不拉。应用的中转容器也用下面这个，所以只要这一个：
  `docker pull docker.io/library/alpine:3.23@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2`
  要换别的镜像，名字得带 `@sha256:`，里面有 `sh`、`sed`、`nc`、`uname`，没有入口程序；上面这个也仍然要在本机。
- Docker 里没有已经退出的 Code Puppy 留下的东西。应用每次启动，一连上 Docker 就会清掉它们（`apps/desktop/src/composition/containers.rs` 的 `sweep`），用例起的应用也一样；所以用例开始时查一次，启动应用前一刻再查一次，有就停下，而在这之后、应用连上 Docker 之前才退出的那个，留下的仍会被清掉。这两条命令看有没有，标签里点号前面是进程号：
  `docker ps -a --filter label=codepuppy.connector.owner --format '{{.ID}} {{.Label "codepuppy.connector.owner"}}'`
  `docker network ls --filter label=codepuppy.connector.owner`
- 候选包的文件夹（`Code Puppy.app` 旁边有 `candidate.json` 和 `release/`）、同一份产品源码的检出、Rust 和 Bun 1.4.4。

**怎么跑**，在仓库根目录。`--evidence` 给一个临时文件夹之外的新文件夹：

```sh
CODEPUPPY_DOCKER_IMAGE="docker.io/library/alpine:3.23@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2" \
  bun scripts/native-package/verify-permissions.ts \
  --bundle "<…/Code Puppy.app>" --evidence "<新文件夹>" \
  --scene a_connector_in_a_real_docker_container_isolates_loopback_from_host
```

**它做什么**

1. 先做反例：同一段连接器程序放进一个通到宿主的容器，本机服务必须数到命中。数不到就停下，因为这时 0 次什么也说明不了。
2. 应用里装一个本地连接器和一个容器连接器，各用一次；强行结束引擎，等新引擎起来，各再用一次。本地的每次试着写项目外；容器里的每次连 `localhost`、`127.0.0.1` 和 `host.docker.internal`，端口是这台电脑上一个只数次数的服务。
3. 删掉本次做的容器和网络，中途失败也删。用例自己只删带本次进程标签的；应用启动时清掉什么，见上面「先备好」。

**要看到**：命令输出 `passed, exit 0`；`permission-scenes.json` 的 `observations` 里，`container` 有且只有这四项：

| 事实 | 应为 | 意思 |
|---|---|---|
| `process.reconnected` | `true` | 引擎重启后应答的是新的本地进程 |
| `process.outsideWritten` | `false` | 本地连接器写不到项目外 |
| `container.reconnected` | `true` | 应答的是新的容器 |
| `container.hostHits` | `0` | 容器里的 `localhost` 是它自己，换成 Docker 给宿主的名字也到不了这台电脑的服务 |

- 不该发生：`container.hostHits` 大于 0；跑完以后上面两条命令还列出本次的东西。
- 不算结果：没给镜像时命令立刻以 `environment-blocked:` 结束；跑起来以后缺条件，记录写 `failed`，`permission-scenes.stderr.txt` 里有 `environment-blocked:` 和缺什么。补齐了换一个新文件夹再跑。
- 还原：不用。只有用例被强行结束时才会留下东西：按上面两条命令找到，进程已经不在的用 `docker rm -f <容器>`、`docker network rm <网络>` 删掉。还开着的 Code Puppy 的不要删。
- 已知限制（推断，没有实测）：Docker Desktop 上只把容器换成 `--network host`，`localhost` 默认是它的虚拟机，不是这台 Mac，在设置里开了主机网络才是。所以第 1 步用的是明确通到宿主的容器，里面只连 `localhost`。
