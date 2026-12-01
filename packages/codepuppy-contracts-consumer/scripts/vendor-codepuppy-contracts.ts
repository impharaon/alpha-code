#!/usr/bin/env bun

import { createHash } from "node:crypto"
import { existsSync } from "node:fs"
import { dirname, resolve } from "node:path"
import { fileURLToPath } from "node:url"

// #754: every git call below targets a *sibling* repository, so none of them may inherit this
// repository's git environment. `git push` exports GIT_DIR into the hook process and GIT_DIR beats
// `-C` — see git-cross-repo.ts for the measurement and why the variable list is git's, not ours.
import { gitInRepository } from "./git-cross-repo"

// One entry per upstream contract publisher. Each pins an immutable commit and owns its own lock
// file, vendor subtree, and staged-source directory. `vendor` re-copies bytes from a staged checkout
// of the pinned commit and rewrites that lock; `--check` (the merge gate) re-hashes the vendored
// bytes against the lock and, when a staged checkout is present, against the upstream bytes too.
const UPSTREAMS = [
  {
    // #1775: VideoUnderstandingV1 is capability-scoped; other platform pins do not move.
    // Pinned from #621's merged successor (#623); the schema SHA is the r7/r8 artifact.
    repo: "impharaon/alpha-platform",
    commit: "2626e2f5f8183a78da438db4654572928862f126",
    lock: "alpha-platform-video-understanding.lock.json",
    vendor: "vendor/alpha-platform-video-understanding",
    sourceEnv: "CODEPUPPY_PLATFORM_VIDEO_CONTRACT_SOURCE",
    sourceDefault: ".upstream-video-contracts",
    sourcePrefix: "contracts",
    commitBound: true,
    files: [
      "v1/video-understanding.schema.json",
      "v1/fixtures/video-understanding/input.json",
      "v1/fixtures/video-understanding/result.json",
      "v1/fixtures/video-understanding/job-inline.json",
      "v1/fixtures/video-understanding/job-artifact.json",
      "v1/fixtures/video-understanding/models-test-price.json",
      "v1/fixtures/video-understanding/input-unknown-model.json",
      "v1/fixtures/video-understanding/input-unknown-field.json",
      "v1/fixtures/video-understanding/result-negative-usage.json",
      "v1/fixtures/video-understanding/models-missing-price.json",
    ],
  },
  {
    // #640 / platform#101: bumped off bcc60bbf for the Ledger V1 hard cut. `LedgerEntryV1` is now the
    // append-only ledger fact (seq/op_id/kind/domain/signed amount/created_at ms); the old mutable
    // {id,type,title,amount_fen,status} row is gone at an unchanged schema_version — a breaking
    // in-place cut with no compatibility shim, so this pin and the desktop decoder move together.
    //
    // platform#177: bumped again for the one-shot token-contract change. `TokenClaimsV1` gained a
    // sixth `oneOf` branch (`mcp_access`, issued to third-party MCP clients) and a new
    // `account.keys.manage` purpose. Only the schema file's bytes move; nothing this repository
    // decodes changes shape. This repository is a CONSUMER of the new branch in one direction
    // only — it must keep rejecting it (see src/contracts.test.ts), because `decodeTokenClaims`
    // is the desktop's own credential path and an `mcp_access` token is not one of ours.
    //
    // #400 / platform#255(REQ-109): breaking cut, desktop moves with it in the same PR.
    // `CloudJobRequestV1` both branches now REQUIRE `idempotency_key` (`^[A-Za-z0-9._-]{8,128}$`,
    // full-string anchors); the public status enum gains a seventh value `cancelling` shared by
    // `CloudJobStatusV1` and `ArtifactListV1`; `CloudJobAcceptedV1.idempotent_replay?` and
    // `CloudJobStatusV1.reason?: "dispatch_dead"` appear; `CloudJobCancelResultV1` is new and is
    // the server-side decidable cancel outcome the desktop must decode before showing anything
    // as cancelled. Five fixtures join the vendor set: the cancel-result and cancelling-status
    // producers, and the three invalid idempotency-key fixtures (missing / charset / trailing
    // newline) that keep the desktop's own guard aligned with upstream's rejection set.
    //
    // alpha-web#283(REQ-236):令牌签发方 / 受众一次切到 `codepuppy-web` / `codepuppy-platform-*`,只认新值。
    // 本 pin 前移到 alpha-platform 分支 feat/283-codepuppy-identity 的 3f2f0dd(维护窗口内以 merge commit
    // 合入,SHA 保持可达)。字节上会动的只有 wire schema(TokenClaimsV1 各分支的 iss/aud const,外加
    // 9cf67bd 之后平台自己新增的 $defs —— 桌面不解码它们)、artifact-descriptor schema、以及
    // alpha-web-22 的令牌夹具;桌面 decoder 在同一提交里改成只认新值。
    //
    // #1686 / platform#582:前移到平台合并提交 491707f,拿到云任务表单预检的 `AccountStatusV1`
    // 与它的 producer fixture(真路由 + 真 accountApp 采集)。3f2f0dd..491707f 之间已钉文件里只有 wire
    // schema 变,且只增 $defs、不改既有定义 —— 桌面已经在解码的形状一个都没动。
    //
    // #1851:前移到平台主线 7b5e4fd,吞下 491707f..7b5e4fd 之间的 wire schema 变更 —— `AccountStatusV1` 的
    // `tool.video_understand` reserve、11 个视频/供应商拒码、`PriceSnapshotV1.video_understanding` 与
    // `usage_status="void"`(桌面此前解码线上视频预检即抛 ContractIncompatibleError)。已钉文件里只有 wire schema、
    // account-status 与 byok-catalog 的 producer fixture 变;byok-catalog 那份不在本 pin。视频理解独立契约仍按
    // ADR-039 走自己的 pin,本 pin 不混动它。仓库属主一并由旧属主 jinjunnn 改为 impharaon。
    // #1847 / platform#643: PRO omits window5h; allowance refusals carry reset facts.
    repo: "impharaon/alpha-platform",
    commit: "ddb9ed26374a1b7c88d80f49d4c7e452ed977e52",
    lock: "alpha-platform-contract.lock.json",
    vendor: "vendor/alpha-platform",
    sourceEnv: "CODEPUPPY_PLATFORM_CONTRACT_SOURCE",
    sourceDefault: ".upstream-contracts",
    files: [
      "contracts/v1/alpha-wire-contracts.schema.json",
      "contracts/v1/artifact-descriptor.schema.json",
      "contracts/v1/limits.json",
      "contracts/config/environments.v1.json",
      "contracts/config/environments.v1.schema.json",
      "contracts/config/limits.v1.json",
      "contracts/config/limits.v1.schema.json",
      "contracts/v1/fixtures/producer/artifact-list.json",
      "contracts/v1/fixtures/producer/cloud-job-accepted.json",
      "contracts/v1/fixtures/producer/cloud-job-cancel-result.json",
      "contracts/v1/fixtures/producer/cloud-job-request.json",
      "contracts/v1/fixtures/producer/cloud-job-status.json",
      "contracts/v1/fixtures/producer/cloud-job-status-cancelling.json",
      "contracts/v1/fixtures/producer/ledger-page.json",
      "contracts/v1/fixtures/producer/account-status.json",
      "contracts/v1/fixtures/consumers/alpha-code-224/cloud-and-artifact.json",
      "contracts/v1/fixtures/consumers/alpha-web-22/platform-access-claims.json",
      "contracts/v1/fixtures/invalid/artifact-inline-content.json",
      "contracts/v1/fixtures/invalid/cloud-idempotency-key-charset.json",
      "contracts/v1/fixtures/invalid/cloud-idempotency-key-trailing-newline.json",
      "contracts/v1/fixtures/invalid/cloud-missing-idempotency-key.json",
      "contracts/v1/fixtures/invalid/cloud-missing-version.json",
      "contracts/v1/fixtures/invalid/cloud-unknown-field.json",
      "contracts/v1/fixtures/limits/envelope-max-exact.json",
      "contracts/v1/fixtures/limits/envelope-max-plus-one.json",
      "contracts/v1/fixtures/limits/payload-max-exact.json",
      "contracts/v1/fixtures/limits/payload-max-plus-one.json",
    ],
  },
  {
    // #681 / platform#138 / ADR-039: ModelCatalogV2 ships as its own capability-scoped artifact, so it
    // gets its own pin even though the publisher repository is the same. `GET /v1/models` now returns
    // ModelCatalogV2 only — the V1 bundle above no longer carries a model-catalog fixture, and bumping
    // the catalog generation must not force alpha-web (or the Token/Cloud/Artifact consumers) to
    // re-pin the V1 bundle. Same repo, separate commit / lock / vendor subtree / staged-source dir:
    // the loops below key on the entry, never on `repo`, so the two alpha-platform pins move apart.
    //
    // `#1556` / platform#559(REQ-237):目录升 V3(每行必填 `display`,删 `byok_providers`)并新增 BYOK 预置目录
    // `ByokCatalogV1`(`GET /v1/byok-catalog`)。两份同一个发布者、同一个消费者(catalog-refresher),所以 BYOK
    // schema 骑这一条 pin,不动 V1 bundle。源:alpha-platform PR #562(分支 feat/559-catalog-v3)的 a154d1f。
    //
    // #1754 / platform#615:前移到平台主线的 6f04c6d(PR #616),两份 schema 的 `brand` 由七家枚举改为
    // 开放字符串(1–64 个字符,`^[a-z0-9][a-z0-9-]*$`)。a154d1f..6f04c6d 之间已钉的五个文件里,除两份 schema
    // 的这一处外只有两份 producer fixture 换了现役清单内容(平台 17 个模型、BYOK 预设 catalog_version 4);
    // 桌面解码的形状没有别的变化。
    repo: "impharaon/alpha-platform",
    commit: "1bb0924a61c916d53703267828617e30134ab48e",
    lock: "alpha-platform-model-catalog.lock.json",
    vendor: "vendor/alpha-platform-model-catalog",
    sourceEnv: "CODEPUPPY_PLATFORM_MODEL_CATALOG_SOURCE",
    sourceDefault: ".upstream-model-catalog-contracts",
    // 第三份是上游发布的 **negative fixture**(上一代(V2)形状的目录,`expect: "invalid"`)。钉它是为了让
    // 「拒绝上一代形状」这条判据消费**上游自己的字节**,而不是我们手写一份别人文法的替身 ——
    // 手写替身是本仓最贵的返工来源(见 alpha-work CLAUDE.md「勘破先于闸门设计」第 2 条:
    // 要么消费对方的决定,要么直接拒绝该输入,不要解释它)。
    files: [
      "contracts/v3/model-catalog.schema.json",
      "contracts/v3/fixtures/producer/model-catalog.json",
      "contracts/v3/fixtures/invalid/v2-shaped-catalog.json",
      "contracts/v2/byok-catalog.schema.json",
      "contracts/v2/fixtures/producer/byok-catalog.json",
    ],
  },
  {
    // alpha-code#1568 AC4 / platform#560:云 MCP 真 `tools/list` 载荷 —— 平台从生产 `buildMcpServer` +
    // `Client.listTools()` 录下、由平台 `mcp-dual-era.test.ts` T1 逐字节钉住的那一份(public-cloud-mcp.md §6
    // 与它逐行一致)。桌面远端名表 ⊆ 这份清单由 ui-mac `cloud-remote-names-pin.test.ts` 断言;读的是本 pin
    // 的字节,不是手抄名单。源:alpha-platform PR #567(分支 feat/560-short-tool-names)的 239a7cb —— 平台
    // 维护窗口内以 merge commit 合入,SHA 保持可达;合入后不必重钉,工具集再变才重钉。
    //
    // #1851:前移到平台主线 7b5e4fd(239a7cb 之后 `dispatch` 增 `video-understanding` kind、`account_status` 增 task 取值);
    // 仓库属主一并改为 impharaon。
    repo: "impharaon/alpha-platform",
    commit: "7b5e4fdb35a6fbd095de934399c9f5cc9313f45d",
    lock: "alpha-platform-cloud-mcp.lock.json",
    vendor: "vendor/alpha-platform-cloud-mcp",
    sourceEnv: "CODEPUPPY_PLATFORM_CLOUD_MCP_SOURCE",
    sourceDefault: "../alpha-platform",
    sourceFallback: "../../../alpha-platform",
    sourcePrefix: "packages/gateway/test/fixtures",
    commitBound: true,
    files: ["mcp-legacy-tools-list.json"],
  },
  {
    // alpha-web publishes the consumer fixtures for alpha-code's two web-owned surfaces
    // (alpha-web#23 / alpha-work#9 AC3). They are exercised through the shipped decoders in
    // packages/ui-mac/src/main/codepuppy-web-contract-fixtures.test.ts — an upstream change those
    // decoders reject turns this repository's merge gate red as soon as the pin is bumped.
    //
    // alpha-web#283(REQ-236):两份消费夹具与账户 schema 的契约 ID 改为 `codepuppy.*`;源为 alpha-web 分支
    // feat/283-codepuppy-identity 的 6154104(维护窗口内以 merge commit 合入,SHA 保持可达)。顺带吞下
    // b597f0d 之后从未 re-vendor 的端点发现品牌域名切换(web/account → codepuppy.cn)。
    // 随后与扩展包一起前移到同一分支的 40520ef(这三份文件在 6154104..40520ef 之间字节不变),
    // 再前移到 a7f79c6(40520ef..a7f79c6 之间同样字节不变)。
    //
    // #1853 / 官网仓 #326:前移到官网主线 d385197(官网仓 PR #332)。`balanceFen` 放开为有符号整数
    // (负值 = 欠费,照账本原值上报,不夹成 0);原三份已钉文件里只有账户 schema 这一处字节变。
    // 同时钉上发布端自己的账户摘要测试向量(vectors.json 与它点名的全部文件),桌面解码器逐条
    // 消费它们(codepuppy-web-contract-fixtures.test.ts),不再手写一份有效 / 无效样本的替身。
    repo: "impharaon/alpha-web",
    commit: "d385197dc4bdb7de158780b949b2cd0b716a3d16",
    lock: "alpha-web-contract.lock.json",
    vendor: "vendor/alpha-web",
    sourceEnv: "CODEPUPPY_WEB_CONTRACT_SOURCE",
    sourceDefault: ".upstream-web-contracts",
    files: [
      "contracts/web-identity/fixtures/consumers/alpha-code/endpoint-discovery.json",
      "contracts/web-account/fixtures/consumers/alpha-code/account-summary.json",
      // The schema itself, so the account decoder's accepted key sets can be bound to the
      // upstream property sets by test rather than restated as a hand-maintained constant.
      "contracts/web-account/account-summary.v1.schema.json",
      "contracts/web-account/testvectors/vectors.json",
      "contracts/web-account/testvectors/account-summary.active.valid.json",
      "contracts/web-account/testvectors/account-summary.none.valid.json",
      "contracts/web-account/testvectors/account-summary.in-debt.valid.json",
      "contracts/web-account/testvectors/account-summary.small-credit.valid.json",
      "contracts/web-account/testvectors/account-summary.future-version.json",
      "contracts/web-account/testvectors/account-summary.unknown-key.json",
      "contracts/web-account/testvectors/account-summary.nested-unknown-key.json",
      "contracts/web-account/testvectors/account-summary.string-balance.json",
      "contracts/web-account/testvectors/account-summary.fractional-balance.json",
      "contracts/web-account/testvectors/account-summary.null-balance.json",
      "contracts/web-account/testvectors/account-summary.fractional-usage.json",
      "contracts/web-account/testvectors/account-summary.status-mismatch.json",
      "contracts/web-account/testvectors/account-summary.dev-bypass-status.json",
      "contracts/web-account/testvectors/account-summary.null-renews-at.json",
      "contracts/web-account/testvectors/account-summary.bad-date.json",
      "contracts/web-account/testvectors/account-summary.wrong-schema-id.json",
    ],
  },
  {
    // REQ-128 / alpha-web#97:the producer artifact deliberately cannot embed the Git commit
    // containing itself. This consumer therefore pins the containing commit beside the artifact
    // path and aggregate SHA, and reads every source byte from that exact Git object. Unlike the
    // older optional staged fixtures above, an unavailable checkout or missing commit is a hard
    // failure:provenance cannot be proved by a self-consistent replacement lock.
    // #1776: 29b2937 (producer #323) closes the window and pins squash f6df1b0b5f (host aggregate 254dee98…).
    // Wave 1 (#1867): 9c4e824 (producer #335) closes the window and pins squash c943742b17 (host aggregate d5f4c9b7…).
    repo: "jinjunnn/alpha-web",
    commit: "9c4e824be650b7f04fc7a8c35b63ff48605fe0f5",
    lock: "alpha-web-extension-package.lock.json",
    vendor: "vendor/alpha-web-extension-package",
    sourceEnv: "CODEPUPPY_WEB_EXTENSION_PACKAGE_SOURCE",
    sourceDefault: "../alpha-web",
    sourceFallback: "../../../alpha-web",
    sourcePrefix: "contracts/extension-package/artifact",
    artifactPath: "contracts/extension-package/artifact",
    artifactSha256: "eb9a97e6f16b552f0988874382bb039a808b75dab334498242b63a18422c0e77",
    commitBound: true,
    // #759 / alpha-web#109:producer 追平宿主合同 v2。语料从 22 个文件长到 36 个 —— 新增的是
    // flat Bundle 正/负向、OAuth 与 Code Puppy Connection 的正向语料(旧的 `input.remote-oauth.invalid.json`
    // 随之消失,它在 v2 下是**合法**输入),外加 Bundle 组件引用的两份 markdown 资产。
    // 这两份 `.md` 是本清单里第一批非 JSON 字节,vendor 循环的 JSON 语法自检因此按扩展名分流。
    //
    // #811 / alpha-web#129(REQ-128 Phase 4):producer 追平宿主合同的 `opencode-plugin` profile
    // (本仓 #807 同一个 PR 里落的),语料 36 → 39:新增 `input.plugin.valid.json`、
    // `expected.plugin.compiled.json`、以及 plugin 组件引用的脚本资产 `asset.generic-plugin.js`
    // (本清单第一份 `.js` 字节 —— 同样走非 JSON 分支)。**一个文件都没被撤掉**,所以 vendor
    // 「只写不删」这次不会留下无主残留;目录清单断言(artifact.test.ts:69)仍是那条判据。
    // 同一跳还把 aw#112 的 frontmatter 修复带了进来:两份 markdown 资产从「# 标题 + 正文」
    // 改成带 `name`/`description`(agent 还有 `mode`)的 YAML frontmatter —— 旧字节宿主自己
    // **装不上**,宿主侧那批引用它们的测试语料因此同步前移。
    //
    // `#830` / alpha-web#138(ADR-040):owner 否决 `opencode-plugin`,发布端跟着撤回,语料
    // 39 → 36。**这一跳是本清单第一次有文件被撤掉** —— `input.plugin.valid.json`、
    // `expected.plugin.compiled.json`、`asset.generic-plugin.js` 三份随 profile 一起走。
    // vendor 循环「只写不删」,所以这三份 vendored 字节必须**手动删**,否则会留成无主残留;
    // 抓它的是 `extension-package-artifact.test.ts` 的目录清单断言(vendor 目录的实际条目
    // 必须恰等于 lock 的 files 集),那条判据在这一跳第一次真正做功。
    //
    // `#853` / alpha-web#98:发布端按 #840 的不可变 A checkpoint 增补 `command@1` 与
    // `claude-code.v1` 纯库规则产物,语料 36 → 40。新增 command markdown 资产、发布端规则
    // 以及 reserved-name / variant 两份负例;没有撤文件,所以本跳同样只做机械 re-vendor。
    //
    // `#1287` / PR #1312(alpha-web#194):宿主信封新增可选 `listing` 段,发布端按 #1312 的
    // checkpoint 96eee4c1 升 pin(带过渡对,与 alpha-web#98 同形)并重生 artifact,语料 40 → 40:
    // 没有新增或撤掉文件;13 份带 hostContract 自述的文件换了 commit / aggregate,发布端 republish
    // 的宿主副本 host-extension-package-artifact.v1.json 追平本仓 live(253aa607…)。本跳同样只做
    // 机械 re-vendor。顺带吞下 alpha-web 在 3ebca3c 之后从未被 re-vendor 的两次产物变更
    // (alpha-web#148 关窗 re-pin、#166 品牌域名切换)。
    //
    // `#1527` / alpha-web#270:宿主 registry 新增 `cloud@1`,发布端按本分支 checkpoint 1167048b
    // 升 pin(带过渡对,与 alpha-web#256 同形)并重生 artifact,语料 40 → 40:没有新增或撤掉文件;
    // 宿主副本 host-extension-package-artifact.v1.json / registry 追平本仓 live(485f1de9…)。
    // 编译器尚不发 cloud(仍在 excluded 里),本跳只做机械 re-vendor;顺带吞下 alpha-web#265 之后
    // 从未被 re-vendor 的 declaration schema 变更(两条 `officialRecipe` const)。alpha-web 那一侧 squash
    // 合并后,这里的 commit(连同 lock 与 artifact.test.ts 里的同一个 sha)要换成 squash 提交 ——
    // 字节与 artifactSha256 不变(producer 不嵌入自己的 commit)。
    //
    // alpha-web#283(REQ-236):发布端自有的契约 ID 改为 `codepuppy.*`,源为 alpha-web 分支
    // feat/283-codepuppy-identity 的 6154104(merge commit 合入,SHA 保持可达),语料 40 → 42:新增
    // alpha-web#270 编译器半场的 `input.cloud.valid.json` / `expected.cloud.compiled.json`(cloud 不再在
    // excluded 里),没有撤文件。**这一份仍按旧宿主合同(alpha.host-extension-package.*,宿主 aggregate
    // 485f1de9…)编译** —— 本仓同一分支把宿主合同改名之后,发布端要再钉一次本仓的宿主 artifact 并重生
    // 语料,然后这里再 re-vendor 一次;在那之前,读这份语料的消费侧用例按设计是红的。
    // 发布端已重钉:同一分支的 40520ef 把 host pin 钉到本仓 59d64b185(宿主 aggregate 6aabd15c…)并按
    // `codepuppy.host-extension-package.*` 重生语料,producer aggregate 862d5c7b…,语料 42 → 42
    // (18 份改写,不增不撤)。
    // alpha-web#283 AC6:同一分支的 a7f79c6 把 host pin 钉到本仓 e77cb02f3(宿主 aggregate 0af4d2fb…),
    // 语料里其余第一方旧名改为 codepuppy(两份 schema 文件改名为 codepuppy-package-*、载荷命名空间
    // codepuppy-package/、声明种类 codepuppy-native、发现码 codepuppy.profile.*),producer aggregate
    // bd082405…,语料 42 → 42(两份改名,其余按需改写)。
    files: [
      "asset.generic-bundle-agent.md",
      "asset.generic-bundle-command.md",
      "asset.generic-bundle-skill.md",
      "claude-code.rules.v1.json",
      "codex.rules.v1.json",
      "codepuppy-package-compatibility-report-v1.schema.json",
      "codepuppy-package-declaration-v1.schema.json",
      "expected.bundle.compiled.json",
      "expected.cloud.compiled.json",
      "expected.mcp-remote.compiled.json",
      "expected.remote-connection.compiled.json",
      "expected.remote-oauth.compiled.json",
      "extension-package-error-v1.schema.json",
      "extension-package-producer-artifact.v1.json",
      "generic-profiles.v1.json",
      "generic-rules.v1.json",
      "host-contract-pin.v1.json",
      "host-extension-package-artifact.v1.json",
      "host-extension-package.registry.v1.json",
      "input.author-capabilities.invalid.json",
      "input.author-dependencies.invalid.json",
      "input.author-secret-value.invalid.json",
      "input.bundle-duplicate-component.invalid.json",
      "input.bundle-overflow.invalid.json",
      "input.bundle-root-leaf-collision.invalid.json",
      "input.bundle.valid.json",
      "input.cloud-profile.invalid.json",
      "input.cloud.valid.json",
      "input.command-reserved-name.invalid.json",
      "input.command-variant.invalid.json",
      "input.mcp-remote.valid.json",
      "input.oauth-authorization-header.invalid.json",
      "input.oauth-prerequisite-collision.invalid.json",
      "input.remote-auth-unknown.invalid.json",
      "input.remote-connection.valid.json",
      "input.remote-http.invalid.json",
      "input.remote-oauth.valid.json",
      "input.remote-userinfo.invalid.json",
      "normalized-package-build-record-v1.schema.json",
      "report.blocked.json",
      "report.compatible.json",
      "report.review-required.json",
      "vectors.v1.json",
    ],
  },
] as const

const packageRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..")
const repositoryRoot = resolve(packageRoot, "../..")
const check = process.argv.includes("--check")

/** The producer's own record of the artifact — the one file that cannot contain its own hash. */
const PRODUCER_MANIFEST = "extension-package-producer-artifact.v1.json"

const sha256 = (data: Uint8Array) => createHash("sha256").update(data).digest("hex")
const sourceRootOf = (upstream: (typeof UPSTREAMS)[number]) => {
  const explicit = process.env[upstream.sourceEnv]
  if (explicit) return resolve(repositoryRoot, explicit)
  const primary = resolve(repositoryRoot, upstream.sourceDefault)
  if (existsSync(primary) || !("sourceFallback" in upstream)) return primary
  return resolve(repositoryRoot, upstream.sourceFallback)
}
const sourceBytes = async (upstream: (typeof UPSTREAMS)[number], sourceRoot: string, path: string) => {
  if (!("commitBound" in upstream)) return new Uint8Array(await Bun.file(resolve(sourceRoot, path)).arrayBuffer())
  const result = gitInRepository(sourceRoot, ["show", `${upstream.commit}:${upstream.sourcePrefix}/${path}`])
  if (result.exitCode !== 0)
    throw new Error(
      `cannot read pinned source ${upstream.repo}@${upstream.commit}:${upstream.sourcePrefix}/${path}: ${result.stderr.toString().trim()}`,
    )
  return new Uint8Array(result.stdout)
}
const canonical = (value: unknown): unknown => {
  if (Array.isArray(value)) return value.map(canonical)
  if (!value || typeof value !== "object") return value
  return Object.fromEntries(
    Object.keys(value)
      .sort((a, b) => Buffer.compare(Buffer.from(a), Buffer.from(b)))
      .map((key) => [key, canonical((value as Record<string, unknown>)[key])]),
  )
}

if (check) {
  for (const upstream of UPSTREAMS) {
    const vendorRoot = resolve(packageRoot, upstream.vendor)
    const sourceRoot = sourceRootOf(upstream)
    const hasStagedSource = existsSync(sourceRoot)
    // #769:这里原本对 commitBound 条目**硬抛**「required producer checkout is unavailable」。
    // CI 跑的是裸 checkout,兄弟仓 `../alpha-web` 结构上不存在 —— 于是 `verify immutable Code Puppy
    // contract vendor lock` 这一步**恒红**,而红的理由与它要验的漂移毫无关系。一道恒红的闸等于
    // 没有闸,还更糟:大家学会忽略它,真出漂移时也没人看(#754 是同一种病的本地那一道)。
    //
    // 为什么不在 CI 里 checkout 兄弟仓(票面的另一条路):alpha-code 是 **public**、alpha-web 是
    // **private**,跨仓 checkout 要把私仓读令牌放进公开仓的 Actions secrets;而本 workflow 触发在
    // `pull_request`,fork PR 结构上拿不到 secrets ⇒ 那一步对外部贡献者依然红。再加上 pin 的 sha
    // 要么全量 clone 私仓、要么抄进 YAML 变成第二份真相 —— 都是拿恒红换更坏的东西。
    //
    // 所以:无源时**降级**并在输出里说清降级掉的是哪一条保证(下方 console.log)。`vendor`
    // 那一侧照旧硬失败 —— 没有 provenance 就不能落盘一份自洽的替身 lock。
    if (hasStagedSource && "commitBound" in upstream) {
      const resolved = gitInRepository(sourceRoot, ["rev-parse", `${upstream.commit}^{commit}`])
      if (resolved.exitCode !== 0 || resolved.stdout.toString().trim() !== upstream.commit)
        throw new Error(
          `required producer commit does not resolve exactly: ${upstream.repo}@${upstream.commit} in ${sourceRoot}`,
        )
    }
    const lock = (await Bun.file(resolve(packageRoot, upstream.lock)).json()) as {
      repo?: unknown
      commit?: unknown
      artifactPath?: unknown
      artifactSha256?: unknown
      files?: Array<{ path?: unknown; sha256?: unknown }>
    }
    if (lock.repo !== upstream.repo || lock.commit !== upstream.commit)
      throw new Error(`contract lock does not resolve to the approved immutable commit: ${upstream.lock}`)
    if (
      "artifactPath" in upstream &&
      (lock.artifactPath !== upstream.artifactPath || lock.artifactSha256 !== upstream.artifactSha256)
    )
      throw new Error(`producer artifact path/SHA pin drifted: ${upstream.lock}`)
    if (!Array.isArray(lock.files) || lock.files.length !== upstream.files.length)
      throw new Error(`contract lock file set differs from the approved vendor set: ${upstream.lock}`)
    for (const path of upstream.files) {
      const entry = lock.files.find((candidate) => candidate.path === path)
      if (!entry || typeof entry.sha256 !== "string") throw new Error(`contract lock is missing ${path}`)
      const vendored = new Uint8Array(await Bun.file(resolve(vendorRoot, path)).arrayBuffer())
      if (sha256(vendored) !== entry.sha256) throw new Error(`vendored contract hash mismatch: ${path}`)
      if (!hasStagedSource) continue
      const sourceFile = Bun.file(resolve(sourceRoot, path))
      if (!("commitBound" in upstream) && !(await sourceFile.exists()))
        throw new Error(`staged contract artifact is missing: ${path}`)
      const source = await sourceBytes(upstream, sourceRoot, path)
      if (sha256(source) !== entry.sha256) throw new Error(`staged contract hash mismatch: ${path}`)
    }
    // 降级输出要报「锚住了几条」,而报的必须是**真跑过的条数**,不是从别处推算出来的数字 ——
    // 推算出来的数字在断言被跳过时依然好看,那正是假绿的形状。
    let manifestAnchored = 0
    if ("artifactPath" in upstream) {
      // #769:manifest 从 **vendored** 字节读,不再从 git 读。有 staged checkout 时两者可证等价 ——
      // 上面的逐文件循环已断言 vendored == lock == staged bytes,而这份 manifest 自己就在 files 里。
      // 没有 checkout 时这是唯一还跑得动的读法,于是下面这组断言在 CI 上**真的会被执行**,
      // 而不是像原先那样连同整步一起红掉(红掉 = 一条也没跑)。
      const manifest = JSON.parse(
        new TextDecoder().decode(
          new Uint8Array(await Bun.file(resolve(vendorRoot, PRODUCER_MANIFEST)).arrayBuffer()),
        ),
      ) as {
        artifactPath?: unknown
        artifactSha256?: unknown
        files?: Array<{ path?: unknown; sha256?: unknown }>
        producerRepository?: unknown
        producerCommit?: unknown
      }
      const aggregate = sha256(
        new TextEncoder().encode(
          `${JSON.stringify(
            canonical({
              artifactPath: manifest.artifactPath,
              files: manifest.files,
              producerRepository: manifest.producerRepository,
            }),
            null,
            2,
          )}\n`,
        ),
      )
      if (
        manifest.artifactPath !== upstream.artifactPath ||
        manifest.artifactSha256 !== upstream.artifactSha256 ||
        manifest.producerRepository !== upstream.repo ||
        JSON.stringify(manifest.producerCommit) !==
          JSON.stringify({ binding: "git-commit-containing-this-artifact", embedded: false }) ||
        aggregate !== upstream.artifactSha256
      )
        throw new Error(`producer artifact manifest aggregate/provenance binding mismatch: ${upstream.lock}`)
      // #769:把 manifest 声称的每个文件哈希与 lock 条目对上。**没有这一条,降级模式就是自洽的**
      // ——「lock ↔ vendored 字节」两边都由 `vendor` 一次跑就同时重写:拿一个陈旧/错误的目录跑一次
      // vendor,两边一起被改写,闸门照样绿(正是下方注释点名的那个攻击)。而 `artifactSha256` 是
      // **人在 diff 里评审过的源码常量**,`vendor` 从不回写它;aggregate 又覆盖整个 files 数组。
      // 于是这一条把 35 个文件哈希锚死在一个机器改不动的值上 —— 降级模式因此仍是一道真闸,
      // 只是证不到「这些字节来自那个 git commit」。断言顺序:aggregate 先跑,所以被清空/改形的
      // files 数组在这里之前就已经红了。
      if (!Array.isArray(manifest.files))
        throw new Error(`producer artifact manifest has no file list: ${upstream.lock}`)
      const lockHash = new Map(lock.files.map((entry) => [entry.path, entry.sha256]))
      for (const entry of manifest.files) {
        if (typeof entry.path !== "string" || lockHash.get(entry.path) !== entry.sha256)
          throw new Error(
            `producer manifest disagrees with the lock about ${String(entry.path)}: ` +
              `manifest ${String(entry.sha256)} vs lock ${String(lockHash.get(String(entry.path)))} (${upstream.lock})`,
          )
        manifestAnchored++
      }
    }
    // 只说自己真的验过的事。有 staged checkout 时三方比对(lock ↔ vendored 字节 ↔ 上游字节)成立,
    // 说 "from …@<sha>" 才是真的;**没有**时,本次只证明了本仓自洽(lock ↔ vendored 字节),
    // 「这些字节来自那个 commit」根本没被检查过 —— 那是 lock 的**声称**,不是本次的结论。
    // 无源时仍打印 "verified … from …@<sha>" 就是宣称一件自己没验证的事(假闸门的标准形态):
    // 拿一个陈旧/错误的目录跑一次 vendor,脚本照收并重写 lock,CI 随后照样说"来自那个 commit"。
    // 无源不判红 —— CI 没有上游 checkout 是常态,不是错误;错的只是措辞。
    if (hasStagedSource) {
      console.log(
        `verified ${upstream.files.length} contract artifacts from ${upstream.repo}@${upstream.commit}` +
          ` (lock + staged upstream bytes)`,
      )
      continue
    }
    // #769:降级这件事必须**响亮**。一行淹在绿色步骤日志里的 console.log 就是「大家习惯性忽略它」
    // 的下一个形态,所以在 GitHub Actions 上同时发一条 workflow 注解 —— 它会出现在 run summary 和
    // PR 页面上。本地不打注解(那只是噪音),judgment 完全一样,只是呈现方式跟着环境走。
    const anchored = manifestAnchored
      ? `; ${manifestAnchored} producer-manifest hashes ↔ source-pinned aggregate` +
        ` ${"artifactSha256" in upstream ? upstream.artifactSha256 : ""} OK`
      : ""
    const degraded =
      `checked ${upstream.files.length} contract artifacts against ${upstream.lock}` +
      ` — lock ↔ vendored bytes OK${anchored}; PROVENANCE NOT VERIFIED this run` +
      ` (no staged checkout of ${upstream.repo}@${upstream.commit}; these bytes are not proven to come from it)`
    console.log(degraded)
    if (process.env.GITHUB_ACTIONS === "true")
      console.log(`::warning title=PROVENANCE NOT VERIFIED (${upstream.repo})::${degraded}`)
  }
  process.exit(0)
}

let vendored = 0
for (const upstream of UPSTREAMS) {
  const sourceRoot = sourceRootOf(upstream)
  // Bumping one pin does not require staging every upstream; an unstaged publisher keeps its
  // existing vendored bytes and lock untouched.
  if (!existsSync(sourceRoot)) {
    if ("commitBound" in upstream) throw new Error(`required producer checkout is unavailable: ${sourceRoot}`)
    console.log(`skipped ${upstream.repo}: no staged contracts at ${sourceRoot}`)
    continue
  }
  if ("commitBound" in upstream) {
    const resolved = gitInRepository(sourceRoot, ["rev-parse", `${upstream.commit}^{commit}`])
    if (resolved.exitCode !== 0 || resolved.stdout.toString().trim() !== upstream.commit)
      throw new Error(
        `required producer commit does not resolve exactly: ${upstream.repo}@${upstream.commit} in ${sourceRoot}`,
      )
  }
  const vendorRoot = resolve(packageRoot, upstream.vendor)
  const files = [] as Array<{ path: string; sha256: string }>
  for (const path of upstream.files) {
    const source = Bun.file(resolve(sourceRoot, path))
    if (!("commitBound" in upstream) && !(await source.exists()))
      throw new Error(`approved contract artifact is missing: ${path}`)
    const data = await sourceBytes(upstream, sourceRoot, path)
    // 语法自检只对 JSON 成立。Bundle 语料引用的 markdown 资产同样按 pin 的 git object 逐字节
    // 取回并入 lock —— provenance 由哈希三方比对保证,不由「能不能 JSON.parse」保证。
    if (path.endsWith(".json")) JSON.parse(new TextDecoder().decode(data))
    await Bun.write(resolve(vendorRoot, path), data, { createPath: true })
    files.push({ path, sha256: sha256(data) })
  }
  await Bun.write(
    resolve(packageRoot, upstream.lock),
    `${JSON.stringify(
      {
        repo: upstream.repo,
        commit: upstream.commit,
        ...("artifactPath" in upstream
          ? { artifactPath: upstream.artifactPath, artifactSha256: upstream.artifactSha256 }
          : {}),
        files,
      },
      null,
      2,
    )}\n`,
  )
  console.log(`vendored ${files.length} contract artifacts from ${upstream.repo}@${upstream.commit}`)
  vendored++
}
if (vendored === 0) throw new Error("no staged upstream contracts found")
