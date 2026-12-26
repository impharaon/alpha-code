#!/usr/bin/env bun
// #1895 单元三:scripts/assert-seed-assets.sh 的 REQ-105 / REQ-135 内容检查读的是预装 `package:office` 里 office-docs 的
// SKILL.md(随包 factory-skills 已退役)。从种子 ZIP 按清单树解包(seedPackageFiles 逐文件核对大小与摘要),把那份
// SKILL.md 原样写到 stdout;种子里没有这个包或这个技能时非零退出。
import { resolve } from "node:path"
import { readPreinstallSeed, seedPackageFiles } from "../src/main/first-party-seed"

// 与 src/main/document-office-skills.ts 的 OFFICE_PACKAGE_ID / OFFICE_DOCS_SKILL 同值(那边带着主进程包账本,脚本不加载它)。
const OFFICE_PACKAGE = "package:office"
const OFFICE_DOCS = "office-docs"

const resources = resolve(import.meta.dir, "../../ext/resources")
const item = readPreinstallSeed(resources).packages.find((entry) => entry.id === OFFICE_PACKAGE)
const skill = item?.manifest.entries.find((entry) => entry.kind === "skill" && entry.sourceName === OFFICE_DOCS)
if (!item || !skill) {
  console.error(`::error::preinstall seed has no ${OFFICE_PACKAGE} ${OFFICE_DOCS} skill`)
  process.exit(1)
}
const bytes = (await seedPackageFiles(resources, item)).get(skill.sourcePath)
if (!bytes?.length) {
  console.error(`::error::${OFFICE_PACKAGE} seed has no ${skill.sourcePath}`)
  process.exit(1)
}
process.stdout.write(bytes)
