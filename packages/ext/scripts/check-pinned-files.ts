#!/usr/bin/env bun
// #1882:构建图的 pinned-files 节点 —— 用运行期同一个解析器核对随包 pinned-files.json(版本、hash、字节数格式);坏声明在出包前红。
import { parsePinnedFiles } from "../host/shared/pinned-files"

parsePinnedFiles(await Bun.file(new URL("../resources/pinned-files.json", import.meta.url)).json())
