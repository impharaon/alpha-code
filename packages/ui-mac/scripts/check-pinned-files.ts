#!/usr/bin/env bun
// #1882:prebuild 的 pinned-files 构建节点 —— 用运行期同一个解析器核对随包 pinned-files.json(版本、hash、字节数格式);
// 坏声明在出包前红。单独成进程,构建图与清单因此不 import src/main。
import { readPinnedFiles } from "../src/main/pinned-files"

readPinnedFiles()
