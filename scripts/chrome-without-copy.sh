#!/bin/bash
# 本机安装的 Google Chrome,只关掉它「每次启动先给自己做一份临时副本」的功能(MacAppCodeSignClone)。
# 副本里的程序文件是原程序的硬链接。几个浏览器测试并行起停时,刚启动的那个会被系统指到另一个正在删除的副本上,
# 报 dyld「Library not loaded … code_sign_clone」起不来 —— 2026-12-29 连续两次 PR 门这样红。
# 浏览器和其他开关都不变。由 scripts/bun-test-ui-mac.sh 设成 CHROMIUM_PATH;调用方自己设过就用调用方的。
args=()
named=
for arg in "$@"; do
  case "$arg" in
    --disable-features=*) arg="$arg,MacAppCodeSignClone"; named=1 ;;
  esac
  args+=("$arg")
done
[ -n "$named" ] || args+=("--disable-features=MacAppCodeSignClone")
exec "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" "${args[@]}"
