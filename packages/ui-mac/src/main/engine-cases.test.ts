// 起真引擎(嵌入式引擎 / 子进程里的引擎)的 *.cases.ts 的宿主表(ADR-0014:原来每个 cases 文件一个单用例宿主文件,并成这一张表)。
// 每行在独立的 `bun test` 子进程里跑一个 cases 文件:它们 mock electron / 改进程级全局,bun 的 mock.module 在同一进程
// 里会泄漏到后续文件,所以不能直接放进整包运行。每行断言:退出 0、恰好 `pass` 条通过、0 条失败、恰好跑了 1 个文件
// (子进程一条用例都没跑却 exit 0 时 `0 fail` 恒成立,只看失败数会放行);到 `timeout` 还没结束就杀掉子进程判红。
// 每行的条数是这张表的判据,整张表的行数登记在 scripts/gate-files.tsv。
import { expect, test } from "bun:test"
import { join } from "node:path"
import { prepareEngineNpmPackages } from "../../test-component/engine-npm-cache"

const UI_MAC = join(import.meta.dir, "../..")

// `npm`: public packages the case's engines start as `npx <specifier>` in more than one Location; the host installs each
// once and every Location runs that install, as the sidecar's prepared launch does in production (engine-npm-cache.ts).
type Host = { title: string; cases: string; pass: number; args?: string[]; cwd?: string; timeout: number; npm?: string[] }

const HOSTS: Host[] = [
  { title: "决定记录:路径、通道、围栏、start() 选项、注入文档、引擎里的 ext / 供应商 / 云 MCP 缺席(#1897)/ 账户分区 / 出网归类、两个凭据头(bootstrap-launch-parity.engine.cases.ts,1 条)", cases: "src/main/bootstrap-launch-parity.engine.cases.ts", pass: 1, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "shell 子进程从文档收到全局根、三份技能路径照常展开、sidecar 进程无该变量(bootstrap-shell-env.engine.cases.ts,1 条)", cases: "src/main/bootstrap-shell-env.engine.cases.ts", pass: 1, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "真执行事件唤醒存档上报、turn 体是这一轮的话;反向臂:事件流里没有旧名字、按旧名字订阅什么都等不到(chat-archive-engine.cases.ts,2 条)", cases: "src/main/chat-archive-engine.cases.ts", pass: 2, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "#1897 cloud-native G1/G2:聊天里模型调 cloud_web_search 与 cloud_image_generate,经 main 的生产执行面打到本机桩、显示快照是云卡片、图片哈希一致;引擎里没有 codepuppy MCP、模型工具表里没有云 MCP 时代的名字(cloud-native-tools.engine.cases.ts,2 条)", cases: "src/main/cloud-native-tools.engine.cases.ts", pass: 2, args: ["--timeout", "150000"], timeout: 300_000 },
  { title: "own plugin completes its task in the real engine and is removed whole", cases: "src/main/created-plugin.engine.cases.ts", pass: 1, args: ["--max-concurrency", "2", "--timeout", "120000"], timeout: 180_000 },
  { title: "宿主不装载项目与 HOME 插件,Code Puppy 全局插件与用户 deny 照常(engine-plugin-policy.engine.cases.ts,6 条)", cases: "src/main/engine-plugin-policy.engine.cases.ts", pass: 6, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "核验过的身份 + 摘要不同的 enabled 记录:三档零询问、照常执行;用户设成询问照旧问;#1897 原生云工具:只读两档状态查询零询问、付费工具先问(hub-read-approval-verified.engine.cases.ts,2 条)", cases: "src/main/hub-read-approval-verified.engine.cases.ts", pass: 2, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "真引擎的 capabilities.input.image:直连按目录、平台一律不能、自定义只认用户声明;删掉注入的输入能力 ⇒ 包括非视觉模型都退回上游默认 image:true;`#1896` L2:limit 逐模型等于目录值,去掉内联 limit 即不等;O4:真请求的 max_tokens 取目录上限、不越过剩余窗口,去掉内联 limit 回落 32000(image-input-capability.engine.cases.ts,6 条)", cases: "src/main/image-input-capability.engine.cases.ts", pass: 6, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "A2 actual package install reaches two Locations and rebuild (two real-engine cases)", cases: "src/main/install-from-source.engine.cases.ts", pass: 2, args: ["--max-concurrency", "2", "--timeout", "180000"], timeout: 360_000, npm: ["@playwright/mcp@latest"] },
  { title: "#2000 F9 a connector waiting for its first use: tools and prompt command offered after rebuild, desktop told on enable, tools gone when off or uninstalled, off → on starts nothing, 重连 restarts, a failed first start takes them away (mcp-first-use.engine.cases.ts, six cases)", cases: "src/main/mcp-first-use.engine.cases.ts", pass: 7, args: ["--timeout", "120000"], timeout: 400_000 },
  { title: "ADR-045 接缝在 OpenCode 2 上:进上下文、改写即更新、删掉即不再生效;不列进配置 ⇒ 0 段(memory-seam.engine.cases.ts,2 条)", cases: "src/main/memory-seam.engine.cases.ts", pass: 2, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "desktop package lifecycle uses main IPC, the real ext scheduler and sandbox engine", cases: "src/main/package-hub-lifecycle.engine.cases.ts", pass: 11, args: ["--max-concurrency", "2", "--timeout", "180000"], timeout: 240_000 },
  { title: "就绪探针走 2.x 路由及关闭态登录:登录前 needs_auth、登录后同名同 URL connected、换名 needs_auth、引擎拒绝 ⇒ ok:false、v1 路由拿不到状态(package-mcp-oauth.engine.cases.ts,4 条)", cases: "src/main/package-mcp-oauth.engine.cases.ts", pass: 4, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "审批超时:到期的工具部件经桌面适配器被卡片分类为审批超时,模型读到同一句(permission-ask-timeout.engine.cases.ts,1 条)", cases: "src/main/permission-ask-timeout.engine.cases.ts", pass: 1, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "平台凭据出错:读不到 ⇒ 零请求具名失败;401 / 403 ⇒ 一次 provider.auth;503 对照 ⇒ 看得见重试(platform-credential-error.engine.cases.ts,5 条)", cases: "src/main/platform-credential-error.engine.cases.ts", pass: 5, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "BC5 recorded entrypoints use the real desktop install entry and engine (five cases)", cases: "src/main/plugin-entrypoints.engine.cases.ts", pass: 5, args: ["--max-concurrency", "2", "--timeout", "180000"], timeout: 240_000 },
  { title: "production relay wiring", cases: "src/main/relay-wiring.cases.ts", pass: 3, args: ["--max-concurrency", "2"], timeout: 120_000 },
  { title: "#1647 AC1:等审批时停引擎 ⇒ 这一轮被释放、工具零执行(sidecar-stop-pending-approval.engine.cases.ts,3 条)", cases: "src/main/sidecar-stop-pending-approval.engine.cases.ts", pass: 3, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "凭据经装载前拉取从内存表来;运行中新增 / 删除 / 表与盘不同都按表;扣住的回复不让另一 Location 用旧值;超时与端口关闭不用旧表、超时后推当前整表并请求 credential-recovery 重载(不重启引擎);存放点里一项读不出不挡引擎(stored-credentials.engine.cases.ts,4 条)", cases: "src/main/stored-credentials.engine.cases.ts", pass: 4, args: ["--timeout", "200000"], timeout: 400_000 },
  { title: "续期热应用:令牌 A ⇒ A、热应用 B ⇒ B、删文件 ⇒ 具名失败零请求、令牌不进日志与响应;不装 ext ⇒ 占位值被拒(token-hot-apply.engine.cases.ts,2 条)", cases: "src/main/token-hot-apply.engine.cases.ts", pass: 2, args: ["--timeout", "150000"], timeout: 300_000 },
  { title: "无人值守运行的真实入口证据(unattended-run.engine.cases.ts)", cases: "src/main/unattended-run.engine.cases.ts", pass: 20, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "账户态工具表:代付与登出两条都在(原生云工具调用时才判登录)、kill-switch 两条都不在;去掉注入的 deny 即回来(websearch-account-tool-table.engine.cases.ts,4 条)", cases: "src/main/websearch-account-tool-table.engine.cases.ts", pass: 4, args: ["--timeout", "120000"], timeout: 400_000 },
  { title: "Exa 结局诚实:出错 ⇒ 具名失败、D ⇒ 原文、零命中 ⇒ 没搜到、429 ⇒ 具名失败,两两不同;不装 ext ⇒ D 塌成没搜到(websearch-honest.engine.cases.ts,7 条)", cases: "src/main/websearch-honest.engine.cases.ts", pass: 7, args: ["--timeout", "120000"], timeout: 300_000 },
  { title: "spawnLocalServer really archives an oversized engine log before it forks the sidecar", cases: "test-component/req053-spawn-rotation.cases.ts", pass: 3, timeout: 120_000 },
  { title: "spawnLocalServer refuses fork when dangling sweep has not been credited", cases: "test-component/req053-spawn-throat-latch.cases.ts", pass: 2, timeout: 120_000 },
]

test.each(HOSTS)(
  "$title",
  async ({ cases, pass, args = [], cwd = ".", timeout, npm }) => {
    const packages = npm ? await prepareEngineNpmPackages(npm) : undefined
    const child = Bun.spawn([process.execPath, "test", ...args, join(UI_MAC, cases)], {
      cwd: join(UI_MAC, cwd),
      env: packages?.env ?? process.env,
      stdout: "pipe",
      stderr: "pipe",
    })
    const guard = setTimeout(() => child.kill(), timeout)
    const [stdout, stderr, exitCode] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]).finally(() => packages?.close())
    clearTimeout(guard)
    const output = `${stdout}${stderr}`
    expect(exitCode, output).toBe(0)
    expect(output.match(/^\s*(\d+) fail$/m)?.[1], output).toBe("0")
    expect(output.match(/^\s*(\d+) pass$/m)?.[1], output).toBe(String(pass))
    expect(output.match(/Ran \d+ tests? across (\d+) files?/)?.[1], output).toBe("1")
  },
  460_000,
)
