---
id: RUNBOOK-alpha-code-distribution
summary: "Mac release runbook (signing, notarization, auto-update)"
title: Mac release runbook (signing, notarization, auto-update)
kind: runbook
status: active
owners:
  - Code Puppy maintainers
last_reviewed: 2026-12-05
review_after: 2026-12-21
---

# 发版 runbook — Code Puppy Mac(签名 · 公证 · 自动更新)

> 权威发版文档。把 Code Puppy(opencode 引擎 + 自有前端/后端)打成**你自己**的、签名+公证、可分发给 Apple 芯片 Mac 的 app,并经 GitHub Release 走自动更新。
> 首个签名+公证发布:**v0.1.0**(2026-07-03,`impharaon/alpha-code`),下述流程即由它验证。
> 卸载与数据残留:见 [uninstall.md](uninstall.md)(C16;app 内入口 = 数据 ▸ 清除数据…)。
> §0–§5 讲旧客户端(0.3.x);原生客户端(0.4.0 起)的签名、公证和更新源见 [§6](#6-原生客户端040-起签名公证磁盘映像和更新源)。

## 0. 前置(已就绪,一次性)

**签名/公证凭证**(**不在仓库**,`~/.codepuppy-signing/` 0600 —— 见该目录 README):
- `Developer ID Application` 证书(team **RQX6X6A635** = Beijing yuanyuji,与 tideapp 同 team),已装登录钥匙串,`codesign` 已授「始终允许」→ 打包不再弹钥匙串框。全链 verify 通过。备份 `devid-backup.p12`(口令见 README)+ **已另存 iCloud**。
- `AuthKey_Y69LXQA5B4.p8`(App Store Connect API key,`开发者` 角色,公证用,**只能下一次**)。
- `signing.env` 导出 `CODEPUPPY_SIGN=1` + `APPLE_API_KEY`/`APPLE_API_KEY_ID`/`APPLE_API_ISSUER` + `APPLE_TEAM_ID`。

**签名目录与变量名的一次性改名(#1570 之后的第一次发版前做一次)**:目录原名 `~/.alpha-code-signing/`,
`signing.env` 里原来是 `ALPHA_SIGN` / `ALPHA_SIGN_IDENTITY` / `ALPHA_MAC_SIGN_IDENTITY`。旧变量名不会被读到,
本地打包会**静默**产出未签名的包,所以 `electron-builder.config.ts` 见到任何一个旧名就直接拒绝打包。
`signing.env` 的值里也有旧目录路径(如 `.p8` 的路径),目录改名时必须一起替换,否则公证仍会找旧路径。
下面只改名字与路径,不读、不打印任何值:

```sh
set -e
[ -d ~/.alpha-code-signing ] && [ ! -e ~/.codepuppy-signing ] && mv ~/.alpha-code-signing ~/.codepuppy-signing
sed -i '' -E 's/(^|[^A-Za-z0-9_])ALPHA_(SIGN|SIGN_IDENTITY|MAC_SIGN_IDENTITY)=/\1CODEPUPPY_\2=/' ~/.codepuppy-signing/signing.env
sed -i '' 's/\.alpha-code-signing/.codepuppy-signing/g' ~/.codepuppy-signing/signing.env
grep -cE '(^|[^A-Za-z0-9_])ALPHA_|\.alpha-code-signing' ~/.codepuppy-signing/signing.env || true   # 只数行数,应为 0
```

**打包配置**(`packages/ui-mac/electron-builder.config.ts` + `scripts/*`,零改上游):
- prod/beta productName `Code Puppy`、appId `com.tide.codepuppy`(dev/beta 加后缀)、Electron 应用名 `Code Puppy` / `Code Puppy Beta` / `Code Puppy Dev`(决定钥匙串条目名)、登录 URL scheme `codepuppy`、artifact `codepuppy-*`。
- 更新源 = 自有 public repo `impharaon/alpha-code`(prod=`latest` 渠道,beta=`beta`),**不是** `anomalyco/opencode`。
  每次检查先经香港 GitHub 转发入口 `github-hk.codepuppy.cn`(只转发本仓发行物与插件助手的两份市场清单,
  [DESIGN-domestic-cloud-connectivity §4.5–§4.7](https://github.com/impharaon/alpha-work/blob/afcfa35e08688bc7cf28c1e8e21caf7a172cd3aa/docs/specs/domestic-cloud-connectivity/design.md)),
  转发不通时同一次检查改走 github.com;经转发下载失败时同一轮改走 github.com 重查一次、版本相同才再下载(主进程日志 `updater feed reroute`)。
  常量在 `packages/ext/host/main/codepuppy-environment.ts` 的 `UPDATE_FEED_HOSTS` 与 `packages/ext/host/shared/codepuppy-config.ts` 的 `CODEPUPPY_GITHUB_RELAY_HOST`;发布步骤不变。
- `CODEPUPPY_SIGN=1` → Developer ID 签名 + 公证;否则 ad-hoc(仅本机双击)。
- `notarize` 是 boolean(electron-builder 26.x);team/凭证走 env。
- 搜索工具随包带 ripgrep:prebuild 的 `packages/ext/scripts/build-ripgrep.ts` 按引擎 `packages/core/src/ripgrep/binary.ts` 钉住的版本与 sha256
  取目标架构那一份(不符即红;下载缓存 `~/Library/Caches/codepuppy/ripgrep/`),装进 `<Resources>/ripgrep/`(rg + COPYING / LICENSE-MIT / UNLICENSE),
  随应用签名;afterPack 核对 `ripgrep/rg` 在、可执行、含目标片。运行时 `server.ts` 把 `<Resources>/ripgrep` 追加到引擎 `PATH` **末尾**:
  用户自己的 `rg` 照旧优先;它因此也出现在用户 shell 命令与 MCP 子进程的 `PATH` 末尾。随包文件缺失或不可执行时,引擎退回它原有的下载路径。
- prebuild 会 `patch-server-version.ts` 把内嵌 server 的 `InstallationVersion` 从 `local` 改成真实版本(A4:否则 `@opencode-ai/plugin@local` 装不上,带 `.opencode` 插件的项目首个请求卡住)。

围栏相关改动发版前，在 `packages/ui-mac` 显式运行 `CODEPUPPY_TEST_SIGNED_FENCE=1 bun test src/main/process-fence-extension-packaged.test.ts`（本地签名、`--publish never`、关闭公证）；普通 gate 只核对未启用时宿主自报 0 条，不构建或签名；临时 app/目录会清理，小结果保留在 worktree 的 `node_modules/.cache/project-writable/results/`。

## 1. 发一个版本(权威步骤)

从 0.1.26 起只出 Apple 芯片(arm64)Mac 包(#1496)。在 arm64 打包机上照下列步骤执行;
mac 打包配置只接受 arm64 目标,误设其它架构会在配置解析时直接报错。

### ⓪ 取得最新主线的检出

版本号、catalog 与 extension seed 等发版改动先经发版 PR 合并到 `alpha`,再从最新主线创建干净检出并在其中打包:

```bash
git fetch origin alpha
git worktree add --detach <路径> origin/alpha
cd <路径>
```

beta/prod 签名包在 `beforePack` 开始时会先 fetch 并核对(唯一实现 `packages/ui-mac/scripts/release-source.ts`):
有未提交改动(含未跟踪文件)、HEAD 不在 `origin/alpha` 主线上(不是其祖先)、HEAD 与冻结的发布源
`CODEPUPPY_RELEASE_SOURCE_COMMIT` 不同、或 fetch 失败都会拒绝,列出改动文件或差异提交。`produce --channel prod|beta`
会再核对一次。被拒后先处理列出的改动或 fetch 故障,同步到最新主线,从 build 开始重新打包,再跑 `produce`;
不要绕过检查或沿用旧包。dev 与未签名打包不受影响。

**在 Git submodule 检出里**(例如协调仓里以 submodule 挂载的本仓):不要在 submodule 目录里直接打包,用 `wt-new`
在 `origin/alpha` 上开一个干净 worktree,在其中打包,并把打包所用的完整提交冻结给检查:

```bash
export CODEPUPPY_RELEASE_SOURCE_COMMIT="$(git rev-parse HEAD)"   # 完整 SHA,在该 worktree 内取
```

**发版准备与发布后核对(规范命令)**:

```bash
# 开启发版准备 PR 之前,在发版分支的检出里跑(只改工作区,不提交、不推送):抬全部版本副本 + HUSKY=0 bun install
# 写回 bun.lock + 刷新签名 V2 离线目录 + 离线预检;任一阶段失败即停并打印阶段码,同版本重跑不产生改动。
ALPHA_ENV=prod OPENCODE_CHANNEL=prod bun run release:prep <版本>

# `gh release create`(下文 ④)之后,只读核对已发布物:manifest 与 .sig 验签、字段逐项比对,
# feed 与其声明的 arm64 DMG 都回 200,DMG 字节与 SHA-256 一致。
ALPHA_ENV=prod OPENCODE_CHANNEL=prod bun run release:verify <版本> --repo impharaon/alpha-code --channel prod
```

`release:prep` 覆盖下文 ①′、① 与 ①a 的手工步骤;手工步骤保留作排障参考。

```bash
# 前端合并复验(REQ-012,546-sync 静默回归教训——v0.1.0 就是跳过这步翻的车):
#    CDP 截图关键屏(首页/会话/模型卡/composer/时间线)对上一版基线肉眼比对(visual-verify-required)
#    上游 sync 后未做过这一步的树,禁止打 tag。

# ①′ 刷新签名 V2 离线目录:cd packages/ui-mac && bun scripts/sync-catalog-snapshot.mjs
#    离线校验: bun scripts/sync-catalog-snapshot.mjs --from-dir <目录发布方 checkout 或导出根>
#    输入必须包含 public/catalog/v2 的 trust、snapshot、stable、advisories、签名及指针载荷。
#    未构建的 checkout 先按目录发布方的 catalog-publish build 流程导出签名代，再传导出根；脚本不重签。
#    packages/ext/resources/catalog-v2/snapshot.json 保存原签名字节；元信息在 codepuppy-catalog.snapshot.json，均禁止手编。
#    同一份字节同时写进原生端 codepuppy-desktop/apps/desktop/assets/catalog.json（原生端不读本包）。
#    first-party 包由 resources/bundled-packages 的规范声明经内核 bundled 适配器读取 appResources。
#    extension seed 与独立 extension-package vendor lock 已退役。清除 cache/ 不清除 state/packages.db 的防回滚基线。
# ① 版本号:改 packages/ui-mac/package.json 的 "version"(语义真源;About/崩溃屏/updater 都读它)
#    例:0.1.19 → 0.1.20。用真实 semver,别回 0.0.0。
# ①a 同一个字面量还被抄在**另外三处**,必须同批抬(`#1255`:0.1.10 那次只抬了真源,于是两条
#    consumer-pin 断言在 alpha 基线上恒红了两天,与任何人的改动无关,并诱发 `--no-verify`):
#      · packages/codepuppy-contracts-consumer/fixtures/consumers/alpha-code-640/ledger-page.json 的 consumer_version
#      · packages/codepuppy-contracts-consumer/fixtures/consumers/alpha-code-1896/model-catalog-v4.json 的 consumer_version
#        (这两格是 alpha-platform 的 cutover gate 读的「本仓已切到哪一版」)
#      · bun.lock 里 workspaces["packages/ui-mac"].version —— **不要手改**,在仓根跑一次
#        `HUSKY=0 bun install` 让 bun 自己写回(HUSKY=0:不让 husky 的 prepare 改写共享 `.git/config`
#        的 core.hooksPath —— worktree 与主检出共用这一份配置);漏掉它,之后每一次 bun install(含 worktree-bootstrap.sh)
#        都会把工作树弄脏。注意 `bun install --frozen-lockfile` **不**报这个不一致(实测 exit 0)。
#    别照这段清单手工核对 —— 跑判据:
#      bun test --cwd packages/ui-mac src/main/shipped-version-propagation.test.ts
#    它枚举全部 consumer-pin 夹具 + bun.lock,把所有没跟上的格子连同改法一次打出来。

# ② 打签名+公证包(package:mac,不装机)
source ~/.codepuppy-signing/signing.env               # CODEPUPPY_SIGN=1 + Apple 凭证
cd packages/ui-mac
ALPHA_ENV=prod OPENCODE_CHANNEL=prod bun run build                     # prebuild(含 A4 patch)+ 渲染/主进程
OPENCODE_CHANNEL=prod bun run package:mac               # 签名 → 上传 Apple 公证(在线,几分钟)→ dmg/zip

# ③ 验证产物真的签名+公证了(必须都过)
xcrun stapler validate "dist/mac-arm64/Code Puppy.app"    # 期望 "The validate action worked!"
spctl -a -vvv -t install "dist/mac-arm64/Code Puppy.app"  # 期望 "accepted / source=Notarized Developer ID"
ls dist/codepuppy-mac-arm64.dmg dist/codepuppy-mac-arm64.zip dist/latest-mac.yml   # 三件齐

# ③′ 产签名 release manifest(#175;契约 docs/contracts/desktop-release-manifest.md)。
#    从最终 dist 字节计算全部事实(size/digest/签名/公证/SBOM/updater metadata),任何缺失或
#    不一致会打印全部错误并 exit 1 —— 此时**禁止发布**,先修再重打。含 Windows 产物时,把
#    codepuppy-windows-build 的两个 artifact(exe/blockmap 与 *-release-facts)解到一个目录,
#    加 --windows-dir <目录>。默认 beta/prod 未签名 Windows 包在 CI 就已经红了,到不了这一步；
#    REQ-106 唯一例外是经 owner 明确批准的 prod 手动下载包,必须额外传
#    --allow-unsigned-windows。该 flag 会把 installer 标为 manualDownloadOnly、保留其
#    NotSigned facts 和 digest binding、并排除 Windows updater feed；不得用于 beta 或正常更新发布。
#    签名私钥:~/.codepuppy-signing/release-manifest-ed25519.pem(没有则先
#    `bun scripts/release-manifest.ts keygen --out <该路径>` 并把打印的 trust entry 落进
#    docs/contracts/desktop-release-manifest.trust.json)。
OPENCODE_CHANNEL=prod bun scripts/release-manifest.ts produce \
  --channel prod --dist dist \
  --key ~/.codepuppy-signing/release-manifest-ed25519.pem
# 期望:"[release-manifest] OK: …/codepuppy-release-manifest.json (+.sig)";产物三件:
# dist/codepuppy-release-manifest.json + .sig + dist/codepuppy-<版本>-sbom.cdx.json
# 同时打印 "source commit: <完整 SHA>";④ 的 --target 使用这个 SHA。

# REQ-106 Windows x64 未签名手动下载(仅在已有明确批准、已下载 Windows runner 的最终
# installer + signing facts、且官网已经部署 unsigned warning 时):
OPENCODE_CHANNEL=prod bun scripts/release-manifest.ts produce \
  --channel prod --dist dist --windows-dir /absolute/path/to/windows-release-inputs \
  --allow-unsigned-windows \
  --key ~/.codepuppy-signing/release-manifest-ed25519.pem
# 上传时包含 codepuppy-win-x64.exe,但不上传 latest.yml,也不得让它进入自动更新测试。

# ④ 发 GitHub Release(dmg + zip + 两个 .blockmap + latest-mac.yml + manifest 三件一起传,
#    tag = v<版本>)。manifest 是 alpha-web 消费的唯一发布真相,漏传 = 该版本对 web 不存在。
cd dist
gh release create v0.1.25 \
  codepuppy-mac-arm64.dmg codepuppy-mac-arm64.zip \
  codepuppy-mac-arm64.dmg.blockmap codepuppy-mac-arm64.zip.blockmap \
  latest-mac.yml \
  codepuppy-release-manifest.json codepuppy-release-manifest.json.sig \
  codepuppy-0.1.25-sbom.cdx.json \
  --repo impharaon/alpha-code --target <produce 打印的 source commit 完整 SHA> \
  --title "Code Puppy 0.1.25" --notes "……"

# ⑤ 确认自动更新 feed 通(electron-updater 就读这个 URL)
curl -sL -o /dev/null -w "%{http_code}\n" \
  https://github.com/impharaon/alpha-code/releases/latest/download/latest-mac.yml   # 期望 200
```

**要点**
- `latest-mac.yml` 里的文件名必须与上传的 asset 名**逐字一致**(electron-builder 自动生成,勿改名)。
- Release **不能是 draft/prerelease**(否则 `latest` 渠道拉不到)。tag 用 `v<version>`。
- `--target`:tag `v<version>` 必须指向 **`produce` 打印的 `source commit` 完整 SHA**(就是 ②③ 打包时检出的来源提交),
  不写 `--target alpha` —— 合并之后 alpha 可能已经前进,按分支名打会把 tag 打在包里没有的代码上。
  发布前核对:`produce` 打印的 SHA 与 `--target` 逐字相同。
- 从 Release 下载 `codepuppy-<版本>-sbom.cdx.json`,读取 `metadata.properties` 中
  `codepuppy:release:source-commit` 的 `value`,就是该发布物的来源提交;例如:
  `jq -r '.metadata.properties[] | select(.name == "codepuppy:release:source-commit") | .value' codepuppy-<版本>-sbom.cdx.json`。
- 只想本机自己用、不分发 → 用 `ALPHA_ENV=prod bun run ship:mac`(= build + package + 装到 `/Applications`);发布用 `package:mac`(只出产物,不动你在用的 app)。

### 应用身份切换的那一版(#1571):只能手动安装

这一版把 bundle id 换成 `com.tide.codepuppy`、Electron 应用名换成 `Code Puppy`(钥匙串条目随之改名迁移)。
发版步骤与上面相同,但**已装的旧版不会自动更新到它**:Squirrel 只在 bundle identifier 相同时更新。发布说明与给用户的
安装指引必须写清下面四条:

1. **先退出所有渠道**(正式版、Beta、开发版都退出)再安装。另外两个渠道还在运行时,新版不做
   数据与钥匙串迁移;旧版开着时打开新版,新版会直接退出。
2. **手动安装**:下载 dmg,把 `Code Puppy.app` 拖进「应用程序」替换旧的那个(包名没有变),再从「应用程序」打开。
3. **首次启动会弹钥匙串授权框**:改名本身不弹框(第 0b 步实测),弹框出现在新版第一次读取那条钥匙串记录时,
   框上的记录名可能仍显示旧名。选「**始终允许**」。选了拒绝,新版会把钥匙串记录名改回去、退回全部迁移并退出,
   不会丢登录信息;重开时再选「始终允许」。
4. **系统授权要重新允许**:辅助功能、屏幕录制、自动化等授权按 bundle id 记,新 id 等于新应用 —— 到
   「系统设置 › 隐私与安全性」里重新打开对应开关。

**如果新版弹出「钥匙串里已有一条『Code Puppy Safe Storage』记录……请按升级说明处理后重开」**:说明钥匙串里
新旧两条记录同时存在,新版为避免覆盖停下了,这次没有改动任何数据。处理方法:

1. 退出所有 Code Puppy(新旧版本、各渠道都退出)。
2. 打开「钥匙串访问」,在「登录」钥匙串里搜索 `Code Puppy Safe Storage`,删掉**名字正是 `Code Puppy Safe Storage`
   的那一条**(新名字那条)。名字里是旧品牌的那条**不要动**。
3. 重新打开新版:它会把旧的那条改名接上,首启授权框照第 3 条选「始终允许」。

为什么删新名字那条不会丢数据:迁移完成过的机器不会走到这条提示(完成标记在就整段跳过;只有新名字那条、没有旧的
那条时也直接放行)。走到这里时,旧的那条还在、迁移还没完成过 —— 登录信息、BYOK 密钥和网页登录状态都是用旧的那条
里的密钥加密的;新名字那条是新版在迁移之前生成的随机密钥(例如更早的测试包在旧版开着时被打开过),没有任何已存数据
用它加密。

**开发版(dev 渠道,含本机 `bun run dev`)不迁移,改用 `Code Puppy Dev Safe Storage`**:以前开发版与正式版共用同一条
钥匙串记录,开发版若也迁移,会把正式版那条改成开发版的名字。所以开发版里已存的登录信息与 BYOK 密钥在新名字下第一次
启动会解不开一次(网页登录状态同样丢失),需要重新登录、重新填 BYOK 密钥;正式版与 Beta 不受影响。这是方案 §10 的
既定取舍。

装完验收(票面 AC7):不用重新登录、BYOK 密钥可用、网页登录状态还在;钥匙串弹了几次框、TCC 怎样重新授权,
照实记进本版的验证记录(`docs/verification/`),不承诺无弹窗。

## 2. 随包运行时与原生模块

### 随包 Office 运行时(#1564)

Word / Excel / PowerPoint / PDF 四个文档工具的命令是 `<Resources>/office-runtime/bin/python3 -I -B <Resources>/office-mcp/server.py <格式> {workspace}`
—— 不要用户装 uv,也不在第一次使用时下载依赖。`office-runtime/` 由 `packages/ext/scripts/build-office-runtime.ts`
在 prebuild 里按目标架构产出(落 `packages/ext/native/office-runtime/build/<arch>/`,gitignore;extraResources 只装目标架构那一份):

- 钉版:`packages/ext/resources/office-runtime/requirements.in`(五个顶层包)、`requirements-arm64.lock` / `requirements-x64.lock`
  (完整传递闭包 + sha256,文件头记着生成命令 `uv pip compile … --python-platform <triple> --generate-hashes`;
  升级任何一个包就重跑这两条)、`office-runtime.lock`(python-build-standalone CPython 的 URL + sha256,以及闭包的依赖图)。
  闭包是否完整由 `src/main/office-runtime-lock.test.ts` 判。
- 构建:下载并校验运行时 → `pip install --no-compile --require-hashes --only-binary=:all:` → `pip check` → 已装版本与依赖图逐项对 lock →
  删 `test/`、`tkinter`、`idlelib`、`ensurepip`、`pip` 与 pip 写进 `bin/` 的脚本 → `compileall -f -s <staging>`(unchecked-hash;`.pyc` 里不留构建机路径)。lock 与脚本都没变时复用上次产物。
  下载缓存在 `~/Library/Caches/codepuppy/office-runtime/`(运行时,本机所有 worktree 共用,命中仍按 sha256 核验)与 pip 自己的缓存(轮子)。
- 验证(每次构建都跑,任何一项不过即失败):每个 Mach-O 含目标架构片、没有任何文件带着构建机的 staging 路径、随包解释器 `-I` 逐个 import 闭包里的顶层模块、
  按生产命令形状驱动 `server.py` 四种格式各写一个样例文件再读回。x64 在 arm64 打包机上经 Rosetta(`arch -x86_64`)
  执行同样的安装与验证;没装 Rosetta 时构建直接失败(`softwareupdate --install-rosetta`),不会跳过。
- beforePack 同样核对 `office-runtime/` 下每个 Mach-O 含目标架构片;签名时 electron-builder 把它们与其它内嵌二进制
  同 Team 深签(entitlements 不变)。签名后能否运行、干净账户(无 Homebrew / uv)里四格式读写,归发版回归 T23。

构建日志里的体积行(2026-10-30,CPython 3.11.15 + 11 个发行包,本机未签名构建实测):

```
[alpha:office-runtime] arm64: 111.2 MB (4750 files, 48 Mach-O, 11 top-level modules imported, 4 formats round-tripped)
[alpha:office-runtime] x64: 104.4 MB (4750 files, 48 Mach-O, 11 top-level modules imported, 4 formats round-tripped)
```
本仓 CI 与开发机都没有 x86_64 运行时,Mach-O 架构检查只证明**装进去的片对**,不证明跑得起来。

**进程围栏的原生模块**(REQ-159 `#1321`):`prebuild` 里的
`packages/ext/scripts/build-fence-addon.ts` 一次编出 **fat** 的 `native/codepuppy-fence/build/codepuppy_fence.node`(arm64 + x86_64
同一个文件),编完逐片判 —— `lipo -archs` 缺任一片、或某一片没有 N-API 入口 ⇒ 删产物、构建红。它经
`extraResources` 落到 `Contents/Resources/codepuppy-fence/codepuppy_fence.node`,由流水线深签(与 `pty.node` 同 Team)。
漏了它的包**起不了引擎**(main 拒 fork / sidecar 拒启动,原因可读),不会静默无围栏。
未验证:x86_64 那一片没有被执行过(本机只有 arm64 运行时)。

## 3. 排障 / 已知项
- **打包时弹「codesign 想访问密钥」**:点「**始终允许**」+ 输 Mac 登录密码(不是「允许」——那样每个文件都弹)。授权后长期免弹。若换机后又弹:`security import ~/.codepuppy-signing/devid-backup.p12`(口令 README)。
- **公证失败**:多为凭证/网络。`signing.env` 的 `APPLE_API_*` 是否正确;`.p8` 文件在否;换机后重新 source。API key 是 `开发者` 角色即够公证。
  上传卡住或超时时(0.1.25 踩坑),手动禁用 S3 加速重新提交;打包流水线仍走 electron-builder 内置公证:

  ```sh
  xcrun notarytool submit <文件> --no-s3-acceleration \
    --key "$APPLE_API_KEY" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER" --wait
  # 返回 Accepted 后,给这次提交对应的 .app / dmg 附上公证票,再回 §1 ③ 验证:
  xcrun stapler staple <对应的.app或.dmg>
  ```

- **A4 已修**:`patch-server-version.ts` 已把 InstallationVersion 从 `local` 改真实版本(v0.1.0 打包实测生效)。若 prebuild 日志出现 `[alpha:patch-server-version] … not found`,说明上游改了那行表达式 → 去更新该脚本(否则 A4 复发)。
- **首个 Release 前**已装 app 检查更新会「无更新」= 正常。
- **appId(bundle id)变更**:userData 目录不跟它走(由 `main/index.ts` 的 `APP_IDS` 决定),会话与项目都在;
  但系统授权(TCC)按 bundle id 记,要重新允许;Squirrel 不跨 identifier 自动更新,那一版只能手动安装(见 §1「应用身份切换的那一版」)。

## 4. 下一个真实版本怎么发(TL;DR)

> ⚠️ **升版本不只改 `packages/ui-mac/package.json`。** 2026-09-28 发 v0.1.17 实测:
> 还有两处 consumer-pin 夹具的 `consumer_version` 必须同步到同一个版本号 ——
> `alpha-platform` 的 cutover gate 读这一格判本仓是否已切:
>
> - `packages/codepuppy-contracts-consumer/fixtures/consumers/alpha-code-640/ledger-page.json`
> - `packages/codepuppy-contracts-consumer/fixtures/consumers/alpha-code-1896/model-catalog-v4.json`
>
> 不同步 ⇒ `packages/codepuppy-contracts-consumer/src/contracts.test.ts`
> (`expect(pin.consumer_version).toBe(shipped.version)`)与
> `packages/ui-mac/src/main/shipped-version-propagation.test.ts` 当场红,push 被拦。
> `bun install` 会顺带把 `bun.lock` 里同一个 workspace 版本字段改掉,**那是该带的**,不是意外。
>
> ⚠️ **本节全部命令都在 `packages/ui-mac/` 下跑**,不是仓根 —— 仓根没有 `build` /
> `package:mac` / `scripts/release-manifest.ts`。照本节抄到仓根会得到
> `error: Script not found "build"` 与 `Module not found`。
改 `package.json` 版本 **+ 两处 consumer-pin 的 `consumer_version`**(见下方⚠️)→ `source signing.env && ALPHA_ENV=prod OPENCODE_CHANNEL=prod bun run build && OPENCODE_CHANNEL=prod bun run package:mac` → stapler/spctl 验证 → `bun scripts/release-manifest.ts produce --channel prod --dist dist --key ~/.codepuppy-signing/release-manifest-ed25519.pem`(拒绝即停,禁止绕过)→ `gh release create v<ver> …`(含 manifest+sig+SBOM)→ curl feed 得 200。签名→公证→feed 链 v0.1.0 已端到端验证;manifest 链自 #175 起为发布必经步骤。

**Windows(beta/prod)**:`codepuppy-windows-build.yml` 打包后自带 Authenticode 硬门 ——
未签名、签名不可验证、或 publisher 不在白名单(REQ-076 T3 采购落地前白名单为空 = 全拒)
⇒ job 红、不出 artifact。dev 渠道照旧出未签名内测包,但事实(status/publisher/sha256)
必须如实落进 `windows-signing-facts.json` 随 artifact 上传。

**唯一例外（REQ-106）**：当且仅当需要公开未签名的 Windows x64 手动下载时，用
`prod` 渠道并明确勾选 workflow_dispatch 的
`allow_unsigned_windows_manual_download`。该步骤会拒绝任何不是
`NotSigned`/无 publisher/无 thumbprint 的事实；发版机仍须使用
`--allow-unsigned-windows` 生成已签名清单。它不生成 Windows updater feed、不能自动更新，
官网必须在按钮旁披露「未签名、可能显示未知发布者、无自动更新」。见
[../contracts/desktop-release-manifest.md](../contracts/desktop-release-manifest.md) §5–6。

## 5. 硬化面(C27/C24,2026-07-04,S11 T6/T7)
- **Electron fuses**(`electron-builder.config.ts` electronFuses):`RunAsNode` / `NODE_OPTIONS` / node-inspect 三注入原语关闭;`EmbeddedAsarIntegrityValidation` + `OnlyLoadAppFromAsar` + `CookieEncryption` 开启。sidecar 走 utilityProcess 不受影响。`RunAsNode` 关闭后 Electron helper 在打包态永远不是 Node(#1891):引擎围栏派生的 Node 子进程(fork、写探针、围栏文件工作进程)一律跑随包的 `connector-launchers/node/bin/node`,这份 Node 在本代 fork 前已按 `runtime.json` 逐字节核对 SHA-256,核不过 main 拒绝 fork;它读不了 `app.asar`,所以文件工作进程 `out/main/execution-file-worker.js` 自包含、解包在 `app.asar.unpacked`(afterPack 与 packaging gate 核对)。`ELECTRON_RUN_AS_NODE` 只剩未打包 dev 树里没有这份 Node 时的回退(dev Electron 的 fuse 未关)与测试夹具。
- **entitlements 收紧**(`resources/entitlements.plist`):移除 `disable-executable-page-protection`、`allow-dyld-environment-variables`、`disable-library-validation`(dylib 注入组合);保留 `allow-jit`/`allow-unsigned-executable-memory`(V8)+ `audio-input`。**若签名包 native 模块(node-pty/ghostty)加载失败 → 仅回补 `disable-library-validation` 一项并在此记账。**
- **打包态 CSP + 回环-only CORS**(C24,`renderer-security.ts`):没有环境逃生门(#1850)。打包态同样不读其它开发开关(界面地址 `ELECTRON_RENDERER_URL`、截图 `CODEPUPPY_SHOT*`、目录短路 `CODEPUPPY_OPEN_DIR`)、不开 9222 远程调试端口(`env-injection-guard.ts`);要在打包版上用 CDP,启动时直接传 Chromium 的 `--remote-debugging-port`。
- **引擎进程围栏**(REQ-159 `#1321`,2026-09-09):引擎 sidecar 在 import 引擎前用自己的 N-API 模块
  `sandbox_init` 把整个进程关进 seatbelt,派生的 shell / MCP / LSP / PTY 全部继承;可写集 = 工作区并集 +
  应用目录 + 引擎缓存根(`packages/ext/host/main/process-fence-profile.ts`,唯一权威)。
  **失败形态是「引擎起不来 + 可读原因」,不是「没有围栏但照常服务」**:main 日志 `process fence plan FAILED …`
  或 sidecar 的 `process fence: …` 就是它。排障:①`Contents/Resources/codepuppy-fence/codepuppy_fence.node` 在不在、
  `lipo -archs` 两片、`codesign -dv` 同 Team;②`~/code-puppy` 是不是目录;③日志里 `process fence planned:` 那行
  的 dropped / excluded。用户可见代价(如实披露,基线 §五 子票 4):围栏内 set-ID 二进制(`ps` / `top` …)
  不可 exec;登录 shell 写 `$HOME` 下 rc 产物(`.zcompdump` 等)会静默不落盘;非 zsh 用户的 history 文件不在可写集。
  用户打开的**新**文件夹要到下次启动才可写(启动时取并集,U2 裁决)。
- 定制中心故障呈现：扩展视图返回警告或安装记录读取失败时，页面顶部显示列表可能不完整的提示；其余页签仍可浏览，读取恢复后提示消失。
- 验证清单(每次签名发版):stapler validate + spctl ✓ → 启动 → 终端(WASM+PTY)→ diff → 流式会话 → 定制中心 → 登录/账户 → 更新器检查 → **进程围栏**(引擎起来 = 围栏装上了;在项目外写一个文件必须 `operation not permitted`,项目内落盘)。
- Code Puppy 契约 RC-L3:`packaged app rejects a token whose purpose does not match the route as a visible auth failure`。本项须在真实 packaged executable 上执行并把证据落 `docs/verification/`;#224 只提供 fixture、运行时断言与持久 `role=alert` 边界,不代跑打包。
- **CAS GC worker(REQ-102 #367,L3 项;裁决 Q6 —— bench 总耗时不能证明 main 占用,须按下列五步)**:
  1. 确认 `app.asar/out/main/ext-cas-gc-worker.js` 存在(`npx @electron/asar list <app>/Contents/Resources/app.asar | grep ext-cas-gc-worker`);
  2. packaged app 对隔离 heavy fixture(可用 `packages/ui-mac/scripts/bench-cas-gc.ts` 的 heavy 档参数造店)实际触发一轮(等 5 分钟首跑或临时把 `CAS_GC_INITIAL_DELAY_MS` 建包为短值);
  3. 观察日志出现 `[cas-gc-scheduler] gc-success` 结构化摘要(worker 真跑通、非 gc-exception);
  4. 同时记录 main 事件循环最大延迟或 UI heartbeat,判定 **<100ms**(GC 期间 UI 无可感知冻结);
  5. 该 RC 的执行结果落 `docs/verification/`(唯一权威落点;此处只维护步骤,不存活跃结果)。
- **耦合面复核**(C14):renderer 不 import 任何上游前端包(ADR-056;`bun scripts/assert-frontend-design-system.ts` 的模块图规则判)。

## 6. 原生客户端（0.4.0 起）：签名、公证、磁盘映像和更新源

> 2026-12-30 按源码 `5df2616ce8` 和候选包 p22f 读出。原生包没有做过正式签名、公证和装订。§1 的 `release:prep`、`release:cut`、`release:verify` 都指向 `packages/ui-mac/scripts/`（`package.json:32-34`），只打旧客户端的包。
> 真机检查见 [原生客户端真机与外部服务验证手册](native-device-verification.md)。能不能替换 0.3.10 见 [T26 替换条件](../verification/2026-12-22-c6-t24-t25-t26-readiness/README.md#t26替换条件)。

候选包 p22f 在本机 `~/.cache/cp-native-u30/package/candidates/p22f/native267/`，源提交 `8a0480a3b5`，指纹 `a9b4cb028beb…`（`candidate.json`）。正式签名会改变指纹，所以签过名的包要重新验收（§6.1）。

### 6.1 签名、公证、打包、核对、上传：一步一条命令

脚本在 `scripts/native-release/`，2026-12-30 写成。当天用 p22f 演练过一次，五步走通，约 95 秒（工具是 `78e9b2d805`，记录在本机 `~/.cache/cp-native-u30/evidence/final-p22c/release-dry-run/`）；之后五步都改过，还没有再演练。没有用真证书和真钥匙跑过，也没有问过苹果和 GitHub。用真证书、真钥匙和 `--go` 之前，要有负责人的同意（§6.4）。演练不用。

先构建候选包并验收，只能在 Apple 芯片的 Mac 上跑。发布用的必须带 `CODEPUPPY_SIGN=1`：带了，应用里复制出来的版本信息写「正式发布」，`candidate.json` 的 `origin` 是 `release`；没带就是「本机构建」和 `local`。签名改不了这句话，所以 `sign` 不用真证书签 `local` 的包，也不签没有这一项的包。p22f 就没有带。

```sh
C=~/codepuppy-release/candidate   # 候选包，放在仓库外面
R=~/codepuppy-release/0.4.0       # 五步共用一个文件夹，放在仓库外面

# 0 构建，接着把验收跑一遍
CODEPUPPY_SIGN=1 bun scripts/native-package/prove-candidates.ts --build native267 --out "$C" --released <0.3.10 的 codepuppy-mac-arm64.zip>

# 1 签名。先复制一份候选包，原来的不动
CODEPUPPY_SIGN_IDENTITY="Developer ID Application: <名字> (RQX6X6A635)" \
  bun scripts/native-release/sign.ts --candidate "$C/native267" --release "$R"

# 签的就是验收过的那一个：两条各打印一行，指纹要相同
grep -oE '"input": "[0-9a-f]{64}"' "$R/sign.json"
grep -rhoE '"bundleSha256": "[0-9a-f]{64}"' "$C"/runs/*/evidence | sort -u

# 到这里先重新验收签过名的包，命令在下面，过了再往下

# 2 公证、装订，同时做 DMG 和 ZIP。三个变量和旧端同名，source ~/.codepuppy-signing/signing.env 就有
APPLE_API_KEY=<.p8 文件> APPLE_API_KEY_ID=<编号> APPLE_API_ISSUER=<编号> \
  bun scripts/native-release/notarize.ts --release "$R"

# 3 打包：latest-mac.yml、发布清单和它的签名
CODEPUPPY_RELEASE_MANIFEST_KEY=<钥匙文件> bun scripts/native-release/pack.ts --release "$R"

# 4 像用户那样取出来核对
bun scripts/native-release/verify.ts --release "$R"

# 5 不带 --go 只列出要传什么、还缺什么；带上才上传，而且只传成草稿
bun scripts/native-release/publish.ts --release "$R"
bun scripts/native-release/publish.ts --release "$R" --go

# 6 公开之前，把用了 LGPL 的部分的源码包也放进同一个草稿：许可要求源码和应用能从同一处拿到。
#   版本以包里 NOTICE.txt 写的为准；再跑一次第 5 步会把它们当成多出来的文件报出来，所以放在最后
curl -fLO https://ftp.gnu.org/gnu/libiconv/libiconv-1.18.tar.gz
python3 -m pip download --no-deps --no-binary :all: lxml==6.1.3
gh release upload <标签> libiconv-1.18.tar.gz lxml-6.1.3.tar.gz --repo <仓库>
```

| 步骤 | 做什么 | 留下什么 | 什么时候停 |
|---|---|---|---|
| `sign` | 先复制候选包，查的和签的都是这份复制品。从里到外给每个程序签名（§6.2），重写三份摘要清单、`runtime-manifest.json` 和 SBOM，最后签应用，再逐个核对 | `signed/`，仍是一个候选包 | 候选包在 `$R` 里面，或 `$R` 在候选包里面（这时什么都没写）；候选包被改过；有程序签得不对（列出名字）；要用真证书签，而包是带着未提交的改动构建的，或者自称本机构建 |
| `notarize` | 应用送苹果并装订；做 DMG（应用和「应用程序」快捷方式），签名，送苹果并装订；压 ZIP | `notarized/`，也是一个候选包；记录里有每次提交的编号和结果 | 苹果拒绝，附它的日志。60 分钟没有结果，或苹果说没有这次提交，就重交，最多两次 |
| `pack` | 原样取来 ZIP 和 DMG，写更新源、SBOM、清单和签名 | `packed/`，就是要上传的六个文件 | 钥匙不是客户端信任的，或应用没有公证、装订 |
| `verify` | 先核对清单签名和每个文件，再解开 ZIP、只读打开 DMG，逐个文件比对应用，核对版本、构建号、提交、签名和公证票 | 只有记录 | 有一处不同 |
| `publish --go` | 建草稿，上传，全部下载回来比对摘要，打印公开用的命令和发布后的核对命令。它自己不会公开 | 只有记录 | 是演练包；同名发布已经公开；同名草稿是另一个提交的（说出是哪个，给出删除它的命令，自己不删）；读回来的文件或提交不同 |

- 每步在 `$R` 里写一份 `<步骤>.json`：输入和输出的摘要、提交、证书名、结果、时间。前一步没有记录、失败了、是另一个包的，或文件被改过，下一步都不开始。每一步都能重做，失败过也不用先清理；重做后它后面的几步也要重做。
- 重做只换掉这一步自己以前放进去的文件（名单在 `$R/.signed.made` 这样的文件里，别删）。文件夹里多了别的，或有文件被改过，它列出名字就停下，什么都不动：把那几样或整个文件夹挪走，再做一次。
- 演练：第 1 步用 `CODEPUPPY_SIGN_IDENTITY=-`，后面四步照旧，什么钥匙都不用，自称本机构建的包也行。它做临时签名，不问苹果，清单用只活一次的钥匙，`--go` 会被拒绝。演练出来的应用不要启动：没有团队签名时，硬化运行时会拒绝它自己的库（推断，没有试）。

**第 1 步以后：重新验收签过名的包。** 签名改变每个程序和应用指纹，硬化运行时还会限制程序能做的事，所以送苹果之前要重跑。在构建它的那个提交上跑。证据放在 `signed/` 外面，否则下一步会当成包被改过；重跑换一个空文件夹。

```sh
S="$R/signed/Code Puppy.app"; V="$R/evidence/signed"

# 主程序和引擎启动，各自加载的库
bun scripts/native-package/verify-candidate.ts --bundle "$S" --evidence "$V"
# Python 做文档、uv 和 npm 启动的连接器、视频、电脑操作驱动
bun scripts/native-package/verify-services.ts --bundle "$S" --evidence "$V"
# 一个人从头用到尾，包括命令、终端和包管理器
bun scripts/native-package/verify-t22-t25.ts --bundle "$S" --evidence "$V"
# 对话里的搜索（rg），授权前后各开一个终端
bun scripts/native-package/verify-permissions.ts --bundle "$S" --evidence "$V/scenes" \
  --scene only_the_tools_of_the_chat_itself_leave_the_fence --scene a_folder_is_opened_for_what_starts_after_it_and_for_one_project
# 亮屏：先准备；再跑约 10 分钟，这段时间没有人碰电脑
bun scripts/native-package/verify-on-screen.ts --bundle "$S" --evidence "$V" --prepare
bun scripts/native-package/verify-on-screen.ts --bundle "$S" --evidence "$V" --wait 30

# 没有用例的两样，直接问程序，要打印 ab 和 7。-B 让 Python 不往包里写文件
E="$S/Contents/Resources/runtimes/engine"
echo ab | "$E/ripgrep/rg" -P '(?<=a)b'
"$E/office-runtime/bin/python3" -I -B -c 'import ctypes; print(ctypes.CFUNCTYPE(ctypes.c_int)(lambda: 7)())'

# 验的就是签过名的这一个：两条各打印一行，指纹要相同
grep -oE '"bundleSha256": "[0-9a-f]{64}"' "$R/signed/candidate.json"
grep -rhoE --include='*.json' '"bundleSha256": "[0-9a-f]{64}"' "$V" | sort -u
```

**第 2 步以后：再开一次装订过的包。** 程序没有变，只多一张票 `Contents/CodeResources`，所以跑一条就够：

```sh
bun scripts/native-package/verify-candidate.ts --bundle "$R/notarized/Code Puppy.app" --evidence "$R/evidence/notarized"
```

票只能在这一个位置，开头要是 `s8ch`，清单也要说装订过，否则不打开（`scripts/native-package/candidate.ts:142,181`、`detached.ts:101`）。本机 12 个别家的装订过的应用都是这样开头，自己的包还没有装订过。

`notarized/release/` 里的 ZIP 和 DMG 就是要上传的那两个。上面的命令看不到两件事，上传前拿这个 DMG 在另一台 Mac 上手工做：

- 签过名的主程序开着窗口能不能用。亮屏那一组先把自己的拷贝改成临时签名（`codepuppy-desktop/tests/scenarios/on_screen_packaged.rs:215`），`verify-candidate.ts` 启动它时不开窗口。照[真机手册](native-device-verification.md#12-逐条检查) M1、M2 做。
- 电脑操作真的点一下。`verify-services.ts` 只到「系统还没有授权」为止。在「系统设置 → 隐私与安全性」允许辅助功能和屏幕录制，让对话点一下「文本编辑」，再按停止。

### 6.2 包里每个程序现在的签名

`codesign -dv` 逐个读 p22f，共 71 个 Mach-O 文件，全部是临时签名。下面的路径省略 `Contents/Resources/runtimes/engine/`。最后一列是 `sign` 给的（`scripts/native-release/signatures.ts`），每个文件都另有硬化运行时和时间戳。

| 程序 | 现在的硬化运行时 | 现在的权限 | 正式签名时的权限 |
|---|---|---|---|
| `Contents/MacOS/Code Puppy` | 没有 | 没有。`Info.plist` 的用途说明只有辅助功能和控制其他应用两条（`build-candidate.ts:126-127`）；应用里的网页拿不到摄像头和麦克风（`crates/codepuppy-platform/src/web_surface/webkit.rs:1482`） | automation.apple-events（`scripts/native-release/app-entitlements.plist`）：`Info.plist` 写了控制其他应用的用途。硬化以后没有这一项，系统不弹授权框，直接拒绝（按苹果的规则推断，没有实测） |
| `node/bin/node` | 有 | `packages/ext/resources/connector-node-entitlements.plist`：allow-jit、allow-unsigned-executable-memory、disable-library-validation | 同左，同一份文件 |
| `cua-driver/cua-driver` | 有 | `packages/ext/resources/cua-driver-entitlements.plist`：automation.apple-events | 同左，同一份文件 |
| `codepuppy-fence/codepuppy-package-manager` | 有，另有 restrict 和 kill | 没有 | 没有；restrict 和 kill 照旧 |
| `ripgrep/rg`、`assets/ripgrep/rg`、`connector-launchers/uv/{uv,uvx}`、`assets/opencode-pty/opencode-pty`、`assets/@lydell/…/spawn-helper`、`office-runtime/bin/python3.11`、`video-mcp/helpers/vision` | 没有 | 没有 | 没有 |
| 59 个动态库和模块：office-runtime 49、assets 5、video-mcp 4、codepuppy-fence 1 | — | — | 没有 |

- 公证要求每个程序都有硬化运行时（旧端的打包配置也这样写，`packages/ui-mac/electron-builder.config.ts:152`）。加上以后，Python、终端助手和 `uv` 还能不能加载自己的库，没有试过。0.3.10 给随包程序 allow-jit 和 allow-unsigned-executable-memory（`packages/ui-mac/resources/entitlements.plist:10-12`），这里没有给，因为没有看到谁需要。先试 `rg -P` 和 Python 的 ctypes 回调（命令在 §6.1）；真的需要，再只给那一个程序加。
- 应用有了团队签名，包管理器助手必须是同一个团队，否则围栏外的包管理器命令会被拒绝（`crates/codepuppy-platform/src/package_managers/claims.rs:282-287,438`）。`sign` 用同一个证书签它并核对。这是从代码读出的，没有实测。
- 顺序是从里到外：内层程序和库 → 重写摘要清单 → 应用 → 应用公证、装订 → DMG 签名、公证、装订 → ZIP → 发布清单。

### 6.3 更新源和钥匙

| 谁在更新 | 读什么 | 信什么 |
|---|---|---|
| 0.3.10 | `latest-mac.yml`，依次问 `github-hk.codepuppy.cn` 和 `github.com`（`packages/ext/host/main/codepuppy-environment.ts:34-37`）；正式版不看预发布（`packages/ui-mac/src/main/updater.ts:88`） | Developer ID 签名，加正式钥匙签的发布清单（`packages/ui-mac/src/main/updater.ts:208-221`） |
| 0.4.0 起 | 只读签过名的 `codepuppy-release-manifest.json` 和 `.sig`（`crates/codepuppy-platform/src/system/app_update.rs:48-49`），地址同上（`apps/desktop/src/composition/system.rs:42-43`） | `docs/contracts/desktop-release-manifest.trust.json` 里的钥匙，加同一团队、同一类证书和系统来源检查（`crates/codepuppy-platform/src/system/app_update/installed_app.rs:5-7`）；新版 60 秒没画出窗口就换回旧版（:29） |

两边的地址都写死，没有换到测试地址的开关。所以从真实的 0.3.10 更新一次，要先有一个公开的正式发布。

### 6.4 要负责人给什么

材料只看了名字，没有读内容。

| 材料 | 2026-12-30 在这台 Mac 上 | 还缺 |
|---|---|---|
| Developer ID 证书 | 有。`security find-identity -v -p codesigning` 列出团队 `RQX6X6A635` 的 Developer ID Application | 同意用它签原生包 |
| 公证用的 App Store Connect 钥匙 | 有，在 `~/.codepuppy-signing/` | 同意把包交给苹果公证 |
| 发布清单的正式钥匙 | 有，`~/.codepuppy-signing/release-manifest-ed25519.pem` | 同意用它签 0.4.0 的清单 |
| 公开发布 0.4.0 | 没有授权。升级计划写明生产发版、切流、退役旧客户端都未授权（规格仓 `docs/specs/codepuppy-native-upgrade/plan.md:19,21`，`f695c47`） | 明确的发布授权 |
