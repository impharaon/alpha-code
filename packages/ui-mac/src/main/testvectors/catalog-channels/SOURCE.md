# 来源(勿手工编辑)

只读镜像自 `impharaon/alpha-web` `contracts/catalog-channels/testvectors/`
@ commit `8e78acd85975541c180dc7ac18fb62634115661c`(alpha-web `#343` / `#344`,已合入 main:`/catalog/v2/` 向量集重新生成,
`payload.catalog.json` 为合法的 `PluginCatalogV2`,测试签名钥换为一把一次性的 keyId `dbb0c64c6538…`;
向量集仍是 REQ-101 #35 snapshot + #36 advisory,由 `scripts/gen-channel-testvectors.mjs` 生成)。

更新方式:在 alpha-web 重跑生成器 → 整目录复制到此 → 更新本文件 commit 号。
消费:`catalog-channels.test.ts` 按 `vectors.json` 的 expected 断言。
