---
id: DESIGN-connector-local-reach
title: 本机连接器连应用桥接与容器连接器 技术设计
summary: alpha-code#2000（0.3.6）——两类今天跑不起来的本机连接器：经随机端口、连接文件或本机套接字找应用的桥接（C4），与只发布容器镜像的连接器（C11）。内核 revision 7 新增 appEndpoints 与 container；围栏把 U-52 的端口授权扩成「本次启动可连的本机端点」（端口 + 套接字），应用端点在启动时现查、每次使用前核对，变了就重启连接器；容器由应用用可信 Docker CLI 按固定参数运行，镜像在安装计划里钉住摘要，出网经中继走既有策略代理；卡片各一行。
kind: tech-design
status: draft
spec: ""            # 没有独立规格：用户可见的只有安装卡片上的一行字，沿 U-52 已批的卡片形式；owner 按本设计顶部的一页说明审批（brief：owner 先审方案再实现）
spec_version: ""
issue: impharaon/alpha-code#2000
review:
  rounds: 0
  reviewed_sha: ""
  verdict: ""       # 待：owner 审批 + 双模型对抗审查（安全边界，delivery-review §2/§6）
owners: [owner]
last_reviewed: 2026-12-08
---

# DESIGN-connector-local-reach｜本机连接器连应用桥接与容器连接器 技术设计

## 给 owner 的一页说明

**这次做什么。** 让 Code Puppy 能用两类现在用不了的连接器：

1. **连正在运行的应用，但应用每次换端口的。** 例：Blender 的 frugal-blender-mcp 插件每次启动换一个端口，把端口写进一个小文件；Chrome 让连接器读一个文件找到它。今天连接器找得到文件，却被拦着连不上。
2. **只以 Docker 容器发布的连接器。** 今天装得上，启动就失败。

**用户看到什么。** 只有安装卡片上多一行字，没有新步骤、新按钮、新设置。卡片本来就要弹，批准一次就行：

- 第 1 类：「它会连接本机正在运行的 Blender」
- 第 2 类：「它会用 Docker 运行 docker.io/aliengiraffe/spotdb:0.1.0」

**新放开的权限。** 只给这一个连接器，而且只在它按安装时的原样启动时才给。助手自己跑的命令照旧连不上：

1. **第 1 类：** 能连这台 Mac 上卡片写的那个应用此刻开着的端口和连接口，别的程序开的不行。应用重开换了端口，下次用到时连接器自动重启，拿到新端口，用户不用做什么。
2. **第 2 类：** 能用你的 Docker 运行卡片写的那一个容器，而且固定为你批准时的那一版：之后作者改了同名版本，也不会换成新的。容器：
   - 读写不了你的文件；
   - 连不到这台 Mac 上的其它程序，也连不到你家里或公司的局域网；
   - 上网和其它连接器一样，按本应用的联网规则走（自动档直接放行并记一笔，请求审批档弹卡片）。

**没有放开的。** 容器不能挂你的文件夹、不能用特权模式、不能把端口开给外面。连接器作者要求这些的，在这台 Mac 上就不算可用，助手换下一个，不来问你。

**缺东西时。**
- **应用没装：** 照 0.3.5 已有的做法用 brew 装（首次弹「装软件」卡）。
- **应用没开，或桥接没点开：** 连接器照常装好；助手按惯例只告诉你最后一步（例如「在 Blender 里点 Start bridge」），你点完它自己就能连上。
- **没装 Docker，或装了没开：** 这类候选标为这台 Mac 现在跑不了，助手换别的；没有别的就如实告诉你需要 Docker。应用不替你装、也不替你打开 Docker（见下面要你定的第 1 条）。

**实测数字。**
- **Docker（2026-12-08，这台 Mac，Docker Desktop 29.2.1）：** 按今天的转换方式直接跑容器，容器能直接上网，也能连这台 Mac 上所有只对本机开放的服务。这就是本设计要给容器加一层中继的原因。加了中继以后，容器只能经由本应用的联网代理出去，实测通过。
- **官方 MCP 注册表：** 只发布容器镜像、以本机方式运行的连接器很少。读了前 20,000 条记录（没读完），只有 7 个，细看的两个都要填云服务的密钥。今天会用到第 2 类的人不多，主要的价值在第 1 类。

**要你定的（不阻断实现，可以先按默认做）。**
1. **这台 Mac 没有可用的 Docker 时，要不要由应用替你准备？**
   - **A（本设计的默认）：** 不准备，换别的连接器。
   - **B：** Docker 装了但没开时，替你打开。代价：Docker 会一直开着。这台 Mac 上实测开着时约占 3 GB 内存（当时跑着 1 个容器）；打开要等一会儿，具体多久没量过。
   - **C：** 没装时也替你装。代价：Docker Desktop 第一次打开要你点同意条款、输系统密码，这就多出你要做的步骤。
2. **两行卡片文字是否就这样写**（见上「用户看到什么」）。

## 1. 基线

- **Spec：** 无独立规格。用户可见的变化只有安装卡片上的一行字，沿用已批准的 U-52 卡片形式。
- **授权：**
  - owner 对「第 4 类 / 第 12 类要不要新开放行」选「要支持，先出方案，纳入 0.3.6」。这句原话由编排会话转来，截至 alpha-work `5b52416` 和 #2000 评论 7538821714，尚未登记进 intents，待编排者补录原话。
  - owner 规则：通用做法，应用名只出现在数据里。
  - owner 审完本设计再开始实现。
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
- **背景：** `/tmp/cp-findings/scenario-classes.md` C4、C11 两节（本机文件，读于 alpha-code v0.3.5 `6a7c948ce5`）；实机证据 `/tmp/cp-verify/window-035/blender/`。
- **覆盖：** C4，经随机端口、连接文件或本机套接字找应用的桥接；C11，注册表 `oci` 包。C3 固定端口（rev 6 `loopbackPorts`）不变，只把它的授权形状并进统一的「本次启动可连的本机端点」。

## 2. 地面真相

版本：alpha-code `origin/alpha` `6a7c948ce5`（v0.3.5）。「实测」为本次在本机运行所得；「推断」为只读代码、未运行。

| 编号 | 事实 | 证据 |
| --- | --- | --- |
| P-01 | 端口授权按一次启动签发：令牌绑定确切命令与参数哈希，只用一次；profile 上加 `(allow network-outbound (remote ip "localhost:<port>"))`，其余规则不变。 | `packages/ui-mac/src/main/execution-spawn-floor.ts:13-16,34-38,61-76,245-255` |
| P-02 | 授权只给已安装、已启用、按条目字面原样启动的条目；条目的 command 或 environment 含绑定（密钥、选项）时不给。 | `connector-launch-sidecar.ts:34-62` |
| P-03 | 授权只在包运行器（npx/uvx）的准备路径里签发；原生命令（如 `docker`）不经准备，拿不到授权。 | `packages/core/src/mcp/codepuppy-connector-launch.ts:209-212`；`codepuppy-local-launch.ts:8-11,36-52` |
| P-04 | 围栏 `(allow default)`，读文件不拦，只拦应用自己的凭据存放点；`(deny network*)` 连本机套接字的连接也一起拦。 | `process-fence-profile.ts:404-436,509-516`；`(deny network*)` 的注释 `:30-32` |
| P-05 | 安装计划把转换后的包、声明、摘要绑在一起；卡片主题 `connects` 由 `packageConnects` 算出；`shownCovers` 拒绝任何卡上没写的放行。 | `plugin-sources.ts:138-163,178-187,584-646`；`shared/plugin-install.ts:5-21` |
| P-06 | 注册表 `oci` 转换为 `docker run -i --rm <runtimeArguments 原样> <identifier>`，镜像用标签，不钉摘要。`environmentVariables` 只设在 docker CLI 进程上，**不会进入容器**。`packageArguments` 被丢掉。 | `packages/codepuppy-kernel/src/plugin-conversion.ts:509-525` |
| P-07 | 引擎进程把 `XDG_DATA_HOME`、`XDG_CACHE_HOME`、`XDG_STATE_HOME` 改成应用自己的目录，所有子进程继承；连接器启动器只把 `XDG_CACHE_HOME`、`XDG_DATA_HOME` 再改到运行根，`XDG_STATE_HOME` 仍指向应用目录。 | `sidecar.ts:351-358`；`connector-launchers.ts:131`；`engine-paths.ts:46` |
| P-08 | frugal-blender-mcp 的插件在 Blender 自己的进程里监听 `127.0.0.1:0`，把端口写进 `connection-<Blender pid>.json`。该文件放在 `$LOCALAPPDATA`、`$XDG_STATE_HOME` 或 `~/.local/state` 下的 `blender-compact-mcp/` 里，取第一个有值的。**推断**：连接器一端同一项目、同一查找规则（连接器源码不在本机缓存，未读）。所以在 P-07 下，它会去应用的目录找，找不到文件。 | 已装插件 `~/Library/Application Support/Blender/5.3/scripts/addons/compact_blender/transport.py:18-27,37-57`；0.3.5 实机窗口端口 63125 |
| P-09 | W21 允许围栏内命令写 `/opt/homebrew/bin`、`/usr/local/bin` 等全局安装目录，按 PATH 找到的 `docker` 可能是助手自己放的。现成的权威是 `processFenceRulesCover`：main 用它拒绝可被围栏写的程序路径，Homebrew 已在用。 | `process-fence-profile.ts:339-342,625`；`homebrew-installation.ts:15-25` |
| P-10 | **实测** 官方 MCP 注册表（`registry.modelcontextprotocol.io/v0.1/servers`，2026-12-08），分页读到 200 页上限，**未扫完**：<br>- 前 20,000 条版本记录里，191 条带 `oci` 包；<br>- 其中只有 `oci`、stdio、无远端的 35 条，属于 7 个不同的连接器。<br>真实样本：<br>- `ai.aliengiraffe/spotdb`：`docker.io/aliengiraffe/spotdb:0.1.0`，环境变量 `X-API-Key` 为密钥；<br>- `ai.apithreshold/apithreshold`：`ghcr.io/apithreshold/apithreshold:0.1.0`，`packageArguments` = `serve --transport stdio`，三个密钥变量；<br>- `ai.haymon/database`、`ai.dinglebear/soma`。<br>`runtimeArguments` 在这些样本里只出现过 `--env`（2 次）和重复写的 `-i`、`--rm`（各 1 次）。唯一带 `-p`、`-v` 的样本是 streamable-http，转换器本来就跳过。 | 本次查询；分页读取 |
| P-11 | **实测** 本机 Docker Desktop 29.2.1，`desktop-linux` 上下文，端点 `unix:///Users/tide/.docker/run/docker.sock`，`/var/run/docker.sock` 是指向它的符号链接；CLI `/usr/local/bin/docker` → `/Applications/Docker.app/Contents/Resources/bin/docker`。 | `docker version`、`docker context ls`、`ls -l` |
| P-12 | **实测** 容器网络（同一台机，`node:22-bookworm`，主机回环临时监听）：<br>- **默认 bridge：** 连 `host.docker.internal:<主机回环端口>` OPEN；直连 `1.1.1.1:443` OPEN。<br>- **`--internal` 或 `--network none`：** 两项都不通（`EAI_AGAIN` / `ENETUNREACH`）。<br>- **连接器在 `--internal` 网、中继同时接 `--internal` 与默认 bridge、转发到主机回环端口：** 经中继取到 `HTTP/1.0 200 OK`；直连外网 `ENETUNREACH`；直连主机 `EAI_AGAIN`。<br>探针网络与容器已删除。 | 本次 `docker run` 三组探针 |
| P-13 | **实测** `sandbox-exec`，profile `(deny network*)`，跑真实 docker CLI：<br>- 无套接字规则：`permission denied`；<br>- 加 `(allow network-outbound (remote unix-socket (path-literal "<实路径>")))`：通（`server 29.2.1`）；<br>- 经符号链接 `/var/run/docker.sock` 访问：也通，即按解析后的路径匹配；<br>- 规则写另一个路径：仍 `permission denied`。 | 本次 `/usr/bin/sandbox-exec` 四组探针 |
| P-14 | 引擎每次使用一个 MCP 服务前都经过 `connected()` → `firstUse()`；`replaceServer` 释放旧条目，建一个新条目，等首次使用再启动。 | `packages/core/src/mcp/index.ts:436-441,1067-1093` |
| P-15 | main 回答侧车的启动请求，统一在 `connector-launch-host.ts:118-124` 按 `operation` 分派。启动失败已有 `{ kind: "dependency"; program }` 一类。 | `connector-launch-host.ts:118-128`；`packages/util/src/codepuppy-connector-launch.ts:473-476` 与 `ConnectorLaunchFailure` |
| P-16 | 内核 revision 6；alpha-web 目录与 codepuppy-plugins 都内置 `codepuppy-kernel-0.0.4.tgz`。 | `plugin-package.ts:190,270-272`；alpha-web `4657634` `catalog-src/first-party/release-manifest.json:10-12`；codepuppy-plugins `439bb89` `package.json:18` |
| P-17 | plugin-helper（core-skills 1.3.1）第 1、3 步：选连接器、`loopbackPorts` 声明；hub 的声明校验在 `connectorDeclarationOf`。 | codepuppy-plugins `packages/core-skills/skills/plugin-helper/SKILL.md` 「操作桌面应用」；`codepuppy-sidecar-messages.ts:180-185`；`packages/ext/src/hub-tools.ts:94-100` |

## 4. 接口契约

所有新增契约都按领域概念命名：「连接器这次启动在这台 Mac 上可连的东西」，统称 local reach。本次的两个情形，作为它的类型化取值：

- 某个应用此刻开着的端点；
- 一个钉住摘要的容器镜像。

没有新增选项、上限或配置键。

### 4.1 内核 revision 7（`packages/codepuppy-kernel`，`@codepuppy/kernel` 0.0.5）

```ts
// src/plugin-package.ts
export const KERNEL_REVISION = 7

/** Revision 7：这台 Mac 上的一个应用。`name` 上卡片；`bundle` 认应用（规则与 ConnectorSetup.app.bundle 同一校验）。 */
export type ConnectorApp = { name: string; bundle: string }

/**
 * Revision 7：这个连接器就是这一个容器镜像，由应用用用户自己的 Docker 运行。
 * `image`：`<仓库>[:<标签>]@sha256:<64 位小写十六进制>`。解码只认钉住摘要的引用；安装计划负责钉（§4.2）。
 * `args`：镜像之后的字面参数（镜像自己的启动参数）。
 */
export type ConnectorContainer = { image: string; args?: string[] }

// stdio MCP 条目（Entry 的 kind:"mcp", transport:"stdio" 分支）新增：
/** Revision 7：连接器自己的进程可连 `appEndpoints` 这个应用此刻开着的本机端口与本机套接字（启动时现查）。 */
appEndpoints?: ConnectorApp
/** Revision 7：见 ConnectorContainer。有它时 `command` 必须等于 containerCommand(...)。 */
container?: ConnectorContainer

/** 容器条目唯一合法的 command。环境变量名按码位升序，每个一对 `-e NAME`。解码、转换、授权判定三处共用（K2）。 */
export function containerCommand(container: ConnectorContainer, environmentNames: readonly string[]): string[]
// = ["docker", "run", "-i", "--rm", ...sorted.flatMap(n => ["-e", n]), container.image, ...(container.args ?? [])]

/** 把转换出的未钉住镜像换成 `pins` 给的摘要并重算 command。纯函数；`pins` 缺某个镜像 ⇒ 抛 Error("container image not pinned")。 */
export function pinContainerImages(pkg: PluginPackageV2, pins: ReadonlyMap<string, `sha256:${string}`>): PluginPackageV2

/** 包解码之外的读者用（hub 声明、搜索候选）；不抛。 */
export function validConnectorApp(value: unknown): value is ConnectorApp
```

| 规则 | 内容 |
| --- | --- |
| `appEndpoints` | 只有 `name`、`bundle` 两键。`name` 是一行纯文本，不超过 80 字符。`bundle` 用 `setup.app.bundle` 的同一正则 `/^[^./\\\u0000-\u001f][^/\\\u0000-\u001f]{0,250}\.app$/`。`connectorSetup` 里的 app 校验抽成一个函数，两处共用。可以与 `loopbackPorts`、`setup` 同时出现。 |
| `container` | 只有 `image`、`args` 两键。`image` 必须是带 `@sha256:<64hex>` 的 OCI 引用。`args` 每项是一行纯文本，不超过 4096 字符，总共不超过 64 项。有 `container` 时：<br>- `command` 的每个词都是字面量，且等于 `containerCommand(container, Object.keys(environment))`；<br>- `environment` 的变量名匹配 `/^[^=\s\u0000-\u001f]{1,256}$/`（真实样本有 `X-API-Key`），值可以是任意 Text（密钥绑定也行，值只进容器）；<br>- `loopbackPorts`、`appEndpoints`、`setup`、`cwd`、`floatingVersion`、`forwardEnvironment`、`officialRecipe` 都不得出现。<br>违反即 `invalid-definition`。 |
| `requiredKernelRevision` | 任一 stdio 条目带 `appEndpoints` 或 `container` 时为 7，排在现有 6 的判断之前。 |

**转换器**（`convertMcpServerDefinition` 的 `oci` 分支，取代 P-06 的原样拼接）：

- `runtimeArguments`：
  - named `-e` / `--env`，值为 `NAME=VALUE`（VALUE 可带 `{变量}`）或 `NAME`，转进 `environment[NAME]`。
  - `-i`、`--interactive`、`--rm` 规范形里本来就有，丢弃。真实样本里有重复写的（P-10）。
  - 其余任何 runtime 参数（`-v`、`--mount`、`--privileged`、`--cap-add`、`--device`、`-p`、`--network`、`--pid`、`--ipc`、`--userns`、`--security-opt`、`--env-file`、`--volumes-from`、`--add-host` 等）都让这个包不可表达：`continue`，与现有不可表达的包同一路径。最终没有条目时，沿用 `Registry definition has no expressible MCP connection`。
- `environmentVariables`：照旧转进 `environment`，并通过 `containerCommand` 得到 `-e NAME`。这样变量会进入容器，修正 P-06 后半句。
- `packageArguments`：
  - positional 字面值，或 named 加字面值，进 `container.args`；
  - 带变量或密钥的参数，不可表达。
- 产出：`container: { image: identifier（原样，可能是标签）, args }`，`command = containerCommand(...)`。这份转换结果**未钉住**：搜索可以用，解码不收，安装前必须经 `pinContainerImages`。

### 4.2 安装计划与卡片（`packages/ui-mac`）

```ts
// src/shared/plugin-install.ts
export type ConnectorDeclarationV1 = { loopbackPorts?: number[]; setup?: ConnectorSetup; appEndpoints?: ConnectorApp }

/** 卡上一行：这次安装放行某个本机连接器在这台 Mac 上可连的东西。 */
export type InstallConnectsV1 =
  | { kind: "ports"; name: string; ports: number[] }        // rev 6 loopbackPorts（原有那一行）
  | { kind: "app"; name: string; bundle: string }           // rev 7 appEndpoints
  | { kind: "container"; name: string; image: string }      // rev 7 container；image 为钉住的完整引用

// src/main/plugin-sources.ts
export type DockerStateV1 = "ready" | "not-installed" | "not-running"
// CandidateV1 新增（来自 candidateRuntime，与 setup / loopbackPorts 同法）：
appEndpoints?: ConnectorApp
container?: { image: string }           // 搜索时未钉住
// SourceSearchResultV1 新增：任一候选带 container 时才给，取自 main 的同一个 dockerState()
docker?: DockerStateV1
// InstallPlanReads 新增：
pinImage(reference: string): Promise<`sha256:${string}`>
```

- **`planConvertedInstall`：** 在 `declareConnector` 与 `catalogPackageDigest` 之前，对包里每个未钉住的 `container.image` 调 `reads.pinImage`，再调 `pinContainerImages`。之后的声明、摘要、`referenceDigest` 都建立在钉住的包上（卡 = 摘要 = 安装）。`pinImage` 失败时，`installPlan` 交回 `{ ok: false, code: "unavailable" }`，现有路径，助手换下一个。
- **`pinImage`**（main，经 `createPluginSources` 现有的 `deps.fetch`）：
  - 按 OCI distribution 协议：`GET /v2/<仓库>/manifests/<标签>`，Accept 取 OCI index、OCI manifest、Docker manifest list、Docker manifest v2；匿名 Bearer token 按 `WWW-Authenticate` 取；`docker.io` 映射到 `registry-1.docker.io`。
  - 摘要 = 返回字节的 sha256；带 `Docker-Content-Digest` 头时必须相等，否则失败。
  - 引用里已有 `@sha256:` 时直接用，不再查询。
  - 只取公开镜像，不读用户的 Docker 凭据。
- **`packageConnects`：** 每个本机连接器按其字段各出一行，名称规则沿用原函数：
  - `loopbackPorts` → `ports` 行；
  - `appEndpoints` → `{ kind: "app", name: appEndpoints.name, bundle }`；
  - `container` → `{ kind: "container", name, image }`。
- **`shownCovers`：** 每条放行行，卡上都要有一条同种行覆盖：
  - `ports`：沿用原规则（同名，端口为子集）；
  - `app`：`name` 与 `bundle` 都相等；
  - `container`：`image` 逐字相等。
- **`declareConnector` 与 `connectorDeclarationOf`：** 接受 `appEndpoints`，用内核 `validConnectorApp` 校验，不另写一份。hub 的 `INVALID_CONNECTOR` 文案与工具入参 schema 同步加上 `appEndpoints { name, bundle like Name.app }`。
- **卡片**（`PermissionDialog.tsx` 按 `kind` 选文案；`name`、`image` 照旧经文案插值，显示时 `image` 去掉 `@sha256:…`）：

| i18n 键 | zh | en |
| --- | --- | --- |
| `codepuppy.permission.installConnects`（原有，`ports` 行） | 它会连接本机的 {{name}}（端口 {{ports}}） | It will connect to {{name}} on this Mac (port {{ports}}) |
| `codepuppy.permission.installConnectsApp` | 它会连接本机正在运行的 {{name}} | It will connect to {{name}} while it runs on this Mac |
| `codepuppy.permission.installRunsContainer` | 它会用 Docker 运行 {{image}} | It will run {{image}} in Docker |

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
- **调用方责任：** 套接字传解析后的实路径，因为 P-13 证明匹配按解析后的路径。
- **令牌语义不变：** 一次性；`command` 与参数哈希都要相等；PTY 不接受。

### 4.4 启动：侧车宿主、main 与引擎

```ts
// packages/util/src/codepuppy-connector-launch.ts —— ConnectorLaunchHost（取代 loopback）
export type LocalReachGrant = { environment: Record<string, string>; revoke(): void }
/**
 * 这次启动 `launch`（只用一次）的授权：条目声明的 loopbackPorts，加上 appEndpoints 那个应用此刻开着的端点。
 * 判定沿用 launchesAsDeclared（P-02）。两者皆空 ⇒ undefined。带 appEndpoints 时，environment 同时给
 * XDG_STATE_HOME = 用户自己的值（main 保留的原始值；没有则为 <HOME>/.local/state），见 §5 B-3。
 */
reach?(identity: LaunchIdentity, requested: ConnectorLaunchRequest, launch: readonly [string, ...string[]]): Promise<LocalReachGrant | undefined>
/** 这次尝试拿到的应用端点仍等于该应用此刻开着的端点 ⇒ true；没拿过应用端点 ⇒ true（侧车本地判，不问 main）。 */
bridgeCurrent?(identity: LaunchIdentity): Promise<boolean>
/**
 * 已安装、已启用、按字面原样启动的容器条目的准备好的启动；不是这样的条目 ⇒ undefined（按原生命令照旧在围栏里跑）。
 * 判定：command 逐字等于条目的 command；requested.environment 的变量名 ⊆ 条目变量名 ∪ 转发名 ∪ 应用变量（值可以是绑定，只进容器）。
 */
container?(identity: LaunchIdentity, requested: ConnectorLaunchRequest): Promise<{ launch: PreparedLaunch; release(): void } | undefined>

export type PreparedLaunch = { runner: PackageRunner | "container"; key: string; command: [string, ...string[]]; cwd: string; environment: Record<string, string> }

export type ConnectorLaunchHostRequest =
  | { operation: "resolve-assets" }
  | { operation: "runtime-dependencies"; identity: LaunchIdentity }
  | { operation: "begin-egress"; identity: LaunchIdentity }
  | { operation: "app-endpoints"; identity: LaunchIdentity; app: ConnectorApp }        // → AppEndpointsV1
  | { operation: "container-prepare"; identity: LaunchIdentity; image: string }        // → ContainerHostV1
// ConnectorLaunchSidecarMessage 新增：{ type: "codepuppy.connector-launch.container-release"; sidecarGeneration: string; identity: LaunchIdentity }

/** main 的回答。 */
export type AppEndpointsV1 = { loopbackPorts: number[]; unixSockets: string[] }   // 应用没在运行 ⇒ 两个空数组
export type ContainerHostV1 = {
  cli: string                    // 可信 docker CLI 的实路径
  socket: string                 // Docker 端点套接字的实路径
  network: string                // 本次尝试的 internal 网络名
  proxyEnvironment: Record<string, string>   // 本次尝试的出网归属环境，地址已改成中继
}
```

**main 一侧**（新模块，都在 Electron main，围栏外；入口为 `connector-launch-host.ts:118-124` 的分派）：

- **`appEndpoints(app)`：**
  - **进程认定：** 进程可执行文件的实路径落在 `/Applications/<bundle>/` 或 `~/Applications/<bundle>/` 之下，才算这个应用的进程。位置规则与 `setup.app` 判断应用是否已装相同。
  - **端点：** 这些进程处于 LISTEN 的 TCP 套接字，且绑在回环或通配地址上，取端口；带文件路径的监听 unix 套接字，取实路径。
  - **实现：** 用 lsof 还是 libproc 由实现决定，只能在 main 里跑。
- **`dockerState()`：** 搜索与启动共用这一个判断。
  1. 按用户命令所见的 PATH 找 `docker`，取实路径。
  2. 实路径、以及它要读的配置目录（`DOCKER_CONFIG`，否则 `~/.docker`）任一被 `processFenceRulesCover` 判为围栏可写，就视作未安装（P-09）。
  3. 在 main 里用该 CLI 读当前上下文的端点。不是 `unix://` 的，视作未安装。
  4. 有时限地 ping 服务端：不通为 `not-running`，通为 `ready`。
- **`prepareContainer(identity, image)`：**
  1. 状态必须是 `ready`。
  2. 用可信 CLI 在 main 里 `pull <image>`（钉住的引用），进度走现有准备进度。
  3. 建 `--internal` 网络 `codepuppy-<attempt>`。
  4. 启动中继容器：接默认 bridge 与该网络，只转发到 `host.docker.internal:<策略代理端口>`；镜像为应用常量，见下条。
  5. 中继与网络都打上本次 main 运行的标签。
  6. 用 `beginEgress(identity)` 的归属环境，改写成指向中继的地址后交回。
- **`releaseContainer(identity)`：** 删中继与网络。
- **启动清扫：** 删除带其它（已退出的）main 运行标签的中继、网络和连接器容器。
- **中继镜像：** main 里唯一一个常量，Docker 官方镜像，按多平台 index 摘要钉住；只做 TCP 转发；从不取自包。具体选哪个镜像由实现给出，并用 P-12 同一形态的探针证明它能转发、连接器绕不过它。

**侧车一侧**（`connector-launch-sidecar.ts`，取代 `connectorLoopback` / `declaredLoopbackPorts`，同一处快照判定）：

- **`reach`：** 按快照找到条目，`launchesAsDeclared` 通过后：
  1. 有 `appEndpoints` 时问 main 要 `app-endpoints`；
  2. 与 `loopbackPorts` 合并成 `LocalReach`；
  3. 非空则 `floor.reach(launch[0], launch.slice(1), reach)`；
  4. 按 `identity.attempt` 记下发出的应用端点，供 `bridgeCurrent` 比对。尝试结束时删除。
- **`container`：** 按 §4.4 的判定接受后，问 main 要 `container-prepare`，组出：

```
command = [cli, "run", "-i", "--rm", "--pull", "never", "--network", network, "--label", "codepuppy.run=<main 运行 id>",
           "-e", "HTTP_PROXY", "-e", "HTTPS_PROXY", "-e", "http_proxy", "-e", "https_proxy",
           ...条目变量名.sort().flatMap(n => ["-e", n]), image, ...args]
environment = { PATH: "/usr/bin:/bin:/usr/sbin:/sbin", HOME, DOCKER_HOST: "unix://" + socket, DOCKER_CONFIG（main 已验的同一目录）,
                ...条目变量的值, ...proxyEnvironment, ...floor.reach(cli, command.slice(1), { loopbackPorts: [], unixSockets: [socket] }).environment }
```

  docker 自己的标志全部由应用给出，包里来的只有变量名、镜像和镜像参数。`release()` 发 `container-release`，并撤销还没用掉的令牌。

**引擎一侧**（`packages/core/src/mcp`，都在已接管或自有文件里）：

- **`codepuppy-local-launch.ts`：** 命令以 `docker run` 开头且宿主有 `container` 时，`packagePreparation` 调 `host.container(...)`，交回 undefined 就照旧按原生命令启动。
- **`codepuppy-connector-launch.ts:211`：** `host.loopback` 换成 `await host.reach`，释放方式不变（`acquireRelease` → `revoke`）。
- **`index.ts` 的 `connected()`**（P-14，`codepuppy(#2000 F9)` 标记旁）：
  1. 已启动的本机条目在 `entry.startup.await` 之前问 `host.bridgeCurrent(identity)`。
  2. 为 false 时，在该服务器的锁内 `replaceServer(name, entry.config)`，用新条目走首次使用启动；这次使用等启动完成。
  3. 同一变化只重启一次：加锁后重新判断。
  4. 这次重启不算「自己退出」，不计入 `LOCAL_RESTART_LIMIT`。

### 4.5 事件 / 配置

无新配置键、无新事件。新增的只有以下固定常量，都放在 main 的同一个新模块里：

- 中继镜像引用（钉摘要）；
- 中继在 internal 网络里的端口；
- 本次 main 运行标签的键名。

## 5. 数据与失败

**授权寿命。**

- 每个令牌只对应一次启动（一个 attempt），用一次。
- 应用端点在每次启动时现查。之后每一次使用前，都按 `bridgeCurrent` 与该应用此刻开着的端点比对，不一致就重启连接器后再用。
- 容器的中继和网络跟着这次尝试的作用域：`acquireRelease`；结束时 `release`。

**可达的失败窗口与处置：**

| 编号 | 情形 | 处置 |
| --- | --- | --- |
| B-1 | 应用没开或桥接没开，首次使用 | `appEndpoints` 两空。只有 `loopbackPorts` 时照常签；都空就不签，照常在围栏里启动。连接器自己的错误交给助手；助手照 `setup.finalStep` 只说最后一步。用户点开后，下一次使用 `bridgeCurrent` 为 false，自动重启，连上。 |
| B-2 | 应用重开或桥接重开，换了端口 | 同上：下一次使用前重启。两次使用之间，旧端口若被别的进程占用，连接器能连到它，直到下一次使用前被重启。这是残余风险，写在 §6 安全面。 |
| B-3 | 连接文件在用户自己的状态目录（P-07、P-08） | 带 `appEndpoints` 的启动，`XDG_STATE_HOME` 改回用户自己的值。`XDG_DATA_HOME`、`XDG_CACHE_HOME` 不动，因为启动器有意改道，用于连接器写入。 |
| B-4 | 应用的监听不在应用包里的进程上 | 不算这个应用的端点，连不上。已知样本（Blender 插件、Chrome）都在应用包内进程上；零样本的情形不另设计。 |
| C-1 | 没装 Docker、CLI 可被围栏改写，或上下文不是 unix 套接字 | 搜索给 `docker: "not-installed"`，助手不选。已装好的容器条目启动时失败为 `{ kind: "dependency", program: "docker" }`，沿 SPEC-connector-launchers 的原因加下一步。 |
| C-2 | Docker 没在运行 | 搜索给 `not-running`；启动失败同 C-1，文案写明 Docker 没在运行。是否替用户打开 Docker，见顶部第 1 问。 |
| C-3 | 计划时取不到摘要 | 注册表不可达、镜像不存在，或摘要与头不一致：`installPlan` 交回 `unavailable`，不出卡。 |
| C-4 | 卡片之后标签被改到别的版本 | 卡片绑的是钉住的摘要，`install` 时重做计划；`shownCovers` 发现镜像行不同，就交回 source-changed、再问一次（现有路径）。 |
| C-5 | 启动时拉取失败 | `{ kind: "download", detail }`，走现有下载失败的重试与提示。 |
| C-6 | 建网络或中继失败 | `{ kind: "unknown", detail }`，不启动连接器容器；已建的部分在 `release` 时删除。 |
| C-7 | 应用崩溃，留下中继、网络或容器 | 下次启动时 main 按运行标签清扫。连接器容器是 `--rm`，stdin 关闭后通常自行退出；清扫兜底。 |
| C-8 | 容器自己退出 | 现有本机连接器重启策略不变；每次重启是新尝试，带新的中继。 |
| C-9 | 镜像没有 arm64 版本 | 交给 Docker 自己处理（Docker Desktop 用仿真运行）；不另设计。 |
| C-10 | 包的 docker 参数含挂载、特权、端口发布等 | 转换时就不可表达（§4.1），不会出现在候选的可安装条目里。 |

**数据：** 不写新的持久数据。授权与端点记录都在内存里，跟着尝试走；Docker 资源由运行标签认定归属。

**必须能失败的证据。** 列的是义务：坏样本、真实入口、应拒结果。用例文件与顺序归执行计划。

| 坏样本 | 真实入口 | 必须看到 |
| --- | --- | --- |
| 已签 `localhost:P` 的连接器去连另一个正在监听的回环端口 Q | 真 `sandbox-exec` + `withLocalReach` | Q 被拒，P 通 |
| 已签套接字 S 的启动去连套接字 T | 同上 | T 被拒；P-13 已给出形状 |
| 助手自己的 shell 跑 `docker version` | 真围栏的 shell | 连不上 Docker |
| 授权过的容器启动，argv 多一个 `-v /:/host` | `project()` 的令牌比对 | 参数哈希不符，按无授权启动，连不上 Docker |
| PATH 前面放一个围栏可写的假 `docker` | `dockerState()` | 判为 `not-installed`，不给它签授权 |
| 容器条目 command 多 `--privileged`、`--network host`，或镜像只有标签 | 内核解码 | `invalid-definition` |
| 注册表样本带 `-v` / `-p` runtime 参数 | `convertMcpServerDefinition` | 没有容器条目。fixture 取自真实 server.json（P-10 的样本与带 `-v -p` 的那条） |
| 卡片批准后，同一标签指向新摘要 | `install` → `shownCovers` | 不安装，交回 source-changed |
| 应用拉起的容器直连 `1.1.1.1:443`、连 `host.docker.internal:<主机回环端口>` | 真 Docker、真应用启动的容器 | 都不通。对照臂去掉 `--internal`、两项都通（P-12）。经中继访问公网，在代理里有记录或卡片，依档位 |
| 桥接夹具应用（可执行文件在一个测试 `.app` 里、随机端口、写连接文件）重启换了端口 | 真引擎下一次工具调用 | 调用成功。对照臂去掉 `bridgeCurrent`，调用失败 |
| 桥接连接器用应用自己的 `XDG_STATE_HOME` 启动 | 真启动 | 找不到连接文件。修正后能找到 |
| 不是这个应用包里的进程，在某个端口监听 | `appEndpoints` | 不在结果里 |

**验收（owner 本机）：**

1. 用 frugal-blender-mcp 走一遍 C4：装连接器，卡片有「连接本机正在运行的 Blender」一行，插件经 U-53 装好；点 Start bridge 后，经连接器建出立方体；重开 Blender 后再调用一次，仍然成功。
2. 用 P-10 的一个 `oci` 样本走一遍 C11（需要密钥的，用 owner 现有的长期测试凭据；没有就挑不需要密钥的样本），卡片有「用 Docker 运行」一行，`tools/list` 成功。

## 6. 架构落点

| 新增/改动的代码 | 落在哪个模块 | 依赖谁 | 复用的已有权威 |
| --- | --- | --- | --- |
| `ConnectorApp`、`ConnectorContainer`、`containerCommand`、`pinContainerImages`、`validConnectorApp`、rev 7 校验 | `packages/codepuppy-kernel/src/plugin-package.ts` | 无 | 条目文法与修订号的唯一来源（`plugin-package.ts:190,270`）；app 校验与 `connectorSetup` 共用一个函数 |
| `oci` 转换 | `packages/codepuppy-kernel/src/plugin-conversion.ts` | kernel | 现有不可表达路径（`plugin-conversion.ts:526`） |
| 安装计划钉摘要、卡片行、声明校验 | `packages/ui-mac/src/main/plugin-sources.ts`、`src/shared/plugin-install.ts`、`codepuppy-sidecar-messages.ts`、`packages/ext/src/hub-tools.ts` | kernel | `planConvertedInstall` / `packageConnects` / `shownCovers` / `catalogPackageDigest` / `deps.fetch` |
| 卡片两行文案 | `packages/ui-mac/src/renderer/codepuppy-ui/PermissionDialog.tsx`、`i18n/{zh,en}.ts` | shared | 现有 `connects` 渲染（`PermissionDialog.tsx:225,539,605`） |
| `LocalReach`、`withLocalReach`、`floor.reach` | `packages/ui-mac/src/main/execution-spawn-floor.ts`、`execution-host.ts` | 无新依赖 | 现有一次性令牌（`execution-spawn-floor.ts:58-76`）；取代 `withLoopbackPorts`，不另起一份 |
| 侧车快照判定 `reach` / `bridgeCurrent` / `container` | `packages/ui-mac/src/main/connector-launch-sidecar.ts` | util | `launchesAsDeclared`、`declaredLoopbackPorts`（并入）、请求通道 |
| 应用端点发现；Docker 判断、准备、释放、清扫 | `packages/ui-mac/src/main/` 两个新模块：`app-endpoints.ts`、`container-connectors.ts` | node 内置、`process-fence-profile`、`connector-launch-host` | `processFenceRulesCover`（`homebrew-installation.ts` 同一用法）；`beginEgress` 的归属环境；`connector-launch-host.ts` 分派 |
| 宿主契约与请求 | `packages/util/src/codepuppy-connector-launch.ts` | 无 | `ConnectorLaunchHost` / `ConnectorLaunchHostRequest` / `ConnectorLaunchFailure` |
| 容器准备分派、授权改为 await、使用前核对 | `packages/core/src/mcp/codepuppy-local-launch.ts`、`codepuppy-connector-launch.ts`、`index.ts`（已接管） | util | `connected()` / `replaceServer`（P-14） |

- **新模块：**
  - `app-endpoints.ts` 回答「这个应用此刻开着哪些本机端点」；
  - `container-connectors.ts` 持有 Docker 的可信判断与一次尝试的容器资源。
  现有模块里没有这两项职责的归属，放进 `connector-launch-host.ts` 会让它从「转发请求」变成「做事」。实现提交时同步在 `docs/architecture/modules.md` 补一行。
- **架构约束：**
  - **K2：** 应用 app 校验、端口与套接字的授权渲染、Docker 可信判断、容器 command 形状各只有一处实现。`withLoopbackPorts` 与 `connectorLoopback` 被取代，不留双份。不触碰已知偏离表里的任何一行。
  - **北极星守卫：** 只改已接管或自有文件（`index.ts`、`client.ts` 在 `UPSTREAM_EXCLUDES`）；不改 `connection.ts` 的形状。
- **工程标准 §6：** 契约按「一次启动在这台 Mac 上可连的东西」命名。应用端点与容器是它的两种取值；固定端口这种原有取值并入同一形状。没有引入调用方选择的上限。
- **对 SPEC-tool-network-egress 的影响：**
  - **AC-01（受围栏单元只出到策略代理）：** 仍然成立。连接器容器的出网只能经中继到策略代理，P-12 实测。
  - **docker CLI 拿到的 Docker 套接字：** 是 owner 本次批准的新放行，与 U-52 的端口放行同一类，都写在卡片上。
  - **Docker 拉镜像：** 由 main 发起、Docker 守护进程去取，与 brew 下载同属「装软件」，不经代理。
- **被否决的替代：**
  - **放行全部本机端口（`localhost:*`）：** 超出 owner 批准的「这个应用开的端口」，还会连到本应用自己的引擎与代理端口。
  - **改写应用的连接文件指向固定端口：** 改动用户应用的状态；0.3.5 窗口里正是被否定的做法。
  - **容器 `--network none`：** 等于去掉能力，多数容器连接器要联网（两个真实样本都要云端密钥）；属于限制，没有 owner 原话。
  - **容器用默认网络直接出网：** 绕过已批的出网规则（BR-01），还能连主机上所有回环服务（P-12）。
  - **沿用用户 PATH 里的 `docker`：** 可能是助手放的程序（P-09）。
  - **搜索时就查摘要：** 每次搜索都要访问镜像仓库，而且只有安装那一刻钉的摘要才是卡上批准的那一版。
  - **持续轮询应用端点：** 常驻开销。使用前核对已经足够，而且正好就是「连接时现查」。
- **安全面：**
  - **威胁边界：** 连接器进程与容器里的代码都不可信。需要维持的不变量：
    1. Docker 套接字只给可信 CLI 的那一次固定参数启动；
    2. 决定这个 CLI 执行什么、连哪里的每一个输入（可执行文件、配置目录、`DOCKER_HOST`）都在围栏写集之外；
    3. 连接器容器没有主机挂载，没有到主机或局域网的直接网络；
    4. 应用端点只认可执行文件在应用包里的进程；
    5. 助手自己的命令一律不带这些授权。
  - **残余风险：**
    - B-2 两次使用之间的端口复用窗口；
    - Docker 守护进程本身由用户安装、对本机有高权限，本设计只决定谁能连它，不改变它自己的权限；
    - 镜像内容本身不可信，但已被关在无挂载、只经代理出网的容器里。

## 8. 拆分决定

| 产出方(仓/负责) | 产出与 AC/设计小节 | 消费的契约 | 开工依赖 | 集成/验收依赖 |
| --- | --- | --- | --- | --- |
| alpha-code（实现会话） | §4 全部：kernel 0.0.5 / rev 7 及其 tarball、安装计划与卡片、围栏、启动、引擎 | 本设计 §4 | owner 批准本设计；双模型审查吸收 | owner 本机 0.3.6 验收（§5 验收） |
| codepuppy-plugins（core-skills plugin-helper 下一版） | 「操作桌面应用」第 1、3 步：<br>- 端口每次不同、靠连接文件或套接字找应用的候选，按 README 写明是哪个应用后，用 `appEndpoints { name, bundle }` 安装，不再排除；<br>- 候选带 `container` 时，只在搜索结果 `docker: "ready"` 时选，否则换下一个，不在对话里问；<br>- 内置 kernel 换为 0.0.5 | §4.2 的 `ConnectorDeclarationV1.appEndpoints`、`CandidateV1.container`、`SourceSearchResultV1.docker` | alpha-code §4.1–4.2 冻结 | 同一版 0.3.6 实机重放 |
| alpha-web（目录） | 本次 AC 不需要改。目录里第一次出现 rev 7 条目时，再把 `release-manifest.json` 的 kernel tarball 换成 0.0.5、`kernelRevision` 改为 7 | §4.1 | — | — |

## 9. 回滚

不适用。没有数据迁移，也没有不可逆的数据变化。

## 10. 裁决与审查结论

| 送审前裁决 | 依据与适用版本 |
| --- | --- |
| C4 的授权 = 卡上那个应用此刻开着的本机端点（TCP 端口与 unix 套接字），每次启动现查，每次使用前核对，不一致就重启连接器 | owner「放行这个应用开的任何端口」；Seatbelt 授权在启动时固定（P-01）；使用前的核对点 P-14；套接字形状 P-13 |
| C4 不需要连接文件的读授权 | 围栏本来不拦读（P-04）；缺的只有连接本身，以及 `XDG_STATE_HOME` 指错目录（P-07、P-08，推断） |
| C11 的授权 = Docker 套接字，只给可信 CLI 的一次固定参数启动；镜像在安装计划里钉摘要；没有主机挂载、没有特权、不发布端口 | P-06 的原样拼接会带进任意 docker 参数；P-09 的 PATH 风险；P-13 实测套接字规则 |
| 容器出网走中继到既有策略代理 | P-12 实测：默认网络直连外网与主机回环；internal 加中继只剩代理一条路。替代方案「不联网」是去掉能力（§6） |
| 只给包运行器签授权的路径扩到容器启动，原生命令的其它情形不变 | P-03 |
| Docker 不可用时默认换别的连接器，不替用户装、也不替用户打开 | 替用户装会多出用户步骤（Docker Desktop 首次要同意条款并输入密码），违背「不增加步骤」；替用户打开有常驻代价，归 owner 定（顶部第 1 问） |
| 内核 revision 6 → 7，`@codepuppy/kernel` 0.0.4 → 0.0.5 | 新增条目字段（P-16） |

审查：未开始。本设计改动的是本机安全边界，按 delivery-review §2/§6 应由两个非作者家族各做一次只读对抗审查，并一次吸收；由编排会话派发。owner 审批在审查吸收之后。

| 轮/审查版本与范围 | 审计方 | finding 及处置 | 改了什么/验证证据 | 没改的及去向 |
| --- | --- | --- | --- | --- |
| — | — | — | — | — |

**留档**

| 提议 | 实际影响或未核实点 | 为什么现在不做 | 什么情况再看 |
| --- | --- | --- | --- |
| npm/pypi 注册表包的 `packageArguments` 同样被丢掉（P-06） | 某些 npm/pypi 连接器可能少了必需参数；未量化 | 不在 C4/C11 范围；容器分支已按需处理 | 出现一个因此跑不起来的真实候选 |
| 桥接监听在应用包之外的进程上（B-4） | 零已知样本 | 没有样本就不设计 | 出现第一个真实样本 |
| 容器连接器需要读写项目文件（`-v`） | 这类包现在不可表达 | 主机挂载等于绕过写入围栏，是新的放行，需要 owner 原话 | owner 提出要支持 |
