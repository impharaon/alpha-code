---
id: VERIFY-2026-12-23-t09-clean-root-coexistence
title: "T09 纯净数据根、隔离钥匙串与真实旧端并行"
kind: verification
status: active
summary: "在 macOS arm64 上用一次性钥匙串默认验证系统凭据往返，并让真实的 Electron 旧端与编译好的原生桌面在同一个临时主目录里同时运行、各写各的数据，强杀原生端后旧端继续正常写入。"
owners: [owner]
last_reviewed: 2026-12-23
---

# T09 纯净数据根、隔离钥匙串与真实旧端并行

基线 `alpha-code@6901d04a06`，被测提交见记录里的 `sourceCommit`。依据 ADR-026#platforms、ADR-052#package、ADR-053#roots、ADR-059#runtime、ADR-060#boundaries、ADR-062#governance。机器可读记录见 [t09-evidence.json](t09-evidence.json)。

| AC | 结论 | 依据 |
| --- | --- | --- |
| AC-13 系统钥匙串往返 | macOS 通过 | 原来默认跳过的用例改为默认运行：写入、读回、换账户打不开、篡改打不开、删除后打不开 |
| AC-16 新旧并行 | macOS 通过，边界见下文 | 真实旧端主入口与原生程序同时运行，互不读写，强杀原生端后旧端继续写入并正常退出 |
| AC-21 / U-15 纯净数据根 | macOS 通过 | 旧端数据就在标准位置时，原生端仍从空白开始，没有带入 `default.dat` 或任何旧端内容 |

## 复现

```sh
cargo test --manifest-path codepuppy-desktop/Cargo.toml --locked --offline -p codepuppy-platform
cargo test --manifest-path codepuppy-desktop/Cargo.toml --locked --offline -p codepuppy-desktop --test candidate_packaging_and_backup
bun scripts/native-package/verify-coexistence.ts
```

第三条在已有构建时约半分钟；`packages` 有改动时会先重新构建旧端。只有全部成立才会写记录。

## 钥匙串

每次运行新建一个随机名称、随机密码的钥匙串文件，用完即删，中途失败也会删。所有 `security` 命令都指明这个文件，并使用临时主目录，所以不会改机主的默认钥匙串和搜索列表，也不会弹窗。把 `~/Library/Keychains`、授权服务和弹窗服务全部禁掉后，两个用例照样通过。

## 并行运行

旧端是 `packages/ui-mac` 自己构建出来的主入口，运行在它依赖的 Electron 上，通过页面所用的 `window.api` 操作。顺序如下：

1. 旧端先启动并开始写设置、`packages.db` 和定时任务。
2. 原生程序首次启动（`--headless-smoke`）。随后原生端持续写设置、装包并执行到点任务，两端同时工作。
3. 用 SIGKILL 强杀原生端，旧端必须继续写入。
4. 原生程序启动随包引擎（`--engine-smoke`），再在强杀留下的数据上重新启动。
5. 旧端再写一段时间，确认原生数据根逐字节不变，然后让旧端正常退出。

| 核对项 | 结果 |
| --- | --- |
| 同时工作期间的写入 | 旧端 20 次，原生端 54 次 |
| 原生端被强杀后旧端的写入 | 29 次，全部成功，退出码 0 |
| 两端账本完整性 | 都是 `ok`，内容与各自报告的一致 |
| 两端都打开过的文件 | 0 |
| 带有对方内容的文件 | 0 |
| 到点任务 | 两端各执行 1 次，没有互相执行 |
| 退出后残留的进程 | 0 |
| 显示过的窗口、抢到前台的次数 | 0、0 |
| 连到本机以外的连接 | 0 |
| 机主资源库里新增的名称 | 0 |

原生端读写旧端数据、`~/Library/Keychains` 或 `~/Library/Application Support` 时，由内核直接终止；脚本每次先用一个越界的读取证明这条限制有效。脚本也做过反向验证：故意放入旧端的 `default.dat`、原生端的账户名和一个残留进程，三项都被报告，运行失败。

旧端启动时会清理无主的 Docker 容器，而它用的是本机固定的 Docker 接口，改主目录挡不住。脚本因此拦下旧端主进程的这类连接，记录里的 `refused` 就是被拦下的请求。

## 没有证明的部分

- 原生端持续写入的那一段跑在测试程序里，用的是与桌面程序相同的库。桌面程序本身没有不开窗的保存入口，这里只证明了它的首次启动、引擎启动和重新启动。
- 原生程序是调试构建，不是签名候选包。候选包的验证见 [T09 / T23](../2026-12-22-t09-t23-candidate-g10/README.md)。
- 旧端用 `OPENCODE_TEST_ONBOARDING=1` 运行，数据根在它自己的临时目录里，再链接到标准位置供原生端「看见」。它是开发渠道的未打包构建，不是机主安装的正式版。
- 旧端的到点任务确实被触发并记录了 1 次，但状态是 `failed`：隔离环境里没有登录，也没有可用模型。原生端的任务使用测试时钟和模拟引擎。
- 启动引擎时不能再套一层内核限制，这一步只靠采样观察它打开的文件，极短的访问可能漏掉。网络连接同样是采样观察。
- macOS 按应用标识统一保存偏好设置，不受临时主目录影响。脚本给 Electron 副本换了专用标识，并在结束时删掉这份偏好。
- 没有在 Windows 上运行。

## 顺带发现

未打包的旧端构建在当前基线上无法直接启动：`packages/ui-mac/src/main/runtime-resources.ts` 按自身位置向上两层找资源，而构建把它放进了更深一层的 `out/main/chunks/`，于是去找不存在的 `out/resources`。启动失败时没有窗口，也没有日志。脚本只在临时副本里补上链接，没有改动旧端代码。打包后的版本走另一条路径，不受影响。
