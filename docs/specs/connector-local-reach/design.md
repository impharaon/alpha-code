---
id: DESIGN-connector-local-reach
title: 本机连接器连应用桥接与容器连接器 技术设计
summary: alpha-code#2000（0.3.6）——两类今天跑不起来的本机连接器：经随机端口、连接文件或本机套接字找应用的桥接（C4），与只发布容器镜像的连接器（C11）。内核 revision 7 新增 appEndpoints（按应用标识）与 container；C4 的授权 = 该应用（按 bundle identifier，排除 Code Puppy 自己的进程树）此刻开着的本机端点，启动与每次使用前各取一次原子快照核对；C11 不运行 docker 命令行，由 main 直接经 Docker Engine API 按钉住的安装计划建固定规格的容器、代理它的 stdio，出网经每次尝试一个的中继到既有策略代理；摘要经策略代理解析，安装计划保留钉住的包、提交时不再转换。
kind: tech-design
status: approved
spec: ""            # 没有独立规格：用户可见的只有安装卡片上的一行字，沿 U-52 已批的卡片形式；owner 按本设计顶部的一页说明审批（brief：owner 先审方案再实现）
spec_version: ""
issue: impharaon/alpha-code#2000
review:
  rounds: 1
  reviewed_sha: "0d2a9c97bc"
  verdict: "approved"   # 第 1 轮：Codex、Gemini 两份只读对抗审查均 BLOCK；按编排者裁决一次吸收（§10）。owner 2026-12-09 按 1f9cccf94b 批准（§1）
owners: [owner]
last_reviewed: 2026-12-09
---

# DESIGN-connector-local-reach｜本机连接器连应用桥接与容器连接器 技术设计

## 给 owner 的一页说明

**这次做什么。** 让 Code Puppy 能用两类现在用不了的连接器：

1. **连正在运行的应用，但应用每次换端口的。** 例：Blender 的 frugal-blender-mcp 插件每次启动换一个端口，把端口写进一个小文件。今天连接器找得到文件，却被拦着连不上。
2. **只以 Docker 容器发布的连接器。** 今天装得上，启动就失败。

**用户看到什么。** 只有安装卡片上多一行字，没有新步骤、新按钮、新设置。卡片本来就要弹，批准一次就行：

- 第 1 类：「它会连接本机正在运行的 Blender」。「Blender」是 Code Puppy 从你这台 Mac 上装好的那个应用里读出来的名字，连接器作者写不了这几个字。
- 第 2 类：「它会用 Docker 运行 docker.io/aliengiraffe/spotdb:0.1.0」。

**新放开的权限。** 只给这一个连接器，而且只在它按安装时的原样启动时才给。助手自己跑的命令照旧连不上：

1. **第 1 类：** 连接器能连卡片上那个应用此刻开着的端口和连接口。
   - 按应用的唯一标识认应用，不按名字认。
   - 由 Code Puppy 启动的程序一律不算，哪怕用的是应用里自带的程序（例如 Blender 里带的 Python）。这样助手自己开的端口，连接器连不到。
   - 每次启动、每次使用前都重新核对一次。应用重开换了端口，连接器自动重启，用户不用做什么。
2. **第 2 类：** Code Puppy 自己通过 Docker 的接口创建这个容器，用的是你批准时那一版，之后作者改了同名版本也不会换。
   - 容器读写不了你的文件，不能用特权模式，不对外开端口。
   - 容器连不到这台 Mac 上的其它程序，也连不到你家里或公司的局域网。
   - 容器上网和其它连接器一样，按本应用的联网规则走：自动档直接放行并记一笔，请求审批档弹卡片。
   - Code Puppy 不运行 docker 命令，不读你的 Docker 登录信息。
   - 镜像由 Docker 自己下载，和装软件一样，不经本应用的联网规则。

**跑不了的情形。** 要求挂你的文件夹、对外开端口或特权模式的容器连接器，这次跑不了。注册表里已知只有 1 个这样的（GitHub 官方连接器的容器版要开一个端口），它另有云端连接方式，照样能装。需要登录 Docker 才能下载的镜像也跑不了。

**缺东西时。**
- **应用没装：** 照 0.3.5 已有的做法用 brew 装（首次弹「装软件」卡）。
- **应用没开，或桥接没点开：** 连接器照常装好；助手按惯例只告诉你最后一步（例如「在 Blender 里点 Start bridge」）。你点完以后，助手下一次用它时就能连上。
- **没装 Docker，或装了没开：** 应用能分清这两种情况，提示分别是「需要先安装 Docker」「需要先打开 Docker」。要不要由应用替你做，见下面第 1 问。

**实测数字（2026-12-08，这台 Mac，Docker Desktop 4.64.0 / 引擎 29.2.1）。**
- 容器直接用 Docker 的默认网络时，能直接上网，也能连这台 Mac 上所有只对本机开放的服务。
- 把容器放进隔离网络、只留一个转发小容器通往本应用的联网代理后：4 个并发请求都经代理成功，每个都带着能认出是哪个连接器的标记；容器自己直连外网、直连这台 Mac 都失败。
- 只放隔离网络、不加转发小容器时，容器连不到本应用的代理，所以这个小容器省不掉。它用 Docker 官方的 alpine 镜像，约 8.7 MB。
- Code Puppy 直接经 Docker 接口创建容器、收发连接器的输入输出、按标记强制删除，都已在这台 Mac 上跑通。
- 经代理查镜像版本，拿到的结果与 Docker 自己下载时一致。
- 官方 MCP 注册表：读了前 20,000 条记录（没读完），只以本机容器方式发布的连接器只有 7 个，细看的两个都要填云服务的密钥。第 2 类今天会用到的人不多，主要价值在第 1 类。

**你定了的（2026-12-09）。**

- 本设计：选「批准，按方案实现（推荐）」，含上面两行卡片文字。
- 第 1 问：选「装了没开就替你打开，没装就换别的（推荐）」：
  - 装了没开：第一次用到容器连接器时，应用自己打开 Docker、等它就绪再连，你不用做什么；
  - 没装：这个候选标为「这台 Mac 跑不了」，助手换别的候选；应用不替你装 Docker。

以下是当时递给你的原题，留档：

1. **这台 Mac 没装 Docker 或没打开 Docker 时，要不要由应用替你准备？** 本设计没有替你选。三种做法用的是同一套状态和提示，差别只在要不要多做一个动作：
   - **A：不替你准备。** 这类连接器标为「这台 Mac 现在跑不了」，助手换别的；没有别的，就告诉你需要先安装或打开 Docker。代价：Docker 没开时这类连接器用不了，要你自己去开。
   - **B：装了没开时，替你打开 Docker，等它就绪再连。** 代价：Docker 会一直开着，这台 Mac 上实测约占 3 GB 内存（当时跑着 1 个容器）；打开要等一会儿，具体多久没量过。
   - **C：在 B 之外，没装时也替你装。** 代价：Docker Desktop 第一次打开要你点同意条款、输系统密码，等于多出你要做的步骤。
2. **两行卡片文字是否就这样写。** 另有一个少见情形：批准时这个应用还没装（会由 brew 装上），Code Puppy 读不到它的名字，这一行就显示应用的标识，例如「它会连接本机正在运行的 org.blenderfoundation.blender」。

## 1. 基线

- **Spec：** 无独立规格。用户可见的变化只有安装卡片上的一行字，沿用已批准的 U-52 卡片形式。
- **授权：**
  - owner 对「第 4 类 / 第 12 类要不要新开放行」选「要支持，先出方案，纳入 0.3.6」。这句原话由编排会话转来，截至 alpha-work `5b52416` 和 #2000 评论 7538821714，尚未登记进 intents，待编排者补录原话。
  - owner 规则：通用做法，应用名只出现在数据里。
  - owner 审完本设计再开始实现。
  - **owner 审批（2026-12-09，原选项文字）：** 本设计（`1f9cccf94b`）选「批准，按方案实现（推荐）」，含卡片两行「它会连接本机正在运行的 <应用名>」「它会用 Docker 运行 <镜像:版本>」；顶部第 1 问选「装了没开就替你打开，没装就换别的（推荐）」。落点见 §4.4「Docker 没开」与 §5 C-1、C-2。
- **第 1 轮审查后的编排者裁决（2026-12-08，转述；是设计指令，不是 owner 批准）：** 共 8 条，逐条落在 §4–§6，对照见 §10。
- **已生效、不重开的约束：**
  - [impharaon/alpha-work:INT-safety U-52](https://github.com/impharaon/alpha-work/blob/5b52416/docs/intents/originals/INT-safety.chat.md#u-52)：本机连接器写明要连的东西，写在已有安装卡片上；只放行给那个已安装条目按字面原样的启动。
  - [U-53](https://github.com/impharaon/alpha-work/blob/5b52416/docs/intents/originals/INT-safety.chat.md#u-53)（I-72）：应用内插件安装命令在沙箱外执行，独立于本设计。
  - [U-51](https://github.com/impharaon/alpha-work/blob/5b52416/docs/intents/originals/INT-safety.chat.md#u-51)：装软件首次弹卡。
  - #2000：卡片 = 安装计划摘要 = 实际安装的东西。
  - 助手自己跑的命令仍在围栏里。
  - 除已有安装卡和首次审批外，不增加用户步骤。
- **相关已批规格：**
  - SPEC-tool-network-egress v4：BR-01/AC-01，受围栏单元的出网只经策略代理；BR-05，回环与内网地址不放行。
  - SPEC-connector-launchers v1：连不上时有原因和下一步。
  - SPEC-child-process-write-fence。
- **背景：** `/tmp/cp-findings/scenario-classes.md` C4、C11 两节（本机文件，读于 alpha-code v0.3.5 `6a7c948ce5`）；实机证据 `/tmp/cp-verify/window-035/blender/`；两份审查日志 `/tmp/cp-intent/review-codex.log`、`/tmp/cp-intent/review-agy.log`。
- **覆盖：** C4，经随机端口、连接文件或本机套接字找应用的桥接；C11，注册表 `oci` 包。C3 固定端口（rev 6 `loopbackPorts`）不变，只把它的授权形状并进统一的「本次启动可连的本机端点」。

## 2. 地面真相

版本：alpha-code `origin/alpha` `6a7c948ce5`（v0.3.5）。「实测」为本次在本机运行所得；「推断」为只读代码、未运行；「审查方引用」为审查日志给出、本次未复测。

| 编号 | 事实 | 证据 |
| --- | --- | --- |
| P-01 | 端口授权按一次启动签发：令牌绑定确切命令与参数哈希，只用一次；profile 上加 `(allow network-outbound (remote ip "localhost:<port>"))`，其余规则不变。 | `packages/ui-mac/src/main/execution-spawn-floor.ts:13-16,34-38,61-76,245-255` |
| P-02 | 授权只给已安装、已启用、按条目字面原样启动的条目：命令逐词、环境变量值逐字相等，多出的变量只能是转发名或应用变量；条目的 command 或 environment 含绑定（密钥、选项）时不给。**编排者 2026-12-09 根因裁决 S4 修订：** 绑定的词与变量（条目自己的密钥、选项）取引擎解析出的值，与容器启动（§4.4 C11 第 3 步）同法；词数相同，字面词逐词、字面值逐字核对，多出的变量仍只能是转发名或应用变量。否则既要密钥又要连应用的连接器（C3/C4 ∩ C9）拿不到任何授权。**审查第 1 轮修订：** 只有条目自己的密钥、选项的值放开；路径与可执行文件绑定（`pluginRoot`、`pluginData`、`executable`、应用路径、项目目录）按安装快照展开后逐字核对——比对对象就是 main 写给引擎的那份定义（`packageMcpDefinition`，密钥、选项处留空），同名配置把 `node ${pluginRoot}/server.mjs` 换成别的脚本不给。 | `connector-launch-sidecar.ts` `launchesAsDeclared` |
| P-03 | 授权只在包运行器（npx/uvx）的准备路径里签发（`codepuppy-connector-launch.ts:211`）。原生命令不经准备、拿不到授权，`hub_create` 建的 `node` / `python` 自有连接器即使声明了 `loopbackPorts` 也拿不到。 | `packages/core/src/mcp/codepuppy-connector-launch.ts:209-212`；`codepuppy-local-launch.ts:28-52`；`connection.ts:259-268` |
| P-04 | 围栏 `(allow default)`，读文件不拦，只拦应用自己的凭据存放点；`(deny network*)` 连本机套接字的连接也一起拦。 | `process-fence-profile.ts:404-436,509-516`；`:30-32` |
| P-05 | 安装计划把转换后的包、声明、摘要绑在一起；卡片主题 `connects` 由 `packageConnects` 算出；`shownCovers` 拒绝任何卡上没写的放行。 | `plugin-sources.ts:138-163,178-187,584-646`；`shared/plugin-install.ts:5-21` |
| P-06 | 注册表 `oci` 转换为 `docker run -i --rm <runtimeArguments 原样> <identifier>`，镜像用标签不钉摘要；`environmentVariables` 只设在 docker CLI 进程上，不进容器；`packageArguments` 被丢掉。`fieldText` 边转换边把密钥登记进 `needs`、边改写 server.json（脱敏），所以「先转换、后判不可表达」会留下孤儿密钥需求或只改了一半的字节。 | `packages/codepuppy-kernel/src/plugin-conversion.ts:456-500,509-525` |
| P-07 | 侧车进程把自己的 `XDG_DATA_HOME`、`XDG_CACHE_HOME`、`XDG_STATE_HOME` 改成应用目录，引擎派生的子进程都继承；连接器启动器再把前两个改到运行根，`XDG_STATE_HOME` 仍是应用目录。正式版 main 不改自己的 `XDG_STATE_HOME`（只有测试构建为隔离改道）。**编排者 2026-12-09 根因裁决 S1 修订：** 每个本机连接器都看到 main 的 `XDG_STATE_HOME`，不论是否声明 `appEndpoints`；`XDG_DATA_HOME`、`XDG_CACHE_HOME` 仍是运行根；`appEndpoints` 只管网络可达。main 把自己的状态目录写进启动器描述的 `environment`（与运行根的两项并列），侧车的 `reach` 给每次本机启动都带上它（原生命令不经启动器描述，也覆盖到）。不在改道处（侧车 `prepareSidecarEnv`）修：引擎的根目录在导入时已算好，导入后恢复不影响它们，但围栏内 shell 的每个子进程也会改拿用户的状态目录，而围栏只放行引擎自己的那一处（W3），影响超出连接器。 | `sidecar.ts:351-358`；`connector-launchers.ts:131`；`engine-paths.ts:46`；main `index.ts:489-493`（测试态） |
| P-08 | frugal-blender-mcp 的插件在 Blender 自己的进程里监听 `127.0.0.1:0`，把端口写进 `connection-<Blender pid>.json`，放在 `$LOCALAPPDATA`、`$XDG_STATE_HOME` 或 `~/.local/state` 下的 `blender-compact-mcp/`，取第一个有值的。**推断**：连接器一端同一查找规则（连接器源码不在本机缓存，未读）。在 P-07 下它会去应用目录找，找不到。 | `~/Library/Application Support/Blender/5.3/scripts/addons/compact_blender/transport.py:18-27,37-57`；0.3.5 实机窗口端口 63125 |
| P-09 | W21 允许围栏内命令写 `/opt/homebrew/bin`、`/usr/local/bin` 等全局安装目录。「这个路径围栏能不能写」的现成权威是 `processFenceRulesCover`，Homebrew 已在用。 | `process-fence-profile.ts:335-346,625-640`；`homebrew-installation.ts:15-25` |
| P-10 | **实测** 官方 MCP 注册表（`registry.modelcontextprotocol.io/v0.1/servers`，2026-12-08），分页读到 200 页上限，**未扫完**：前 20,000 条版本记录里 191 条带 `oci` 包；只有 `oci`、stdio、**无远端**的 35 条，属于 7 个连接器。样本：`ai.aliengiraffe/spotdb`（`docker.io/aliengiraffe/spotdb:0.1.0`，环境变量 `X-API-Key` 为密钥）；`ai.apithreshold/apithreshold`（`ghcr.io/apithreshold/apithreshold:0.1.0`，`packageArguments` = `serve --transport stdio`，三个密钥变量）；`ai.haymon/database`、`ai.dinglebear/soma`。这 35 条的 `runtimeArguments` 只出现过 `--env`（2 次）和重复写的 `-i`、`--rm`（各 1 次）。<br>**更正 v1：** 带 `-p` 的真实样本是 oci + stdio，不是 v1 说的 streamable-http。仓内 fixture `github-registry-version.json`（`io.github.github/github-mcp-server` 2.1.0）的 oci 包带 `-p 127.0.0.1:8085:8085`、`-e GITHUB_OAUTH_CALLBACK_PORT=8085`、`-e GITHUB_PERSONAL_ACCESS_TOKEN={token}`（`token` 为密钥）。该记录同时有 streamable-http 远端，转换先取远端（`plugin-conversion.ts:509-519` 先于包循环），所以它的 oci 包今天不会被用到。<br>**审查方引用（Gemini 9，未复测）：** 旧记录把版本放在 `pkg.version`、`identifier` 不带标签；有不带值的 named `packageArguments`（如 `--stdio`）。 | 本次查询；`packages/ui-mac/test-fixtures/plugin-helper/registry/github-registry-version.json`；`plugin-conversion.test.ts:75-94` |
| P-11 | **实测** 本机 Docker Desktop 4.64.0，引擎 29.2.1，API 1.53，最低 API 1.44。套接字 `/Users/tide/.docker/run/docker.sock`（属主为用户），`/var/run/docker.sock` 是指向它的符号链接（属主 root）。`GET /_ping` 经套接字返回 `OK`。 | `curl --unix-socket … /_ping`、`/version`；`ls -l` |
| P-12 | **实测** 容器网络：<br>- **默认 bridge：** 连 `host.docker.internal:<主机回环端口>` 通；直连 `1.1.1.1:443` 通。<br>- **`--internal`：** 直连外网 `rc=7`；`host.docker.internal` 解析不了（`rc=6`）；即使用 `host-gateway` 或显式写主机地址 `192.168.65.254`，仍连不上（`rc=7`）。同一地址从默认 bridge 能连（`rc=0`）。<br>结论：隔离网络里的容器不经中转到不了主机上的代理。 | 本次 `docker run` 探针（v1 三组 + 本次三组） |
| P-13 | **实测** `sandbox-exec`，profile `(deny network*)`：加 `(allow network-outbound (remote unix-socket (path-literal "<实路径>")))` 后能连该套接字；经符号链接访问也通，按解析后的路径匹配；规则写别的路径仍被拒。 | 本次 `/usr/bin/sandbox-exec` 四组探针（v1） |
| P-14 | 引擎每次使用一个 MCP 服务前经过 `connected()` → `firstUse()`；`firstUse` 在 `locks.withLock(name)` 下 fork 启动；`replaceServer` 也在同一把锁下 fork 启动，所以在持锁时调用它会自锁（Gemini 5）。已有的「原地重启」写法：同一把锁内 `resourceWatches.detach` → `releaseEntrySessions` → `connection.stop` → `connection.start`（凭据切换与用户重连都这样做）。`tools()` 只汇总已连上的服务。 | `packages/core/src/mcp/index.ts:436-441,1067-1079,1084-1100,1296-1311,1448-1465,1508-1512` |
| P-15 | main 回答侧车的启动请求，统一在 `connector-launch-host.ts:118-128` 按 `operation` 分派，回复经 `post` 发出。启动失败类型 `ConnectorLaunchFailure` 有 `dependency { program }`；渲染层把它显示为「需要先安装 {{program}}」，分不出「装了没开」。 | `connector-launch-host.ts:72-90,118-128`；`packages/util/src/codepuppy-connector-launch.ts:126-133`；`renderer/extensions/connector-launch-presentation.ts:73-76`；`renderer/i18n/zh.ts:52-53` |
| P-16 | 内核 revision 6；alpha-web 目录与 codepuppy-plugins 都内置 `codepuppy-kernel-0.0.4.tgz`。三个转换器都把 `requires.kernelRevision` 写成当前 `KERNEL_REVISION`。官方配方条目的排他键表不含新字段。 | `plugin-package.ts:190,270-276,514-520`；`plugin-conversion.ts:82,146,533`；alpha-web `4657634` `catalog-src/first-party/release-manifest.json:10-12`；codepuppy-plugins `439bb89` `package.json:18` |
| P-17 | plugin-helper（core-skills 1.3.1）第 1、3 步：选连接器、`loopbackPorts` 声明；hub 的声明校验在 `connectorDeclarationOf`。 | codepuppy-plugins `packages/core-skills/skills/plugin-helper/SKILL.md`「操作桌面应用」；`codepuppy-sidecar-messages.ts:180-185`；`packages/ext/src/hub-tools.ts:94-100` |
| P-18 | 围栏内进程**可以**在回环地址上监听（N2 `network-bind`、N3 `network-inbound` 对 `localhost:*` 放行）；**不能**绑定本机套接字，唯一例外是 LibreOffice 单实例管道 `/private/tmp/OSL_PIPE_<uid>_SingleOfficeIPC_*`。 | `process-fence-profile.ts:233,431-433` |
| P-19 | 提交路径总是重新转换：`install-from-source.ts:92-95` 先 `convertCandidate`，有计划时把声明套在**新转换**的包上再比摘要（`:113-131`）。v1 的钉摘要发生在计划里，重新转换得到的包没钉住，摘要必不等，100% `source-changed`（Codex、Gemini 4）。`installedConnectorDeclaration` 只继承 `loopbackPorts`、`setup`（`:165-170`）；`installPlan` 的 `stated` 只写端口行（`plugin-sources.ts:624`）；`stdioIdentity` 取第一个非 `-` 开头的参数，`docker run …` 的身份对所有容器都是 `docker run`（`:970-977`）。 | 同列各行 |
| P-20 | **实测** 经 Docker Engine API（node `http`，`socketPath`，路径前缀 `/v1.44`，不用 CLI、不读 `~/.docker`）：`POST /containers/create`（`HostConfig.Init: true`、内部网络、无挂载、无端口、带标签）201；`POST /containers/{id}/attach?stream=1&stdin=1&stdout=1&stderr=1`（`Upgrade: tcp`）101；`start` 204；写入一行 JSON-RPC，stdout 帧（8 字节头，流号 1）原样收回；`top` 显示 PID 1 为 `/sbin/docker-init -- cat`；按标签列出后 `DELETE ?force=1` 204，attach 流随即关闭，再列为 0。无凭据的 `POST /images/create?fromImage=docker.io/library/alpine&tag=3.23` 成功。 | 本次 node 探针（stdin 内联脚本） |
| P-21 | **实测** 中继：官方 `docker.io/library/alpine:3.23@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2`（多平台 index，arm64 镜像 8,657,184 字节）的 busybox `nc -lk -p 3128 -e nc host.docker.internal <端口>`，`Init: true`，先接默认 bridge 再接 `--internal` 网络。连接器容器（只在内部网络）设 `HTTPS_PROXY=http://<标记>:x@<中继>:3128`：4 个并发 `curl https://example.com` 全部 200（0.68–1.73 s）；主机回环上的 CONNECT 代理同一秒收到 3 条、1 s 后 1 条 `CONNECT example.com:443`，每条都带 `Proxy-Authorization`；同一容器 `--noproxy '*'` 直连外网 `rc=7`、直连主机 `rc=6`。`top` 显示 docker-init 回收子进程。 | 本次探针；探针网络、容器已删，复查为 0 |
| P-22 | **实测** OCI 摘要经 CONNECT 代理解析：`GET registry-1.docker.io/v2/library/alpine/manifests/3.23` 先回 401，`WWW-Authenticate` 的 realm 在**另一台主机** `auth.docker.io`；取匿名令牌后再 GET 得 200，`Content-Type` 为 OCI index，`Docker-Content-Digest` = 正文 sha256 = 守护进程拉取时的摘要（`469c9ea4…`）。代理只看到 `registry-1.docker.io:443`、`auth.docker.io:443` 两类 CONNECT。 | 本次 `curl -x` 探针（令牌未打印） |
| P-23 | 策略代理已有「专用监听」写法：`startEgressPolicyProxy({ log, mcpApp: { admits } })` 先按声明的 `host:port` 收窄，再走普通主机策略（已放行 / 自动档放行并记录 / 审批档弹卡），拨号只连公网地址（BR-05）。Electron 会话经 `setProxy` 走该监听；`electronMainOutboundFetch(net, session)` 是现成的「按某个会话发请求」。 | `mcp-app-host-electron.ts:13-21`；`network-egress-proxy.ts:158,279,392-406,430-446,484`；`network-egress-upstream.ts:98-107`；`main-outbound.ts:26-30` |
| P-24 | 连接器出网归属：`beginEgress` 给每次尝试一个标记，代理地址为 `http://<标记>:attempt@127.0.0.1:<代理端口>`，四个代理变量同值。 | `connector-egress-attribution.ts:15-20` |
| P-25 | 侧车是 Electron `utilityProcess`，与 main 经 `parentPort` 收发；侧车收到消息只把 `event.data` 交给各接收者。main 已在别处用 `MessageChannelMain` 建专用双向通道。 | `sidecar.ts:111-116`；`connector-launch-sidecar.ts:79-110`；`sidecar-stop.test.ts:31-33`；`mcp-app-host-electron.ts:64` |
| P-26 | 围栏原生模块已链接 libproc：`process_start` 读进程的内核出生时间（`ri_proc_start_abstime`），`bound_descendant` 沿 `pbi_ppid` 一次读完父链并比对根进程出生时间。 | `native/codepuppy-fence/package_manager.c:222-258` |
| P-27 | 现成的应用 bundle 读法：先问 Spotlight（`mdfind kMDItemCFBundleIdentifier == …`），再看 `/Applications`、`~/Applications`，都以 `plutil -extract CFBundleIdentifier` 读到的为准。**实测** 本机：Blender `org.blenderfoundation.blender`（无 `CFBundleDisplayName`，`CFBundleName` = Blender）；Google Chrome `com.google.Chrome`（显示名 Google Chrome，`CFBundleName` = Chrome）；Docker `com.docker.docker`，守护后端 `com.docker.backend` 的可执行文件在 `Docker.app/Contents/MacOS/` 里；Code Puppy `com.tide.codepuppy`。 | `editor-apps.ts:23-50`；本次 `plutil`、`pgrep` |
| P-28 | 退出顺序：`before-quit` 拦下退出，`stopSidecars()` 完成后再 `app.quit()`。 | main `index.ts:736-755` |
| P-29 | `connection.ts`、`client.ts`、`index.ts` 都在北极星守卫的排除表里（已接管），可以改。v1 说「不改 `connection.ts` 的形状」是错的。 | `scripts/north-star-guard.sh:189-191` |

## 4. 接口契约

所有新增契约都按领域概念命名：「连接器这次启动在这台 Mac 上可连的东西」，统称 local reach。本次的两个情形，作为它的类型化取值：

- 某个应用（按 bundle identifier）此刻开着的端点；
- 一个钉住摘要、由 main 按固定规格运行的容器镜像。

没有新增选项或配置键。§4.5 列出的上限都是防坏输入的健壮性边界，没有真实样本接近。

### 4.1 内核 revision 7（`packages/codepuppy-kernel`，`@codepuppy/kernel` 0.0.5）

```ts
// src/plugin-package.ts
export const KERNEL_REVISION = 7

/** Revision 7：这台 Mac 上的一个应用，只按它的 bundle identifier（CFBundleIdentifier）认。卡片上的名字由 main 从装好的 bundle 读，包里没有名字字段。 */
export type ConnectorApp = { bundleId: string }

/** Revision 7：这个连接器就是这一个容器镜像。`image` 是钉住摘要的 OCI 引用：`<仓库>[:<标签>]@sha256:<64 位小写十六进制>`。 */
export type ConnectorContainer = { image: string }

// stdio MCP 条目（Entry 的 kind:"mcp", transport:"stdio" 分支）新增：
/** Revision 7：连接器自己的进程可连这个应用此刻开着的本机端口与本机套接字（启动时与每次使用前各核对一次，§4.4）。 */
appEndpoints?: ConnectorApp
/** Revision 7：见 ConnectorContainer。有它时 command = containerCommand(container, 镜像参数)，这条命令永远不会被执行（§4.4）。 */
container?: ConnectorContainer

/**
 * 容器条目唯一合法的 command：["docker"]、[image]、镜像参数……。它不被执行，只用来：把镜像参数（字面或绑定）带到启动、
 * 在身份与诊断里指名这个连接器。stdioIdentity 的现有规则由它得到「docker <去掉 @sha256 的镜像>」（Gemini 11.3）。
 */
export function containerCommand(container: ConnectorContainer, args: readonly Text[]): Text[]
// = [["docker"], [container.image], ...args]

/** OCI 引用文法（distribution reference）。不合文法 ⇒ undefined。docker.io 的短名补全为 docker.io/library/<名>。 */
export function parseImageReference(reference: string):
  | { registry: string; repository: string; tag?: string; digest?: `sha256:${string}` }
  | undefined

/** 把包里每个未钉住的 container.image 换成 `pins` 给的摘要，并同步改 command[1]。纯函数；缺某个镜像 ⇒ 抛 Error("container image not pinned")。 */
export function pinContainerImages(pkg: PluginPackageV2, pins: ReadonlyMap<string, `sha256:${string}`>): PluginPackageV2

/** 包解码之外的读者用（hub 声明、搜索候选）；不抛。 */
export function validConnectorApp(value: unknown): value is ConnectorApp
```

| 规则 | 内容 |
| --- | --- |
| `appEndpoints` | 只有 `bundleId` 一键，匹配 `/^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$/`，不超过 255 字符（CFBundleIdentifier 的字符集）。可以与 `loopbackPorts`、`setup` 同时出现。 |
| `container` | 只有 `image` 一键，`parseImageReference` 能解析且带 `digest`。有 `container` 时：<br>- `command[0]` 是字面 `docker`，`command[1]` 是字面且等于 `image`；<br>- `command[2..]` 是镜像参数，字面或绑定都可以；<br>- `environment` 的变量名匹配 `/^[^=\s\u0000-\u001f]{1,256}$/`（真实样本有 `X-API-Key`），值可以是字面或绑定；<br>- `loopbackPorts`、`appEndpoints`、`setup`、`cwd`、`floatingVersion`、`forwardEnvironment`、`officialRecipe` 都不得出现。<br>违反即 `invalid-definition`。 |
| 官方配方排他键 | `officialMcpRecipe` 的 stdio 排他键表（`plugin-package.ts:518`）加上 `appEndpoints`、`container`（Gemini 13）。 |
| `requiredKernelRevision` | 任一 stdio 条目带 `appEndpoints` 或 `container` 时为 7，排在现有 6 的判断之前。 |

镜像引用文法本身就排除了以 `-` 开头的写法。Gemini 7 的「标志注入」在 §4.4 的 Engine API 下不再存在；文法留着，是因为钉摘要要靠它拆出仓库和标签。

**转换器**（`convertMcpServerDefinition` 的 `oci` 分支，取代 P-06 的原样拼接）。顺序是先判断能不能表达，再调用任何 `fieldText`。这样被跳过的包不留下密钥需求，也不改写 server.json，与今天其它跳过条件同一不变量（P-06，Gemini 9）。

1. **镜像：** `identifier` 既没标签也没摘要、`pkg.version` 是字符串时，取 `identifier + ":" + version`（旧记录，Gemini 9）；否则取 `identifier`。`parseImageReference` 不认 ⇒ 不可表达。
2. **`runtimeArguments`（只看结构）：**
   - named `-e` / `--env`，值形如 `NAME=…`（`NAME` 为字面，不含 `{`），或只有 `NAME`；
   - named `-i`、`--interactive`、`--rm`、`--init`，不带值：本来就由固定规格提供，丢弃；
   - 其它任何参数（positional，或别的名字，包括 `-p`、`-v`、`--network`、`--privileged`）⇒ 这个包不可表达，`continue`。
   - 最终没有条目时，沿用 `Registry definition has no expressible MCP connection`。
3. **转换（这时才调用 `fieldText`）：**
   - `-e NAME=VALUE`：在第一个 `=` 处切开。`environment[NAME]` 只由 `VALUE` 部分经 `fieldText` 得到，密钥只覆盖值；server.json 里的脱敏结果写回 `NAME=` + 脱敏后的值，`NAME=` 前缀不会被吞进密钥（Gemini 9）。
   - 只有 `NAME` 的 `-e`：它自己不给值，值只来自同名的 `environmentVariables`；没有同名项，容器里就没有这个变量（与 docker 在主机没设该变量时的行为一致）。
   - `environmentVariables`：照旧经 `fieldText` 转进 `environment`。`environment` 是映射，同名只有一项，所以不会重复（Gemini 9）；`-e NAME=VALUE` 与 `environmentVariables` 都给了值时，取 `-e` 的。
   - `packageArguments`：positional 取值；named 先放名字，有值再放值；没有值的 named（如 `--stdio`）只放名字（Gemini 9）。值可以带变量或密钥，经 `fieldText` 成为绑定，不再判为不可表达（编排者裁决 8）。
4. **产出：** `container: { image }`（未钉住），`command = containerCommand({ image }, 镜像参数)`，`environment` 如上。这份转换结果搜索可以用，解码不收；安装前必须经 `pinContainerImages`（§4.2）。

用真实记录核对过的形状：spotdb（`--env`）；apithreshold（`packageArguments` = positional `serve` + named `--transport stdio`）；GitHub（有远端，取远端；它的 oci 包因 `-p` 不可表达，P-10）。

### 4.2 安装计划与卡片（`packages/ui-mac`）

```ts
// src/shared/plugin-install.ts
export type ConnectorDeclarationV1 = { loopbackPorts?: number[]; setup?: ConnectorSetup; appEndpoints?: ConnectorApp }

/** 卡上一行：这次安装放行某个本机连接器在这台 Mac 上可连的东西。 */
export type InstallConnectsV1 =
  | { kind: "ports"; name: string; ports: number[] }   // rev 6 loopbackPorts（原有那一行，加上 kind）
  | { kind: "app"; bundleId: string; name: string }    // rev 7 appEndpoints；name 由 main 从装好的 bundle 读，读不到时等于 bundleId
  | { kind: "container"; image: string }               // rev 7 container；钉住的完整引用

// src/main/plugin-sources.ts
export type DockerStateV1 = "ready" | "not-installed" | "not-running"
// CandidateV1 新增（来自 candidateRuntime，与 setup / loopbackPorts 同法）：
appEndpoints?: ConnectorApp
container?: { image: string }            // 搜索时未钉住
// SourceSearchResultV1 新增：任一候选带 container 时才给，取自 main 的同一个 dockerState()（§4.4）
docker?: DockerStateV1
// InstallPlanReads 新增：
/** 把引用解析成它的清单摘要；经策略代理（下文）。失败抛 PinError。 */
pinImage(reference: string): Promise<`sha256:${string}`>
/** 这台 Mac 上装好的、bundle identifier 为 bundleId 的应用的显示名；没装 ⇒ undefined。 */
appName(bundleId: string): Promise<string | undefined>

export type PinError = Error & { code: "image-not-found" | "image-needs-login" | "registry-unreachable" | "digest-mismatch" }
```

- **`planConvertedInstall`：** 在 `declareConnector` 与 `catalogPackageDigest` 之前，对包里每个未钉住的 `container.image` 调 `reads.pinImage`，再调 `pinContainerImages`。之后的声明、摘要、`referenceDigest` 都建立在钉住的包上。`pinImage` 抛错时，`installPlan` 交回 `{ ok: false, code: "unavailable" }`（现有路径，助手换下一个），`code` 记日志。
- **计划带着钉住的包（编排者裁决 2；Codex、Gemini 4）：**
  - `createPluginSources` 新增 `planned: Map<packageDigest, PlannedPackage>`。`installPlan` 得到 `kind: "package"` 的计划时，把钉住、已声明的转换结果按摘要存进去。它与候选的已捕获字节同一个持有者，在同一个 I-15「安装结束即丢」点一起丢。
  - 对外新增 `plannedPackage(packageDigest): PlannedPackage | undefined`。
  - **提交**（`install-from-source.ts:92-131`）：`request.source.plan?.kind === "package"` 时，不调 `convertCandidate` / `convertCreatedPlugin`，直接安装 `plannedPackage(plan.packageDigest)`，摘要比对保留。取不到（应用重启过、或已被丢弃）⇒ `changed`，即现有的 `source-changed`、再问一次。
  - 只有 `shown`、没有计划的安装：走 `replanned`，它调 `planConvertedInstall`（会钉）并存入，再按上一条安装。
  - 没有卡片的安装（定制中心）：提交时 `planConvertedInstall` 一次（会钉），装它的结果。
  - 三条路径都不在提交时重新转换后再拿去比摘要。
- **`pinImage`**（main，`container-connectors.ts`）：
  - **网络路径（编排者裁决 2，Gemini 8）：** 每次钉摘要开一个策略代理专用监听，`startEgressPolicyProxy({ log, declared: { admits } })`（P-23 的现有选项，原名 `mcpApp`，两处调用方一起改名为 `declared`）。再开一个非持久的 Electron 会话分区 `container-pin-<uuid>`，`setProxy` 指向该监听，用 `electronMainOutboundFetch(net, 分区)` 发请求。结束时关监听、丢分区。
  - **放行范围：** `admits` 开始只有镜像仓库的 API 主机 `:443`（`docker.io` 映射为 `registry-1.docker.io`）。收到 401 且 `WWW-Authenticate: Bearer realm="https://<主机>/…"` 后，再加 realm 主机 `:443`（P-22：Docker Hub 的 realm 在另一台主机）。之后照常走主机策略：已放行的直接过；自动档放行并记录；审批档弹现有的联网审批卡。拨号只连公网地址，BR-05 拒回环与内网，realm 指向内网也就连不上。
  - **协议：** `GET /v2/<仓库>/manifests/<标签>`，`redirect: "error"`（与 `plugin-sources.ts:239` 同法）。Accept 取 OCI index、Docker manifest list、OCI manifest、Docker manifest v2。匿名 Bearer 令牌按 `WWW-Authenticate` 取。
  - **摘要：** 正文的 sha256；带 `Docker-Content-Digest` 头时必须相等，否则 `digest-mismatch`。引用里已有 `@sha256:` 时直接用，不再查询。
  - **失败：** 404 ⇒ `image-not-found`；取得令牌后仍 401/403 ⇒ `image-needs-login`（不读用户的 Docker 凭据，编排者裁决 1）；连不上或策略拒绝 ⇒ `registry-unreachable`。
- **`packageConnects`**（改为 `packageConnects(pkg, name, appNames: ReadonlyMap<string, string>)`，`appNames` 由 main 先经 `reads.appName` 读好）：每个本机连接器按字段各出一行：
  - `loopbackPorts` → `ports` 行，名称规则沿用原函数；
  - `appEndpoints` → `{ kind: "app", bundleId, name: appNames.get(bundleId) ?? bundleId }`；
  - `container` → `{ kind: "container", image }`。
- **`shownCovers`：** 每条放行行，卡上都要有一条同种行覆盖：
  - `ports`：沿用原规则（同名，端口为子集）；
  - `app`：`bundleId` 相等（`name` 是 main 读的显示值，不参与比较）；
  - `container`：`image` 逐字相等。
- **四处透传与身份（Gemini 11）：**
  1. `installedConnectorDeclaration`（`install-from-source.ts:165-170`）同时继承 `appEndpoints`，升级不丢；
  2. `installPlan` 的 `stated`（`plugin-sources.ts:624`）在 `call.connector.appEndpoints` 存在时加一条 `app` 行，名字经 `appName` 读；
  3. 容器身份 = `docker <去掉 @sha256 的镜像>`，由 `containerCommand` 的形状经现有 `stdioIdentity` 得到（它取第一个非 `-` 开头的参数，即镜像，再按最后一个 `@` 截断）。钉住前后身份相同，不同镜像身份不同；
  4. `hub_create` 的原生命令：见 §4.4「授权只在一处签发」。
- **`declareConnector` 与 `connectorDeclarationOf`：** 接受 `appEndpoints`，用内核 `validConnectorApp` 校验，不另写一份。hub 的 `INVALID_CONNECTOR` 文案与工具入参 schema 同步加上 `appEndpoints { bundleId }`。
- **卡片**（`PermissionDialog.tsx` 按 `kind` 选文案；`name`、`image` 照旧经文案插值；显示时 `image` 去掉 `@sha256:…`）：

| i18n 键 | zh | en |
| --- | --- | --- |
| `codepuppy.permission.installConnects`（原有，`ports` 行） | 它会连接本机的 {{name}}（端口 {{ports}}） | It will connect to {{name}} on this Mac (port {{ports}}) |
| `codepuppy.permission.installConnectsApp` | 它会连接本机正在运行的 {{name}} | It will connect to {{name}} while it runs on this Mac |
| `codepuppy.permission.installRunsContainer` | 它会用 Docker 运行 {{image}} | It will run {{image}} in Docker |

`app` 行的显示名：bundle 的 `CFBundleDisplayName`，没有时取 `CFBundleName`，再没有取 bundle 文件名去掉 `.app`（P-27：Chrome 显示「Google Chrome」，Blender 显示「Blender」）。

### 4.3 围栏：一次启动可连的本机端点（`execution-spawn-floor.ts`）

```ts
/** 一次已授权的连接器启动，在策略代理之外可连的本机端点。 */
export type LocalReach = { loopbackPorts: readonly number[]; unixSockets: readonly string[] }

/** 取代 withLoopbackPorts：profile 之后逐条追加 allow 行，其余规则不变（只用加法，P-01 的头注释）。 */
export function withLocalReach(profile: string, reach: LocalReach): string
//   (allow network-outbound (remote ip "localhost:<port>"))
//   (allow network-outbound (remote unix-socket (path-literal "<realpath>")))   ← P-13 实测形状

// installExecutionSpawnFloor 的返回值：reach(command, args, reach) 取代 loopback(command, args, ports)；Grant 的第二臂改为
//   { command: string; argsHash: string; reach: LocalReach }
```

- **错误：** 以下情形抛 `ProcessFenceError`：
  - 两个列表都为空：调用方此时不该签发；
  - 端口不是 1..65535 的整数；
  - 套接字路径不是绝对路径，或过不了 `assertSeatbeltSafePath`。
- **调用方责任：** 套接字传解析后的实路径（P-13），已去重。过滤在 main 的 `appEndpoints` 里做（§4.4，Gemini 14），floor 的抛错是最后一道防线。
- **令牌语义不变：** 一次性；`command` 与参数哈希都要相等；PTY 不接受。
- Docker 套接字不再出现在任何授权里：围栏内没有任何进程需要它（§4.4）。

### 4.4 启动：侧车宿主、main 与引擎

```ts
// packages/util/src/codepuppy-connector-launch.ts

export type LocalReachGrant = { environment: Record<string, string>; revoke(): void }

/** 已在跑的连接器容器与引擎之间的一条消息通道；每条消息是一条 JSON-RPC（一行，不含换行）。 */
export interface ConnectorChannel {
  send(message: string): void
  /** 结束连接器的 stdin；main 随即按标签强删这次尝试的容器。可重复调用。 */
  close(): void
  onMessage(listener: (message: string) => void): void
  /** 通道结束（容器退出，或 main 已释放）；只触发一次。 */
  onEnd(listener: (end: { exitCode?: number; stderrTail: string }) => void): void
}

export type PackageLaunch = { runner: PackageRunner; key: string; command: [string, ...string[]]; cwd: string; environment: Record<string, string> }  // 现有形状
export type ContainerLaunch = { runner: "container"; key: string; command: [string, ...string[]]; channel: ConnectorChannel }
export type PreparedLaunch = PackageLaunch | ContainerLaunch

export type ConnectorLaunchFailure =
  | /* 现有各项 */
  | { kind: "docker"; state: "not-installed" | "not-running" }   // Codex minor：分清「没装」与「装了没开」

// ConnectorLaunchHost 新增（取代 loopback）：
/**
 * 这次启动 `launch`（即将 spawn 的确切 argv，只用一次）的环境与授权。environment 对每次本机启动都给
 * XDG_STATE_HOME = 启动器描述里 main 的状态目录（B-3，根因裁决 S1）。授权是条目声明的 loopbackPorts，加上 appEndpoints
 * 那个应用在一次快照里开着的端点，判定沿用 launchesAsDeclared（P-02）；带 appEndpoints 时按 {directory, server}
 * 记下这次拿到的应用端点（空也记），供 bridgeCurrent 比对。
 */
reach?(identity: LaunchIdentity, requested: ConnectorLaunchRequest, launch: readonly [string, ...string[]]): Promise<LocalReachGrant | undefined>
/** 该服务器上次启动记下的应用端点 ≠ 应用此刻的端点（取一次新快照；含「空 → 非空」）⇒ false。没有记录 ⇒ true，不问 main。 */
bridgeCurrent?(server: { directory: string; server: string }): Promise<boolean>
/**
 * 已安装、已启用的容器条目的启动；这个服务器不是容器条目 ⇒ undefined。是容器条目但起不来 ⇒ 抛 ConnectorLaunchFailure。
 * requested.command[0] 不是 "docker" ⇒ undefined（不是这种启动）。
 */
container?(identity: LaunchIdentity, requested: ConnectorLaunchRequest): Promise<{ launch: ContainerLaunch; release(): void } | undefined>

export type ConnectorLaunchHostRequest =
  | /* 现有 resolve-assets / runtime-dependencies / begin-egress */
  | { operation: "app-endpoints"; identity: LaunchIdentity; app: ConnectorApp }          // → AppEndpointsV1
  | { operation: "container-start"; identity: LaunchIdentity; start: ContainerStartV1 }  // → ContainerStartedV1，回复带一个转交的 MessagePort
// ConnectorLaunchSidecarMessage 新增：{ type: "codepuppy.connector-launch.container-release"; sidecarGeneration: string; identity: LaunchIdentity }

/** main 的回答。应用没在运行 ⇒ 两个空数组。 */
export type AppEndpointsV1 = { loopbackPorts: number[]; unixSockets: string[] }
/** 侧车交给 main 的、已按已安装条目核对过的容器启动值。 */
export type ContainerStartV1 = { image: string; args: string[]; environment: Record<string, string> }
export type ContainerStartedV1 = { key: string }

// 通道消息（MessagePort 两端）：
//   main → 侧车：{ message: string } | { end: { exitCode?: number; stderrTail: string } }
//   侧车 → main：{ message: string } | { close: true }
```

#### C11：不运行 docker CLI，main 经 Engine API 建容器（编排者裁决 1、3、4）

**侧车一侧**（`connector-launch-sidecar.ts`，与 `reach` 同一处快照判定）：

- `container(identity, requested)`：
  1. `requested.command[0] !== "docker"` ⇒ undefined。
  2. 按快照找这个服务器的已安装、已启用条目。不是容器条目 ⇒ undefined。
  3. **核对**，与 `launchesAsDeclared` 同法，只多一条（编排者裁决 1 的「字面绑定」）：
     - command 长度相等；条目里字面的词必须逐字相等，所以镜像（`command[1]`）一定是已安装条目的钉住引用；
     - 条目里字面的环境变量值必须逐字相等；
     - 多一条：条目里**绑定**的词和变量（密钥、选项）接受引擎解析出的值。今天的判定对绑定一律不给授权，因为值会进主机进程；容器的值只进容器的 `Cmd` / `Env`，不进任何主机进程。没有这一条，两个细看过的真实样本（都要填密钥）都跑不了；
     - `requested.environment` 里条目没有的变量：应用变量（`APP_VARIABLE`）丢弃不传；其它任何变量 ⇒ 不符。
     - 不符 ⇒ 抛 `{ kind: "unknown", detail: "launch differs from the installed container entry" }`。不退回去跑 docker CLI。
  4. `await host.beginEgress(identity)`（现有请求，登记出网证据），再发 `container-start`，带 `{ image: 条目镜像, args: requested.command.slice(2), environment: 条目里有的那些变量 }`。
  5. 回复里转交的 `MessagePort` 包成 `ConnectorChannel`；`release()` 关通道、发 `container-release`。
- 侧车接收 `parentPort` 消息时，把 `event.ports` 一并交给 `connectorLaunch.receive`（P-25）。

**main 一侧**（新模块 `container-connectors.ts`，在 Electron main，围栏外；入口为 `connector-launch-host.ts:118-128` 的分派，回复经 `post(message, transfer)`，底层是 `utilityProcess.postMessage(message, [port])`）：

- **找 Docker：** 不运行 CLI，不读 `~/.docker/config.json`、上下文库、凭据助手、CLI 插件，也不读 `DOCKER_HOST`。
  - 固定候选：`/var/run/docker.sock`、`<HOME>/.docker/run/docker.sock`，取第一个存在、是套接字、实路径及其各级父目录都不被 `processFenceRulesCover` 判为围栏可写的那个。
  - 围栏内进程本来就不能绑定本机套接字（P-18），加上路径不可写，就没法冒充守护进程收走容器的密钥。
  - Engine API 一律用路径前缀 `/v1.44`（P-11：本机最低支持 1.44）。
- **`dockerState()`**，搜索与启动共用：
  - 找到套接字，`GET /_ping` 在 2 秒内回 `OK` ⇒ `ready`；
  - 否则，套接字文件存在，或装着 bundle identifier 为 `com.docker.docker` 的应用（§4.4 C4 的同一 bundle 读法）⇒ `not-running`；
  - 都没有 ⇒ `not-installed`。
- **Docker 没开（owner 2026-12-09 第 1 问）：** `startContainer` 第 1 步遇到 `not-running` 时，main 自己打开 Docker 再等引擎：
  - 按 bundle identifier `com.docker.docker` 经 LaunchServices 打开（`/usr/bin/open -g -b com.docker.docker`，后台打开、不抢前台），不经 shell、不读 `~/.docker`；
  - 每 1 秒重测一次 `dockerState()`，变成 `ready` 就继续第 2 步；同一个 main 同时只打开一次，并发的启动共用这一次等待；
  - 等待上限 120 秒（健壮性边界：引擎起不来时不让启动永远挂着），超时抛 `{ kind: "docker", state: "not-running" }`；
  - `not-installed` 不打开、不安装，直接抛 `{ kind: "docker", state: "not-installed" }`；搜索结果的 `docker: "not-installed"` 让助手换别的候选。
- **`startContainer(identity, start)`**，每次尝试一份资源，全部打标签：
  - 标签：`codepuppy.connector.owner = <main pid>.<main 内核出生时间>`（P-26 的 `process_start`）、`codepuppy.connector.attempt = <随机 UUID>`、`codepuppy.connector.role = connector | relay`。
  1. `dockerState()` 必须是 `ready`，否则抛 `{ kind: "docker", state }`。
  2. 镜像不在本地（`GET /images/{ref}/json` 404）时，`POST /images/create?fromImage=<仓库>&tag=<sha256:…>`，不带 `X-Registry-Auth`。出错行 ⇒ `{ kind: "download", detail }`。中继镜像同法。
  3. `POST /networks/create`：`{ Name: "codepuppy-<attempt>", Internal: true, Labels }`。
  4. 中继：`POST /containers/create`：
     - `Image` = `RELAY_IMAGE`；
     - `Cmd` = `["nc", "-lk", "-p", "3128", "-e", "nc", "host.docker.internal", "<策略代理端口>"]`；
     - `HostConfig`：`Init: true`，`NetworkMode: "bridge"`；
     - 然后 `POST /networks/{net}/connect`（`EndpointConfig.Aliases: ["codepuppy-relay"]`），再 `start`。
  5. 连接器容器：`POST /containers/create`，**固定规格**，每个字段都由 main 从已安装条目给出：

```ts
{
  Image: start.image,                                   // 钉住的引用；Docker 按本机平台从 index 选
  Cmd: start.args.length ? start.args : undefined,      // 交给镜像自己的 ENTRYPOINT；永远不被当成 docker 的标志
  Env: [...Object.entries(start.environment)            // 去掉与下面四个代理变量同名的项
           .filter(([k]) => !PROXY_KEYS.has(k)).map(([k, v]) => `${k}=${v}`),
        ...relayProxyEnvironment],                      // beginEgress 的 http://<标记>:attempt@127.0.0.1:<端口> 改写为 …@codepuppy-relay:3128
  AttachStdin: true, AttachStdout: true, AttachStderr: true, OpenStdin: true, StdinOnce: true, Tty: false,
  Labels: { owner, attempt, role: "connector" },
  HostConfig: { Init: true, NetworkMode: "codepuppy-<attempt>", AutoRemove: false },
  // 不设：Entrypoint、User、WorkingDir、Binds、Mounts、PortBindings、PublishAllPorts、Privileged、CapAdd、Devices、
  //       SecurityOpt、ExtraHosts、PidMode、IpcMode、UTSMode、NetworkingConfig —— 全部取 Docker 默认（无挂载、无特权、不发布端口、不用主机网络）
}
```

  6. `POST /containers/{id}/attach?stream=1&stdin=1&stdout=1&stderr=1`（`Upgrade: tcp`），先 attach 再 `start`，不丢早期输出（P-20 实测顺序）。
  7. 建 `MessageChannelMain`，一端随回复转交侧车，一端留在 main 做代理：
     - stdout 帧按 8 字节头拆开，按换行切成消息逐条发；单行超过 16 MiB 时关掉通道（沿用 `stdio.ts` 的 `MAX_FRAME_BYTES`，健壮性）；
     - stderr 只留最后 1,000 字符（沿用 `STDERR_TAIL`）；
     - 侧车来的 `{ message }` 加换行写进 stdin；`{ close }` 时结束 stdin；
     - attach 流结束后，`POST /containers/{id}/wait` 取退出码，发 `{ end }`，再释放。
  8. 第 3–6 步任一步失败 ⇒ 立即按本次标签释放已建的部分，抛 `{ kind: "unknown", detail }`。
- **释放（编排者裁决 3，Codex major、Gemini 6）：**
  - **触发：** 收到 `container-release`、通道一端关闭、容器退出，三种都会释放；按尝试只做一次。
  - **步骤：** `GET /containers/json?all=1&filters={"label":["codepuppy.connector.attempt=<id>"]}`，先删 `role=connector`，再删 `role=relay`，都用 `DELETE /containers/{id}?force=1&v=1`（`v=1` 连带删镜像自己声明的匿名卷）；最后删同标签的网络。
  - **应用退出：** `before-quit` 的链改为 `stopSidecars().then(releaseOwnedContainers)`（P-28），按本 main 的 `owner` 标签强删全部容器与网络，整体限时 5 秒（健壮性；超时照常退出，残留由下次启动清扫）。
  - **启动清扫：** 列出带 `codepuppy.connector.owner` 的容器与网络。标签记的 pid 不在，或它的内核出生时间与记录不同，就强删。这样不会误删同一台 Mac 上另一个在运行的 Code Puppy（例如开发版）的容器。
- **中继（编排者裁决 4，冻结）：**
  - 镜像 `RELAY_IMAGE = "docker.io/library/alpine:3.23@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2"`，Docker 官方镜像，多平台 index 摘要；
  - 转发命令为上面第 4 步的 busybox `nc -lk … -e nc …`，每个连接 fork 一个子进程，所以能并发；
  - 主机可达靠 Docker Desktop 的 `host.docker.internal` → 主机回环（P-12）。
  - 实测见 P-21。更简单的「只放内部网络、代理变量直接指向主机」走不通（P-12），所以保留中继。
- **代理变量：** 只有中继改写后的四个（`HTTP_PROXY`、`HTTPS_PROXY`、`http_proxy`、`https_proxy`），不设 `NO_PROXY`。不认代理变量的连接器上不了网，因为内部网络没有别的出口，与围栏内连接器同一性质。

**这四条审查意见如何被裁决 1 消解：**

| 审查意见 | 消解方式 |
| --- | --- |
| Gemini 1：包的环境变量盖掉 docker CLI 的控制变量（`DOCKER_CONFIG`、`PATH`、`DOCKER_HOST`） | 没有任何主机进程为容器而运行。包的变量只作为 JSON 字段进容器的 `Env`；main 连哪个套接字由固定候选决定，与任何环境变量无关。 |
| Gemini 2：main 跑 `docker pull` 读 `~/.docker`，`credsStore: desktop` 让 PATH 里可被围栏写的 `docker-credential-desktop` 在围栏外执行 | main 不运行 CLI，不读 `~/.docker/config.json`；拉取经 `POST /images/create`、不带凭据头，不查找、不执行任何凭据助手。 |
| Gemini 7：镜像引用与参数注入 docker 标志，缺 `--` | 没有 argv 了。镜像是 `Image` 字段，参数是 `Cmd` 数组，交给镜像自己的入口程序，Docker 不把它们当标志解析；`HostConfig` 只由 main 写。 |
| Codex major：容器授权丢了字面环境核对，容器变量能盖 CLI 的环境 | 后半句同 Gemini 1。前半句：字面值仍逐字核对（侧车第 3 步）；绑定值只进容器，见上文那一条。 |

#### C4：应用端点（编排者裁决 5）

**main 一侧**（新模块 `app-endpoints.ts`；bundle 读法抽成 `app-bundles.ts`，`editor-apps.ts` 改用它，K2）：

- **`app-bundles.ts`：**
  - `bundleInfo(appPath)` → `{ bundleId, name }`（`plutil -extract`，按路径与 mtime 缓存）；
  - `installedApps(bundleId)` → 路径列表，Spotlight 加默认位置，以 Info.plist 为准（P-27 的现有做法）；
  - `appName(bundleId)` = 第一个不被围栏判为可写的已装 bundle 的显示名。
- **一次原子快照**（围栏原生模块新增 `listeningProcesses()`，与 P-26 同一个 libproc 用法；一次调用读完，不起子进程）。它返回当前用户每个有监听套接字的进程：

```ts
type ListeningProcessV1 = {
  pid: number; startAbstime: bigint          // 同 packageManagerProcessIdentity 的进程身份
  executable: string                         // proc_pidpath 的实路径
  descendsFromHost: boolean                  // 父链（pbi_ppid）上有 main 本身（pid 且出生时间相等），或它就是 main
  tcpPorts: number[]                         // LISTEN，且本地地址是回环（127/8、::1）或通配（0.0.0.0、::）
  unixPaths: string[]                        // 处于监听（SO_ACCEPTCONN）且有文件路径的本机套接字
}
```

- **`appEndpoints(app)`：**
  1. 取一次快照。
  2. 只留同时满足三条的进程：
     - 可执行文件实路径所在的最外层 `*.app` 的 bundle identifier 等于 `app.bundleId`；
     - 该 `.app` 目录不被 `processFenceRulesCover` 判为围栏可写，所以围栏内写出来的同标识假 bundle 不算；
     - `descendsFromHost` 为 false。所有受围栏的命令都在 Code Puppy 的进程树里，于是助手用 Blender 自带 Python 开的监听、Code Puppy 自己的引擎与代理端口，都被排除（Codex blocker、Gemini 3）。
  3. 端口去重排序。套接字取实路径，实路径取不到或过不了 `assertSeatbeltSafePath` 的跳过，去重（Gemini 14）。
  4. 回答里不带状态目录（根因裁决 S1）：main 的状态目录（自己的 `XDG_STATE_HOME`，没有则 `<HOME>/.local/state`；P-07：正式版 main 不改它；Gemini 12）由启动器描述交给每个连接器。

**侧车一侧**（取代 `connectorLoopback` / `declaredLoopbackPorts`，同一处快照判定）：

- **`reach`：** 环境总是带启动器描述里的 `XDG_STATE_HOME`（根因裁决 S1，不论条目是否声明应用、判定是否通过）。按快照找到条目，`launchesAsDeclared` 通过后再：
  1. 有 `appEndpoints` 时，问 main 要 `app-endpoints`，并按 `{directory, server}` 记下结果（空也记）；
  2. 与 `loopbackPorts` 合并成 `LocalReach`；
  3. 非空时 `floor.reach(launch[0], launch.slice(1), reach)`。
- **`bridgeCurrent({directory, server})`：** 没有记录 ⇒ true。有记录 ⇒ 问 main 要一次新快照，端口集合与套接字集合都相等 ⇒ true。条目从快照里消失或被停用时，记录作废。
- **每次连接都重新核对（裁决 5 的「each connect」）：** 每次启动签发时取一次快照，引擎每次使用前（`connected()`）、以及失败条目每次汇总工具时（下文）再各取一次。

**残余风险，如实写明：**
- **端口复用窗口：** 两次核对之间，应用放掉的端口或套接字路径被别的进程占用时，连接器能连到它，直到下一次使用前被重启（B-2）。
- **应用自己会运行用户脚本：** 这是应用本身的行为，例如 Blender 的 Python、Docker 的 API。卡片写明了是哪个应用，不算新的授权泄漏。
- **助手用 `open` 之类经 LaunchServices 启动、不在 Code Puppy 进程树里的程序：** 这是围栏原有的性质，本设计不新增也不修补。

#### 授权只在一处签发（Gemini 11.4）

- `codepuppy-connector-launch.ts:211` 的授权调用移到 `connection.ts` 启动流程里一处：准备之后、`McpClient.connect` 之前，对即将 spawn 的 argv（`prepared?.command ?? config.command`）调 `host.reach`，在本次尝试的作用域里 `acquireRelease`（结束 `revoke`）。
- 包运行器：授权环境并入 `prepared.environment`。
- 原生命令（如 `hub_create` 的 `node server.js`）：经新的 `McpClient.connect({ grantEnvironment })` 并在 `config.environment` 之上，主机环境照旧继承。两种启动都拿得到授权，不留双份。

#### 引擎一侧（`packages/core/src/mcp`，都在已接管文件里，P-29）

- **`connection.ts` 启动：**
  1. 有宿主的本机启动，先 `host.container(identity, { command, environment })`，在尝试作用域里 `acquireRelease`，结束时 `release`。
  2. 拿到 `ContainerLaunch` 时，它就是 `prepared`：跳过 `runtimeDependencies`（不需要 docker 程序）、包准备和 `reach`。
  3. 否则走现有路径，再按上一节签授权。
  4. 首次使用前标 `preparing("packages", { detail: "Preparing container" })`，沿用现有进度。
- **`client.ts`：** `prepared.runner === "container"` 时，传输层用 `McpSocketClient.make({ send: channel.send, close: channel.close })`；`channel.onMessage` 接 `deliver`，`onEnd` 接 `ended`。外面套上 `pid: null`、`stderr: null` 两个访问器，让协议探测按 stdio 处理（`stdio.ts:93-97` 的同一理由）。启动失败的诊断照旧用 `prepared.command`（`client.ts:902`）。
- **`index.ts`，桥接变化后原地重启（编排者裁决 6，Gemini 5）：**
  - **`connected()`：** 条目已经启动过（不在等首次使用）时，先 `host.bridgeCurrent({ directory, server: name })`。为 false 就做 `refreshBridge(name, entry)`，做完再 `entry.startup.await`。
  - **`refreshBridge`：** 先 `interruptReconnect(entry)`；启动还在握手时先 `Fiber.interrupt(entry.starting)`，与 `MCP.connect` 同序（`index.ts:1448-1455`）。再在 `locks.withLock(name)` 内：
    - 条目已被替换或停用 ⇒ 返回；
    - 再问一次 `bridgeCurrent`，已是 true ⇒ 返回，所以并发的使用只重启一次；
    - 否则依次 `resourceWatches.detach()`、`releaseEntrySessions`、`exits = 0`、`connection.stop`、`connection.start`，与 `index.ts:1302-1311` 同一写法。
  - 不调 `replaceServer`，所以不会在持锁时自锁。不计入 `LOCAL_RESTART_LIMIT`，因为这不是连接器自己退出。
  - **`tools()`：** 对状态为 failed 的本机条目调 `bridgeCurrent`。false 就 fork `refreshBridge`，不等它；启动成功后照常发出变化，下一步工具里就有它。这覆盖「先装好连接器、后打开应用」时连接器已经失败的情形，不会一直短路（Gemini 5）。没有记录的条目不问 main。
  - 记录按 `{directory, server}` 存、不靠 `Connection` 暴露尝试身份（Gemini 5）；记下空结果，所以「空 → 非空」会触发重启。
- **`codepuppy-local-launch.ts`：** 不变；包运行器照旧走 `packagePreparation`。

### 4.5 事件 / 配置

无新配置键、无新事件。新增的固定常量：

| 常量 | 值 | 所在 |
| --- | --- | --- |
| `RELAY_IMAGE` | `docker.io/library/alpine:3.23@sha256:469c9ea410b9215eaee7976ba6c0639039b444be8e5d638f7abbada189971eb2` | `container-connectors.ts` |
| 中继端口 / 别名 | `3128` / `codepuppy-relay` | 同上 |
| 标签键 | `codepuppy.connector.owner`、`codepuppy.connector.attempt`、`codepuppy.connector.role` | 同上 |
| Docker 套接字候选 | `/var/run/docker.sock`、`<HOME>/.docker/run/docker.sock` | 同上 |
| Engine API 版本前缀 | `/v1.44` | 同上 |
| Docker 应用标识（分辨「装了没开」，并按它打开 Docker） | `com.docker.docker` | 同上 |
| 打开 Docker 后的等待 | 每 1 s 重测，上限 120 s（健壮性边界） | 同上 |
| 健壮性边界（防坏输入，没有真实样本接近） | 清单正文 ≤ 4 MiB；`_ping` 2 s；退出清理 5 s；单条消息 16 MiB 与 stderr 尾 1,000 字符沿用 `stdio.ts` | 同上 |

## 5. 数据与失败

**授权寿命。**

- 每个令牌只对应一次启动（一个 attempt），用一次。
- 应用端点在每次启动时取一次快照；之后每一次使用前（失败的条目则在每次汇总工具时）再取一次比对，不一致就原地重启后再用。
- 容器资源跟着这次尝试：通道关闭、释放消息、容器退出，任一发生就按尝试标签强删；应用退出按 owner 标签强删；崩溃留下的，下次启动按 owner 身份清扫。

**可达的失败窗口与处置：**

| 编号 | 情形 | 处置 |
| --- | --- | --- |
| B-1 | 应用没开，或桥接没开，首次使用 | 快照为空并记下。只有 `loopbackPorts` 时照常签；都空就不签，照常在围栏里启动。连接器自己的错误交给助手，助手照 `setup.finalStep` 只说最后一步。用户点开后：连接器还在跑，下一次使用时重启；已经失败的，在下一次汇总工具时重启。 |
| B-2 | 应用重开或桥接重开，换了端口 | 下一次使用前重启。两次使用之间旧端口被别的进程占用，见 §4.4 残余风险。 |
| B-3 | 连接文件在用户自己的状态目录（P-07、P-08） | 每个本机连接器的启动，`XDG_STATE_HOME` 都用 main 的值，不论是否带 `appEndpoints`（编排者 2026-12-09 根因裁决 S1：原先只有带 `appEndpoints` 的启动才用，没声明的连接器去应用目录找，报出「先开桥接」这类假的应用层错误，掩盖了真正的缺口）。`appEndpoints` 只管网络可达。`XDG_DATA_HOME`、`XDG_CACHE_HOME` 不动，因为启动器有意改道，供连接器写入。 |
| B-4 | 应用的监听在 bundle 之外的进程上 | 不算这个应用的端点。已知样本（Blender 插件）在应用进程里；零样本的情形不另设计。 |
| B-5 | 监听进程的可执行文件在 bundle 里，但由 Code Puppy 启动（助手的命令） | 排除（`descendsFromHost`）。 |
| B-6 | 同标识的 bundle 放在围栏可写的位置 | 排除，也不用它的名字上卡。 |
| C-1 | 没装 Docker | 搜索给 `docker: "not-installed"`，助手把该候选当作这台 Mac 跑不了、换别的候选；应用不装 Docker（owner 2026-12-09）。已装好的容器条目启动失败为 `{ kind: "docker", state: "not-installed" }`，显示「需要先安装 Docker」。 |
| C-2 | Docker 装了没开 | 第一次用到时 main 自己打开 Docker、等引擎就绪再启动（§4.4「Docker 没开」，owner 2026-12-09）。超过 120 秒仍没就绪：`{ kind: "docker", state: "not-running" }`，显示「需要先打开 Docker」。 |
| C-3 | 计划时钉不到摘要 | `PinError` 四种之一：`installPlan` 交回 `unavailable`，不出卡；审批档下仓库主机需要批准时，弹现有的联网审批卡。 |
| C-4 | 卡片之后标签被改到别的版本 | 提交装的是计划保留的那份钉住的包，不重新转换，所以装的就是卡上批准的摘要。没有保留的包时重新计划，`shownCovers` 发现镜像行不同，就交回 `source-changed`、再问一次。 |
| C-5 | 启动时拉取失败 | `{ kind: "download", detail }`，走现有下载失败的重试与提示。 |
| C-6 | 建网络、中继、容器或 attach 失败 | 已建的部分立即按尝试标签删除；`{ kind: "unknown", detail }`。 |
| C-7 | Code Puppy 崩溃，留下容器或网络 | 下次启动按 owner 身份清扫。 |
| C-8 | 容器自己退出 | 通道送出退出码与 stderr 尾，按尝试标签删除；现有本机连接器重启策略不变。每次重启是新尝试，带新的网络与中继。 |
| C-9 | 镜像没有 arm64 版本 | 交给 Docker 自己（Docker Desktop 用仿真运行）；不另设计。 |
| C-10 | 包的 docker 运行参数超出 `-e`、`-i`、`--rm`、`--init` | 转换时就不可表达（§4.1），不出现在可安装条目里。 |
| C-11 | 镜像自己声明了 `VOLUME` | Docker 建匿名卷（不是主机路径），删除时 `v=1` 一并删除。 |
| C-12 | 其它容器引擎（Colima、OrbStack） | **推断**：套接字若在固定候选里就能用，但它们的 `host.docker.internal` 不一定通到 Mac 的回环，容器可能上不了网；没有在本机验证。 |

**数据：** 不写新的持久数据。授权、端点记录与计划保留的包都在内存里；Docker 资源靠标签认定归属。

**必须能失败的证据。** 列的是义务：坏样本、真实入口、应拒结果。用例文件与顺序归执行计划。

| 坏样本 | 真实入口 | 必须看到 |
| --- | --- | --- |
| 已签 `localhost:P` 的连接器去连另一个正在监听的回环端口 Q | 真 `sandbox-exec` + `withLocalReach` | Q 被拒，P 通 |
| 已签套接字 S 的启动去连套接字 T | 同上 | T 被拒；P-13 已给出形状 |
| 助手的 shell 用 `curl --unix-socket` 连 Docker 套接字 | 真围栏的 shell | 连不上 |
| 由 Code Puppy 启动、可执行文件在测试 `.app` 里的监听进程（模拟助手用应用自带 Python 监听） | `appEndpoints` | 不在结果里。对照臂：同一程序用 `open` 在进程树外启动，在结果里 |
| 同标识的测试 bundle 放在围栏可写目录、在里面监听 | `appEndpoints` 与卡片名 | 不在结果里，卡片不用它的名字 |
| 应用放掉端口 P，另一个不属于该应用的进程绑上 P | 真引擎下一次工具调用 | 先重启，新授权不含 P |
| 容器条目的环境变量带 `DOCKER_HOST`、`DOCKER_CONFIG`、`PATH`；PATH 目录里放一个会写标记文件的 `docker-credential-desktop` | 真 main 启动容器 | 这些变量只出现在容器的 `Env`（inspect 可见）；标记文件始终不出现；main 没有 spawn 任何 `docker` 进程 |
| 镜像参数里写 `--privileged`、`-v /:/host` | 真 main 启动容器 | 原样作为 `Cmd` 交给镜像入口程序；inspect 显示 `Privileged: false`、无挂载 |
| 容器条目镜像只有标签，或以 `-` 开头 | 内核解码 | `invalid-definition` |
| 侧车请求的 command 第 2 个词与已安装镜像不同 | `container` 核对 | 抛 `unknown`，不启动、不跑 CLI |
| 卡片批准后同一标签指向新摘要 | 提交 | 装的是保留的批准摘要。对照臂：清空保留的包 ⇒ `source-changed` |
| 释放、停止、退出三种路径之后 | `GET /containers/json?all=1&filters=label=…attempt` 与网络列表 | 都为 0。对照臂：跳过强删 ⇒ 容器仍在运行 |
| 另一个仍在运行的 main 留下的容器 | 启动清扫 | 不删；pid 已不在的才删 |
| 容器直连 `1.1.1.1:443`、连 `host.docker.internal:<主机回环端口>` | 真 Docker、真应用启动的容器 | 都不通；经中继访问公网时，策略代理收到带本次标记的 CONNECT，依档位放行或弹卡。对照臂去掉 `Internal`，两项都通（P-12） |
| 钉摘要时 realm 指向内网地址 | `pinImage` | 策略代理按 BR-05 拒绝，`registry-unreachable` |
| 注册表样本：带 `-p`；`-e NAME={token}`（密钥）；带 `-v` 而被跳过的包；无值的 named 参数；旧记录 `pkg.version` | `convertMcpServerDefinition` | `-p` 的包没有容器条目；server.json 留 `NAME=`、只有值被脱敏；被跳过的包不留密钥需求；`--stdio` 保留；镜像补上 `:version`。fixture 取自真实 server.json（P-10 的样本与 GitHub fixture） |
| 先装连接器、后打开测试桥接应用；连接器已失败 | 真引擎 `tools()` 与下一次调用 | 工具出现，调用成功。对照臂去掉 `tools()` 那一步，工具一直不出现 |
| 两个并发使用同时发现桥接变了 | 真引擎 `connected()` | 只重启一次，两个调用都在超时内完成，不自锁 |
| 桥接连接器在侧车改过的 `XDG_STATE_HOME` 下启动 | 真启动 | 找不到连接文件；修正后能找到 |
| 跨缝检查（根因裁决 S7）：注册表形状的连接器经安装计划带 `appEndpoints` 与 `setup.addon` 装好；卡片写出应用名；助手的围栏 shell 跑插件命令，经 U-53 在围栏外装进应用的插件目录；测试应用由助手的围栏 shell（生产 profile）经 LaunchServices（`open -a` 按路径、`open -b` 按包标识）在进程树外、围栏外启动，把随机端口写进测试 HOME 的 `.local/state/<dir>/connection.json`（该 shell 写不进）；同一 shell 直接跑应用二进制仍在围栏内（桥接 socket 被拒、不写连接文件）；围栏内的连接器在侧车改道的环境下由引擎的生产连接（`McpConnection`，core `mcp/connection.ts`）启动，侧车宿主给环境与授权；只替身 npm 下载 | `app-connector-flow.test.ts`，真围栏、真原生快照、真 MCP `tools/call` | 调用经应用桥接成功。对照臂：不带 `appEndpoints` 装的连接器找得到文件、连端口 `EPERM`；状态目录按 67bc166acd（侧车改道）⇒ 找不到连接文件。`connection.ts` 去掉 reach 调用或不合并授权环境 ⇒ 本测试红 |
| `hub_create` 的 `node server.js` 声明了 `loopbackPorts` | 真启动 | 拿到授权，能连 P。对照臂（0.3.5 行为）连不上 |

**验收（owner 本机）：**

1. 用 frugal-blender-mcp 走一遍 C4：装连接器，卡片有「连接本机正在运行的 Blender」一行，插件经 U-53 装好；点 Start bridge 后，经连接器建出立方体；重开 Blender 后再调用一次，仍然成功。
2. 用 P-10 的一个 `oci` 样本走一遍 C11（需要密钥的，用 owner 现有的长期测试凭据；没有就挑不需要密钥的样本）：卡片有「用 Docker 运行」一行，`tools/list` 成功；停掉连接器、退出应用后，Docker 里没有留下这次的容器与网络。

## 6. 架构落点

| 新增/改动的代码 | 落在哪个模块 | 依赖谁 | 复用的已有权威 |
| --- | --- | --- | --- |
| `ConnectorApp`、`ConnectorContainer`、`containerCommand`、`parseImageReference`、`pinContainerImages`、`validConnectorApp`、rev 7 校验、官方配方排他键 | `packages/codepuppy-kernel/src/plugin-package.ts` | 无 | 条目文法与修订号的唯一来源（`plugin-package.ts:190,270,518`） |
| `oci` 转换 | `packages/codepuppy-kernel/src/plugin-conversion.ts` | kernel | 现有不可表达路径与 `fieldText`（`plugin-conversion.ts:456-500,526`） |
| 计划钉摘要、计划保留包、卡片行、声明校验、透传 | `packages/ui-mac/src/main/plugin-sources.ts`、`install-from-source.ts`、`src/shared/plugin-install.ts`、`codepuppy-sidecar-messages.ts`、`packages/ext/src/hub-tools.ts` | kernel | `planConvertedInstall` / `packageConnects` / `shownCovers` / `catalogPackageDigest` / `stdioIdentity`；候选字节的同一持有者与 I-15 丢弃点 |
| 卡片两行文案；Docker 两种失败文案 | `renderer/codepuppy-ui/PermissionDialog.tsx`、`renderer/extensions/connector-launch-presentation.ts`、`i18n/{zh,en}.ts` | shared | 现有 `connects` 渲染（`PermissionDialog.tsx:225,539,605`）；`dependency` 的呈现与「让助手处理」动作 |
| `LocalReach`、`withLocalReach`、`floor.reach` | `packages/ui-mac/src/main/execution-spawn-floor.ts`、`execution-host.ts` | 无新依赖 | 现有一次性令牌；取代 `withLoopbackPorts`，不另起一份 |
| 侧车判定 `reach` / `bridgeCurrent` / `container`；转交端口的接收 | `connector-launch-sidecar.ts`、`sidecar.ts`（`receive` 多传 `event.ports`） | util | `launchesAsDeclared`、请求通道 |
| 应用端点；bundle 读法 | `packages/ui-mac/src/main/` 新模块 `app-endpoints.ts`、`app-bundles.ts`（`editor-apps.ts` 改用后者） | node 内置、围栏原生模块、`process-fence-profile` | `editor-apps.ts:23-50` 的 bundle 读法（搬过去，不复制）；`processFenceRulesCover` |
| 监听进程快照 `listeningProcesses()` | `native/codepuppy-fence/`（同一个 `.node`） | libproc | `package_manager.c:222-258` 的进程身份与父链读法 |
| Docker 判断、钉摘要、建容器、代理 stdio、释放、退出清理、启动清扫 | 新模块 `packages/ui-mac/src/main/container-connectors.ts`；`connector-launch-host.ts` 分派；main `index.ts` 的 `before-quit` 与启动 | node `http`、Electron `MessageChannelMain` / `session` / `net`、`network-egress-proxy` | `startEgressPolicyProxy` 的专用监听（选项改名 `declared`，两处调用方）；`electronMainOutboundFetch`；`beginEgress` 的归属；`packageManagerProcessIdentity` 的进程身份 |
| 宿主契约与请求 | `packages/util/src/codepuppy-connector-launch.ts` | 无 | `ConnectorLaunchHost` / `ConnectorLaunchHostRequest` / `ConnectorLaunchFailure` / `PreparedLaunch` |
| 容器启动分派、授权一处签发、通道传输、桥接原地重启 | `packages/core/src/mcp/connection.ts`、`client.ts`、`index.ts`、`codepuppy-connector-launch.ts`（删掉 `:211` 那一处） | util | `McpSocketClient.make`（`socket-client.ts:33`）；`index.ts:1302-1311` 的原地重启 |

- **新模块：**
  - `app-endpoints.ts`：回答「这个应用此刻开着哪些本机端点」。
  - `app-bundles.ts`：回答「这个 bundle 是谁、叫什么、装在哪」，供 C4 和编辑器选择共用。
  - `container-connectors.ts`：持有 Docker Engine API 的唯一调用者、钉摘要和一次尝试的容器资源。
  - 现有模块里没有这些职责的归属，放进 `connector-launch-host.ts` 会让它从「转发请求」变成「做事」。实现提交时同步在 `docs/architecture/modules.md` 补三行。
- **架构约束：**
  - **K2：** 应用标识校验、bundle 读法、端点授权渲染、授权签发点、Docker 判断、Engine API 调用、容器规格，各只有一处实现。`withLoopbackPorts`、`connectorLoopback`、`codepuppy-connector-launch.ts:211` 的签发都被取代，不留双份。不触碰已知偏离表里的任何一行。
  - **北极星守卫：** 只改已接管或自有文件。`connection.ts`、`client.ts`、`index.ts` 都在排除表（P-29）。
- **工程标准 §6：** 契约按「一次启动在这台 Mac 上可连的东西」命名。应用端点与容器是它的两种取值，固定端口这种原有取值并入同一形状。没有引入调用方选择的上限。
- **对 SPEC-tool-network-egress 的影响：**
  - **AC-01（受围栏单元只出到策略代理）：** 仍然成立。连接器容器只能经中继到策略代理（P-12、P-21）；钉摘要的请求也经策略代理（P-22、P-23）。
  - **Docker 套接字：** 只有 main 用，不给任何围栏内进程。
  - **Docker 拉镜像：** 由 main 发起、Docker 守护进程按摘要去取，与 brew 下载同属「装软件」，不经代理。
- **被否决的替代：**
  - **用可信 docker CLI 跑（v1）：** 包的变量能盖掉 CLI 的控制变量；会加载用户的凭据助手；参数能注入标志（编排者裁决 1）。
  - **只用内部网络、代理变量直接指向主机：** Docker Desktop 上从内部网络到不了主机（P-12 实测）。
  - **socat、nginx stream、node 单行转发做中继：** 官方镜像里没有 socat；nginx 能做但要先写配置文件、镜像约 67 MB；node 镜像 200 MB 以上。alpine 自带的 busybox `nc -lk -e` 已实测能并发（P-21）。
  - **每个 main 一个共享中继，接到每次尝试的网络上：** 容器少几个，但释放要处理共用状态。按尝试建，删的单位就是标签。
  - **让守护进程解析摘要（`GET /distribution/{name}/json`）：** 守护进程直连镜像仓库，不经策略代理，BR-05 管不到（编排者裁决 2）。
  - **从 `~/.docker` 的上下文或 `DOCKER_HOST` 找套接字：** 编排者裁决 1 不读这些；固定候选覆盖 Docker Desktop。
  - **按进程名或 bundle 文件名认应用：** 能伪造；改用不可被围栏写的 bundle 里的标识。
  - **每次核对起一个 `lsof` 子进程：** 也合裁决，但父链与进程出生时间要再查一次，不是一次读完。libproc 在现有原生模块里一次读完。
  - **桥接变化时 `replaceServer`：** 持锁时调用会自锁（P-14）。
  - **持续轮询应用端点：** 常驻开销。使用前核对已经够了。
  - **卡片显示包里写的应用名：** 能写成别的应用（Codex major、Gemini 3）。
- **安全面：**
  - **威胁边界：** 连接器进程、容器里的代码、包的所有字段、围栏内的一切进程都不可信。需要维持的不变量：
    1. 只有 main 连 Docker 套接字；套接字路径及其父目录不在围栏写集里，围栏内也不能绑定本机套接字；
    2. 容器规格只由 main 按计划保留的已安装条目组出：钉住的镜像；`Cmd` 为条目参数；`Env` 为条目变量加 main 的代理变量；`HostConfig` 固定；
    3. 连接器容器没有主机挂载、没有特权、不发布端口、只在本次尝试的内部网络上；
    4. 应用端点只来自不在 Code Puppy 进程树里、可执行文件位于不可被围栏写的、标识相符的 bundle 内的进程，每次启动与每次使用前各取一次快照；
    5. 助手自己的命令一律不带这些授权，令牌一次性并绑定确切 argv。
  - **残余风险：** 见 §4.4 C4 的三条。另外：
    - Docker 守护进程本身由用户安装、对本机有高权限；有 Docker 权限的程序能看到容器里的密钥（`inspect`），而围栏内进程连不上 Docker；
    - 拉取在守护进程一侧解析域名，钉摘要与拉取之间被改指向内网时，守护进程会去那里取这个摘要（只是一次按摘要的读取，内容对不上摘要会被拒）；
    - 镜像内容本身不可信，但已被关在无挂载、只经代理出网的容器里。

## 8. 拆分决定

| 产出方(仓/负责) | 产出与 AC/设计小节 | 消费的契约 | 开工依赖 | 集成/验收依赖 |
| --- | --- | --- | --- | --- |
| alpha-code（实现会话） | §4 全部：kernel 0.0.5 / rev 7 及其 tarball、转换、安装计划与卡片、围栏、原生快照、main 两类新模块、引擎 | 本设计 §4 | owner 批准本设计 | owner 本机 0.3.6 验收（§5 验收） |
| codepuppy-plugins（core-skills plugin-helper 下一版） | 「操作桌面应用」第 1、3 步：<br>- 端口每次不同、靠连接文件或套接字找应用的候选，按 README 写明是哪个应用后，用 `appEndpoints { bundleId }` 安装，不再排除；<br>- 候选带 `container` 时，按搜索结果的 `docker` 状态处理（owner 2026-12-09）：`not-installed` ⇒ 这台 Mac 跑不了，换别的候选；`not-running` 与 `ready` ⇒ 照常安装（应用会在第一次用到时自己打开 Docker）；不在对话里问用户；<br>- 内置 kernel 换为 0.0.5 | §4.2 的 `ConnectorDeclarationV1.appEndpoints`、`CandidateV1.container`、`SourceSearchResultV1.docker` | alpha-code §4.1–4.2 冻结；第 1 问已定（2026-12-09） | 同一版 0.3.6 实机重放 |
| alpha-web（目录） | 本次 AC 不需要改。目录里第一次出现 rev 7 条目时，再把 `release-manifest.json` 的 kernel tarball 换成 0.0.5、`kernelRevision` 改为 7 | §4.1 | — | — |

## 9. 回滚

不适用。没有数据迁移，也没有不可逆的数据变化。

## 10. 裁决与审查结论

| 送审前裁决（v1，`0d2a9c97bc`） | 现状 |
| --- | --- |
| C4 的授权 = 卡上那个应用此刻开着的本机端点，每次启动现查，每次使用前核对，不一致就重启 | 保留；应用改按 bundle identifier 认，排除 Code Puppy 进程树，核对改为原子快照，重启改为原地重启（编排者裁决 5、6） |
| C4 不需要连接文件的读授权 | 保留（P-04）；`XDG_STATE_HOME` 改用 main 的值（P-07）；根因裁决 S1 起对每个本机连接器都如此 |
| C11 的授权 = Docker 套接字，只给可信 CLI 的一次固定参数启动 | **作废**：不运行 CLI，main 经 Engine API 按固定规格建容器（编排者裁决 1） |
| 容器出网走中继到既有策略代理 | 保留并冻结为 alpine busybox `nc`，已实测（编排者裁决 4，P-21） |
| 只给包运行器签授权的路径扩到容器启动 | **改为**：授权在 `connection.ts` 一处签发，包运行器与原生命令都覆盖；容器不经这条路（Gemini 11.4） |
| Docker 不可用时默认换别的连接器 | **改为**：A/B/C 中立地交 owner 定，本设计不设默认（编排者裁决 8）。**owner 2026-12-09 定为**：装了没开由应用打开并等待；没装就换别的候选，不替用户装 |
| 内核 revision 6 → 7，`@codepuppy/kernel` 0.0.4 → 0.0.5 | 保留 |

**第 1 轮编排者裁决**（2026-12-08，转述，先于审查方建议执行）：

1. C11 去掉 docker CLI，main 直连 Engine API，按固定规格建容器，代理 attach 流做 stdio，不加载用户的 `~/.docker` 配置、凭据助手与 CLI 插件。
2. 摘要经策略代理解析；计划带着钉住的包，提交不再转换；修好 Gemini 11 四处，容器身份 = 去掉摘要的镜像。
3. 释放、停止、退出时按标签强删本次尝试的容器，再删中继与网络。
4. 冻结中继的具体做法并写明验证了什么；能更简单就更简单。
5. C4 绑 bundle identifier，卡片名从装好的 bundle 读；排除 Code Puppy 的子孙进程；每次连接一次原子快照；残余风险如实写。
6. 修掉 `connected()` / `replaceServer` 自锁；应用后开不永久短路；`XDG_STATE_HOME` 透传。
7. 按真实注册表记录修正转换。
8. 去掉「只要公开镜像」与「拒绝带变量的镜像参数」，除非正确性需要；没人碰到的上限作为健壮性边界写明；Docker 没开交 owner 中立三选；错误契约分清「装了没开」。

| 轮/审查版本与范围 | 审计方 | finding 及处置 | 改了什么/验证证据 | 没改的及去向 |
| --- | --- | --- | --- | --- |
| R1 / `0d2a9c97bc` 全文 | Codex gpt-6.1-sol（只读），BLOCK | blocker 地址快照证明不了归属（助手可用 Blender 自带 python 监听、查询与启动之间被抢占）→ 裁决 5 修；major 卡片名与 bundle 不符 → 裁决 5 消解（无名字字段）；major 容器授权丢字面环境核对、变量盖 CLI 环境 → 裁决 1 消解，字面核对保留；major 钉住的镜像不进提交 → 裁决 2 修；major 释放不删容器 → 裁决 3 修；minor 错误契约分不清「没开」→ 修；RESTRICTION-PROPOSAL：64 项 / 4096 字符上限删除，带变量参数改为支持，「只要公开镜像」不再作为规则，「Docker 没开默认换候选」改为中立三选 | §4.1–§4.4、§5；P-18–P-22 实测 | 限制类提议的去向见交回报告的「待 owner 事项」，不进本设计 |
| R1 / `0d2a9c97bc` 全文 | Gemini 4 Carbon（只读），BLOCK | 1、2、7 → 裁决 1 消解（§4.4 表）；3 → 裁决 5 修；4 → 裁决 2 修；5 → 裁决 6 修；6 → 裁决 3 修（`Init`、尝试标签、强删、退出清理）；8 → 裁决 2 修；9 → 裁决 7 修；10 → 裁决 4 冻结（未用 `host-gateway`，见 C-12）；11 → 四处都修；12 → 修（main 的值，侧车不另存）；13、14 → 修；ARCH-NOTE 原子快照 → 采纳 libproc；ARCH-NOTE 转换器写死 `KERNEL_REVISION` → 不改 | 同上；P-10 更正 | 转换器修订号：客户端转换出的包由同一版本读，alpha-web 在出现 rev 7 条目前不换 tarball（§8），不需要为旧客户端改写法 |

**实现期修订（编排者 2026-12-09 根因裁决，0.3.6 重出包）：** 两份只读根因分析单次吸收后的裁决。S1 改 P-07、B-3、§4.4 的 `reach` 与 main 一侧第 4 步、`AppEndpointsV1`（去掉 `stateHome`）；S4 改 P-02；S7 补 §5 一行证据。C4 已批的能力（随机端口、连接文件、`appEndpoints`）不变。

**留档**

| 提议 | 实际影响或未核实点 | 为什么现在不做 | 什么情况再看 |
| --- | --- | --- | --- |
| npm/pypi 注册表包的 `packageArguments` 同样被丢掉（P-06） | 某些 npm/pypi 连接器可能少了必需参数；未量化 | 不在 C4/C11 范围 | 出现一个因此跑不起来的真实候选 |
| 桥接监听在应用 bundle 之外的进程上（B-4） | 零已知样本 | 没有样本就不设计 | 出现第一个真实样本 |
| 非 Docker Desktop 引擎的主机可达（C-12） | 未在本机验证 | owner 用的是 Docker Desktop | 出现用其它引擎的用户 |
