// 评审稿渲染自检:Chromium 无头渲染 frames.html,浅色 / 深色 × 1440×900 / 1280×800。
// 逐项检查:锚点、横向溢出、被裁切的文字与弹层、图标引用、文字对比度、联网审批卡 440 宽内零溢出、
// 滚动容器真的可滚(含「滚到底」)、键盘可达与无名按钮、外部请求数、界面文字里不出现上游品牌,
// 再在新页面里实际操作一遍排队菜单、密钥显隐、导入勾选与右栏预览切换。
// 用法:node docs/design/2026-12-07-1994-ux-convergence/verify-render.mjs [截图目录]
import { createRequire } from "node:module";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const require = createRequire(path.join(here, "../../../packages/ui-mac/package.json"));
const { chromium } = require("playwright-core");
const shotDir = process.argv[2] || "";
if (shotDir) fs.mkdirSync(shotDir, { recursive: true });

const ANCHORS = [
  "queue-single-dropdown",
  "hub-install-and-auth-flow", "hub-stage-install", "hub-stage-api-key", "hub-stage-oauth", "hub-stage-status", "hub-import", "hub-in-chat",
  "unified-permissions-and-settings", "perm-window-network", "perm-folder-in-chat", "perm-card-variants", "perm-settings",
  "shell-scroll-and-clean-preview", "shell-preview-details",
];
const SIZES = [{ w: 1440, h: 900 }, { w: 1280, h: 800 }];
const THEMES = ["light", "dark"];
const KEYS = ["missingAnchors", "brokenLinks", "missingIcons", "clippedText", "clippedPopovers", "lowContrast", "egress", "scroll", "a11y", "upstreamName"];

function audit(anchors) {
  const out = { overflowX: 0, frames: 0, egressHosts: 0, scrollBoxes: 0 };
  for (const k of ["missingAnchors", "brokenLinks", "missingIcons", "clippedText", "clippedPopovers", "lowContrast", "egress", "scroll", "a11y", "upstreamName"]) out[k] = [];
  const de = document.documentElement;
  out.overflowX = de.scrollWidth - de.clientWidth;
  out.frames = document.querySelectorAll(".fr").length;
  for (const id of anchors) {
    const el = document.getElementById(id);
    if (!el) out.missingAnchors.push(id);
    else if (!el.querySelector(".fr, figure.cmp, .fx-matrix")) out.missingAnchors.push(id + "(无画面)");
  }
  document.querySelectorAll('a[href^="#"]').forEach((a) => { const id = a.getAttribute("href").slice(1); if (id && !document.getElementById(id)) out.brokenLinks.push(id); });
  document.querySelectorAll("use").forEach((u) => { const h = u.getAttribute("href"); if (!document.querySelector(h)) out.missingIcons.push(h); });

  const visible = (el) => { const s = getComputedStyle(el); return s.display !== "none" && s.visibility !== "hidden" && el.getClientRects().length > 0 && !el.closest("[hidden]"); };
  const clipAncestor = (el) => { for (let p = el.parentElement; p; p = p.parentElement) { const s = getComputedStyle(p); if (s.overflowX !== "visible" || s.overflow === "hidden") return p; } return null; };
  const label = (el) => (el.id ? "#" + el.id : el.className && typeof el.className === "string" ? "." + el.className.split(" ").slice(0, 2).join(".") : el.tagName.toLowerCase()) + " «" + (el.textContent || el.getAttribute("aria-label") || "").trim().slice(0, 24) + "»";
  const where = (el) => { const f = el.closest("[data-shot], section[id]"); return f ? f.dataset.shot || f.id : "?"; };

  // 文字被横向裁切(不含明确用省略号截断的元素)
  const textEls = [...document.querySelectorAll("body *")].filter((el) => visible(el) && [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim()));
  for (const el of textEls) {
    if (el.closest(".ellipsis, .lbl, .ds, .arg, .nm, .grow, .ttl, svg, .ui-cmd, .tb-title, .fx-bar, [data-allow-clip]")) continue;
    const st = getComputedStyle(el);
    if (st.textOverflow === "ellipsis") continue;
    const r = el.getBoundingClientRect();
    const c = clipAncestor(el);
    if (!c) continue;
    const cr = c.getBoundingClientRect();
    if (r.right > cr.right + 1.5 && r.left < cr.right && r.top < cr.bottom && r.bottom > cr.top) out.clippedText.push(where(el) + " " + label(el) + ` (+${Math.round(r.right - cr.right)}px)`);
  }
  // 弹层必须完整可见:不被祖先裁切、不出画框
  document.querySelectorAll(".ui-pop:not(.static), .ui-popover:not(.static), .ui-sheet, .ui-scrim .ui-dialog").forEach((el) => {
    if (!visible(el)) return;
    const r = el.getBoundingClientRect();
    for (let p = el.parentElement; p; p = p.parentElement) {
      const s = getComputedStyle(p);
      if (s.overflow !== "visible" || s.overflowX !== "visible" || s.overflowY !== "visible") {
        const cr = p.getBoundingClientRect();
        if (r.left < cr.left - 1 || r.right > cr.right + 1 || r.top < cr.top - 1 || r.bottom > cr.bottom + 1) { out.clippedPopovers.push(where(el) + " " + label(el)); break; }
      }
    }
  });

  // 联网审批卡:宽度不超过 440,自身与每个子元素 scrollWidth <= clientWidth,三个按钮都在卡内
  document.querySelectorAll(".a-network-egress-host").forEach((host) => {
    if (!visible(host)) return;
    out.egressHosts++;
    const hr = host.getBoundingClientRect();
    if (hr.width > 440.5) out.egress.push(`${where(host)} 宽 ${hr.width.toFixed(1)}px > 440`);
    for (const el of [host, ...host.querySelectorAll("*")]) {
      if (el.closest("svg") || !visible(el)) continue;
      if (el.scrollWidth > el.clientWidth + 1 && getComputedStyle(el).display !== "inline") out.egress.push(`${where(host)} ${label(el)} scrollWidth ${el.scrollWidth} > clientWidth ${el.clientWidth}`);
      const r = el.getBoundingClientRect();
      if (r.right > hr.right + 0.5 || r.left < hr.left - 0.5) out.egress.push(`${where(host)} ${label(el)} 越出卡片 ${Math.round(r.right - hr.right)}px`);
    }
    const btns = host.querySelectorAll(".ui-approval-f .ui-btn");
    if (btns.length < 2) out.egress.push(`${where(host)} 按钮只有 ${btns.length} 个`);
    const tops = new Set([...btns].map((b) => Math.round(b.getBoundingClientRect().top)));
    if (tops.size > 1) out.egress.push(`${where(host)} 按钮换行了`);
  });

  // 滚动容器:纵向 auto/scroll,内容真的高于容器;标了「滚到底」的,最后一项完整可见
  document.querySelectorAll("[data-scroll-check]").forEach((el) => {
    if (!visible(el)) return;
    out.scrollBoxes++;
    const s = getComputedStyle(el);
    if (!["auto", "scroll"].includes(s.overflowY)) out.scroll.push(`${where(el)} ${label(el)} overflow-y=${s.overflowY}`);
    if (!(el.scrollHeight > el.clientHeight + 1)) out.scroll.push(`${where(el)} ${label(el)} 内容不够高 ${el.scrollHeight}/${el.clientHeight}`);
    if (el.hasAttribute("data-scroll-end")) {
      if (el.scrollTop + el.clientHeight < el.scrollHeight - 2) out.scroll.push(`${where(el)} ${label(el)} 没有滚到底`);
      const items = [...el.querySelectorAll(".cs-item, .sr-row, tr")].filter(visible);
      const last = items[items.length - 1];
      if (last) { const lr = last.getBoundingClientRect(), cr = el.getBoundingClientRect(); if (lr.bottom > cr.bottom + 1 || lr.top < cr.top - 1) out.scroll.push(`${where(el)} 最后一项不可见 «${last.textContent.trim().slice(0, 16)}»`); }
    }
  });

  // 键盘与读屏:可交互元素可聚焦、有名字;弹出菜单的触发器带 aria-expanded
  const named = (el) => (el.getAttribute("aria-label") || el.getAttribute("aria-labelledby") || el.textContent.trim() || el.getAttribute("placeholder") || (el.id && document.querySelector(`label[for="${el.id}"]`)) || "").toString().trim().length > 0;
  document.querySelectorAll('button, a[href], input, [role=button], [role=checkbox], [role=switch], [role=radio], [role=tab], [role=menuitem], [role=separator][tabindex]').forEach((el) => {
    if (!visible(el) || el.closest(".fx-bar, .fx-steps")) return;
    if (!named(el)) out.a11y.push(`${where(el)} 无名 ${label(el)}`);
    const role = el.getAttribute("role");
    const native = ["BUTTON", "A", "INPUT"].includes(el.tagName);
    if (!native && ["checkbox", "switch", "button"].includes(role) && el.tabIndex < 0) out.a11y.push(`${where(el)} 不可聚焦 ${label(el)}`);
    if (el.hasAttribute("aria-haspopup") && !el.hasAttribute("aria-expanded")) out.a11y.push(`${where(el)} 缺 aria-expanded ${label(el)}`);
  });
  document.querySelectorAll("[role=tablist]").forEach((tl) => {
    if (!visible(tl)) return;
    const tabs = [...tl.querySelectorAll("[role=tab]")];
    if (tabs.length && !tabs.some((t) => t.tabIndex >= 0)) out.a11y.push(`${where(tl)} 页签组没有可聚焦的页签`);
  });
  document.querySelectorAll("[aria-haspopup=menu][aria-expanded=true]").forEach((t) => {
    if (!visible(t)) return;
    const menu = t.parentElement.querySelector("[role=menu]");
    if (!menu || !visible(menu)) out.a11y.push(`${where(t)} 菜单标为展开但看不到`);
  });

  // 产品画面里不出现上游品牌与配置目录
  document.querySelectorAll(".fr, figure.cmp, .fx-matrix").forEach((f) => {
    const t = (f.innerText || "") + " " + [...f.querySelectorAll("*")].map((e) => [...e.attributes].map((a) => a.value).join(" ")).join(" ");
    const m = t.match(/opencode|\.config\/opencode/i);
    if (m) out.upstreamName.push(`${where(f)} «${m[0]}»`);
  });

  // 文字对比度(合成半透明背景)
  const parse = (c) => { const m = c.match(/rgba?\(([^)]+)\)/); if (!m) return null; const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number); return { r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1 }; };
  const lum = (c) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); }; return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b); };
  const blend = (top, bot) => ({ r: top.r * top.a + bot.r * (1 - top.a), g: top.g * top.a + bot.g * (1 - top.a), b: top.b * top.a + bot.b * (1 - top.a), a: 1 });
  const bgOf = (el) => { const stack = []; for (let p = el; p; p = p.parentElement) { const s = getComputedStyle(p); const c = parse(s.backgroundColor); if (c && c.a > 0) { stack.push(c); if (c.a >= 1) break; } if (s.backgroundImage && s.backgroundImage !== "none") return null; } let base = { r: 255, g: 255, b: 255, a: 1 }; if (document.documentElement.dataset.theme === "dark") base = { r: 11, g: 11, b: 13, a: 1 }; for (let i = stack.length - 1; i >= 0; i--) base = blend(stack[i], base); return base; };
  const seen = new Set();
  for (const el of textEls) {
    if (el.closest("svg, .ui-skel, [aria-disabled=true], [disabled], .ui-scrim > :not(.ui-dialog), [data-allow-contrast]")) continue;
    const s = getComputedStyle(el);
    if (parseFloat(s.opacity) < 1) continue;
    const fg = parse(s.color); const bg = bgOf(el);
    if (!fg || !bg) continue;
    const f = fg.a < 1 ? blend(fg, bg) : fg;
    const L1 = lum(f), L2 = lum(bg);
    const ratio = (Math.max(L1, L2) + 0.05) / (Math.min(L1, L2) + 0.05);
    const big = parseFloat(s.fontSize) >= 18.66 || (parseFloat(s.fontSize) >= 14 && +s.fontWeight >= 700);
    if (ratio < (big ? 3 : 4.5)) { const k = where(el) + label(el); if (!seen.has(k)) { seen.add(k); out.lowContrast.push(`${where(el)} ${label(el)} ${ratio.toFixed(2)}:1`); } }
  }
  return out;
}

// 优先用 playwright-core 自带的浏览器;版本不匹配时退回本机已装的 Chromium / Chrome
function findChromium() {
  if (process.env.CHROMIUM_PATH) return process.env.CHROMIUM_PATH;
  const cache = path.join(os.homedir(), "Library/Caches/ms-playwright");
  const cands = [];
  if (fs.existsSync(cache)) for (const d of fs.readdirSync(cache).sort().reverse()) {
    if (d.startsWith("chromium_headless_shell-")) cands.push(path.join(cache, d, "chrome-headless-shell-mac-arm64/chrome-headless-shell"));
    if (d.startsWith("chromium-")) cands.push(path.join(cache, d, "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing"));
  }
  cands.push("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome");
  return cands.find((c) => fs.existsSync(c));
}
let browser;
// 无头模式默认隐藏滚动条;本稿要证明滚动条可见,所以去掉这个默认参数
const launchOpts = { ignoreDefaultArgs: ["--hide-scrollbars"] };
try { browser = await chromium.launch(launchOpts); } catch { browser = await chromium.launch({ ...launchOpts, executablePath: findChromium() }); }

// 每个上下文:只放行本地文件,其余请求一律记下并拦截(离线检查)
async function openPage(w, h, theme) {
  const ctx = await browser.newContext({ viewport: { width: w + 96, height: h }, deviceScaleFactor: 1 });
  const external = [];
  await ctx.route("**/*", (route) => { const u = route.request().url(); if (u.startsWith("file:") || u.startsWith("data:") || u.startsWith("blob:")) return route.continue(); external.push(u); return route.abort(); });
  const p = await ctx.newPage();
  const errors = [];
  p.on("pageerror", (e) => errors.push(String(e)));
  p.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  // FRAMES=<同目录下的另一个文件>:用于反向验证(故意改坏的副本必须被判红)
  await p.goto(pathToFileURL(path.join(here, process.env.FRAMES || "frames.html")).href + `?theme=${theme}&size=${w}`);
  await p.waitForFunction(() => document.documentElement.dataset.ready === "1");
  await p.waitForTimeout(200);
  // 截图时评审工具条不悬浮,免得盖住画框顶栏(不改变布局尺寸)
  await p.addStyleTag({ content: ".fx-bar { position: static !important; }" });
  return { ctx, p, errors, external };
}

// 无头模式下,页面滚动后画框内滚动容器的滑块不再重画:截图前让每个容器重建一次滚动条,位置不变
async function shoot(p, s, file) {
  await s.scrollIntoViewIfNeeded();
  await s.evaluate((el) => el.querySelectorAll(".ui-scrollable").forEach((e) => { const t = e.scrollTop; e.style.overflowY = "hidden"; void e.offsetWidth; e.style.overflowY = ""; e.scrollTop = e.hasAttribute("data-scroll-end") ? e.scrollHeight : t; }));
  await p.waitForTimeout(60);
  await s.screenshot({ path: file });
}

let fail = 0;
for (const theme of THEMES) {
  for (const { w, h } of SIZES) {
    const { ctx, p, errors, external } = await openPage(w, h, theme);
    const r = await p.evaluate(audit, ANCHORS);
    // 先截初始状态(之后切换预览会点到画框外,演示菜单随之收起)
    if (shotDir) {
      await p.mouse.move(1, 1);
      const shots = await p.$$(w === 1440 ? "[data-shot]" : ".fx-frame[data-shot]");
      for (const s of shots) {
        const id = await s.evaluate((el) => el.dataset.shot);
        await shoot(p, s, path.join(shotDir, `${theme}-${w}-${id}.png`));
      }
    }
    // 右栏预览:逐个文件类型切换后再审一遍(默认隐藏的面板不会进上面那次审计)
    const kinds = await p.$$eval("[data-pv]", (bs) => bs.map((b) => b.dataset.pv));
    for (const k of kinds) {
      await p.click(`[data-pv="${k}"]`);
      await p.mouse.move(1, 1);
      await p.waitForTimeout(60);
      const rr = await p.evaluate(audit, []);
      r.scrollBoxes = Math.max(r.scrollBoxes, rr.scrollBoxes);
      for (const key of KEYS) for (const x of rr[key]) if (!r[key].includes(x) && !r[key].some((y) => y.endsWith("] " + x))) r[key].push(`[预览 ${k}] ${x}`);
      if (shotDir && w === 1440) await shoot(p, await p.$("[data-shot=shell-preview]"), path.join(shotDir, `${theme}-${w}-pv-${k}.png`));
    }
    await p.click('[data-pv="docx"]');
    await p.mouse.move(1, 1);
    await p.waitForTimeout(60);
    const bad = r.overflowX > 0 || KEYS.some((k) => r[k].length) || errors.length || external.length;
    if (bad) fail++;
    console.log(`${bad ? "✗" : "✓"} ${theme} ${w}×${h} · 画框 ${r.frames} · 横向溢出 ${r.overflowX}px · 缺锚点 ${r.missingAnchors.length} · 断链 ${r.brokenLinks.length} · 缺图标 ${r.missingIcons.length} · 文字裁切 ${r.clippedText.length} · 弹层裁切 ${r.clippedPopovers.length} · 低对比 ${r.lowContrast.length} · 联网卡 ${r.egressHosts} 张/问题 ${r.egress.length} · 滚动容器 ${r.scrollBoxes} 个/问题 ${r.scroll.length} · 键盘与读屏 ${r.a11y.length} · 上游品牌 ${r.upstreamName.length} · 外部请求 ${external.length} · 脚本错误 ${errors.length}`);
    for (const k of KEYS) for (const x of r[k].slice(0, 14)) console.log(`    ${k}: ${x}`);
    for (const u of external.slice(0, 5)) console.log(`    external: ${u}`);
    for (const e of errors.slice(0, 5)) console.log(`    error: ${e}`);
    await ctx.close();
  }
}

// ── 交互走查(浅色 1440,新页面) ──
{
  const { ctx, p, errors, external } = await openPage(1440, 900, "light");
  const checks = [];
  const ok = (name, cond, detail = "") => { checks.push(`${cond ? "✓" : "✗"} ${name}${detail ? " · " + detail : ""}`); if (!cond) fail++; };
  const q = (fn, ...a) => p.evaluate(fn, ...a);

  // 1 排队菜单:键盘打开、方向键移动、回车「退回编辑」,原文回到输入框且发送键可用
  await p.click("#queue-demo [data-q-menu]"); // 初始是展开的,先收起
  ok("排队菜单可以收起", (await q(() => document.querySelector("#queue-demo [data-q-menu]").getAttribute("aria-expanded"))) === "false");
  await p.focus("#queue-demo [data-q-menu]");
  await p.keyboard.press("ArrowDown");
  ok("↓ 打开菜单并聚焦第一项", (await q(() => document.activeElement.dataset.qAct)) === "send");
  await p.keyboard.press("ArrowDown");
  ok("↓ 移到「退回编辑」", (await q(() => document.activeElement.textContent.trim())) === "退回编辑");
  await p.keyboard.press("Escape");
  ok("Esc 关闭并把焦点还给「⋯」", (await q(() => document.activeElement.matches("[data-q-menu]") && document.activeElement.getAttribute("aria-expanded") === "false")));
  await p.keyboard.press("ArrowDown");
  await p.keyboard.press("ArrowDown");
  await p.keyboard.press("Enter");
  const afterEdit = await q(() => ({ rows: document.querySelectorAll("#queue-demo [data-q-row]").length, text: document.querySelector("#queue-demo [data-q-input]").textContent, send: document.querySelector("#queue-demo .send").className, focus: document.activeElement.matches("[data-q-input]") }));
  ok("退回编辑:队列清空", afterEdit.rows === 0);
  ok("退回编辑:原文回到输入框", afterEdit.text.includes("再补一张按地区拆分的价格带分布图"), afterEdit.text.trim());
  ok("退回编辑:发送键可用、焦点在输入框", afterEdit.send.includes("is-ready") && afterEdit.focus);
  await p.click("[data-queue-reset]");
  ok("重置演示", (await q(() => document.querySelectorAll("#queue-demo [data-q-row]").length)) === 1);
  await p.click("#queue-demo [data-q-act=send]");
  const steer = await q(() => ({ steer: !!document.querySelector("#queue-demo [data-q-row].is-steer"), pill: document.querySelector("#queue-demo .ui-status.pill")?.textContent.trim() }));
  ok("立即发送:该条显示「正在插入」", steer.steer && steer.pill === "正在插入");
  await p.click("[data-queue-reset]");
  await p.click("#queue-demo [data-q-act=remove]");
  ok("移除:队列清空、输入框不变", (await q(() => !document.querySelector("#queue-demo [data-q-row]") && document.querySelector("#queue-demo [data-q-input]").textContent.trim() === "继续输入…")));
  await p.click("[data-queue-reset]");

  // 2 密钥显隐
  await p.click("[data-eye]");
  ok("密钥框:点眼睛显示明文", (await q(() => document.getElementById("pb-key").type)) === "text");
  await p.click("[data-eye]");
  ok("密钥框:再点恢复遮挡", (await q(() => document.getElementById("pb-key").type)) === "password");

  // 3 导入:全选、全不选后「导入所选」不可用;键盘空格勾选
  await p.click("[data-check-all]");
  ok("导入:全选", (await q(() => [...document.querySelectorAll("[data-import] tbody .ui-check")].every((b) => b.getAttribute("aria-checked") === "true"))));
  await p.click("[data-check-all]");
  const none = await q(() => ({ all: [...document.querySelectorAll("[data-import] tbody .ui-check")].every((b) => b.getAttribute("aria-checked") === "false"), dis: document.querySelector("[data-import-go]").getAttribute("aria-disabled"), lbl: document.querySelector("[data-import-count]").textContent }));
  ok("导入:全不选后主按钮不可用", none.all && none.dis === "true", none.lbl);
  await p.focus('[data-import] tbody .ui-check[aria-label="选择 feature-dev"]');
  await p.keyboard.press(" ");
  ok("导入:空格勾选一项并更新计数", (await q(() => document.querySelector("[data-import-count]").textContent)) === "已选 1 项 · 7 个组件");

  // 4 Tab 顺序:从排队画框起按 Tab,每个落点都有可见焦点环
  await p.focus("#queue-demo [data-q-menu]");
  let noRing = 0, stops = 0;
  for (let i = 0; i < 30; i++) {
    await p.keyboard.press("Tab");
    const s = await q(() => { const el = document.activeElement; if (!el || el === document.body) return null; const cs = getComputedStyle(el); return cs.boxShadow !== "none" || cs.outlineStyle !== "none"; });
    if (s === null) continue;
    stops++;
    if (!s) noRing++;
  }
  ok("Tab 落点都有焦点环", noRing === 0, `${stops} 个落点,无焦点环 ${noRing}`);

  // 5 尺寸切换后长列表仍停在底部
  await p.click('[data-set-size="1280"]');
  await p.waitForTimeout(120);
  const ends = await q(() => [...document.querySelectorAll("[data-scroll-end]")].filter((e) => e.getClientRects().length && !e.closest("[hidden]")).map((e) => e.scrollTop + e.clientHeight >= e.scrollHeight - 2));
  ok("切到 1280 后长列表仍在底部", ends.length > 0 && ends.every(Boolean), `${ends.filter(Boolean).length}/${ends.length}`);

  ok("交互走查无脚本错误、无外部请求", !errors.length && !external.length, [...errors, ...external].slice(0, 3).join(" | "));
  console.log("\n交互走查");
  for (const c of checks) console.log("  " + c);
  await ctx.close();
}

await browser.close();
console.log(fail ? `\n${fail} 项未通过` : "\n全部通过");
process.exit(fail ? 1 : 0);
