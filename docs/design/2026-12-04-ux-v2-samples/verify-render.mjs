// 评审稿渲染自检:Chromium 无头渲染 gallery.html / frames.html,
// 浅色 / 深色 × 1440×900 / 1280×800,逐项检查横向溢出、被裁切的文字与弹层、锚点、图标引用与文字对比度。
// 用法:node docs/design/2026-12-04-ux-v2-samples/verify-render.mjs [截图目录]
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const require = createRequire(path.join(here, "../../../packages/ui-mac/package.json"));
const { chromium } = require("playwright-core");
const shotDir = process.argv[2] || "";

const FRAME_ANCHORS = ["shell-chat", "shell-hub", "shell-automations", "shell-settings", "timeline-rich-blocks", "preview-single-tab", "topbar-activity", "settings-account-usage", "settings-models-byok", "settings-memory-storage", "command-palette"];
const GALLERY_ANCHORS = ["tokens", "cross-cutting", "tier-1-primitives", "tier-2-shell", "tier-3-patterns", "tier-4-rich-data"];
const SIZES = [{ w: 1440, h: 900 }, { w: 1280, h: 800 }];
const THEMES = ["light", "dark"];

function audit(anchors) {
  const out = { overflowX: 0, clippedText: [], clippedPopovers: [], missingAnchors: [], brokenLinks: [], missingIcons: [], lowContrast: [], frames: 0, units: 0 };
  const de = document.documentElement;
  out.overflowX = de.scrollWidth - de.clientWidth;
  for (const id of anchors) if (!document.getElementById(id)) out.missingAnchors.push(id);
  document.querySelectorAll('a[href^="#"]').forEach((a) => { const id = a.getAttribute("href").slice(1); if (id && !document.getElementById(id)) out.brokenLinks.push(id); });
  document.querySelectorAll("use").forEach((u) => { const h = u.getAttribute("href"); if (!document.querySelector(h)) out.missingIcons.push(h); });
  out.frames = document.querySelectorAll(".fr").length;
  out.units = document.querySelectorAll(".gx-unit .gx-no").length;

  const visible = (el) => { const s = getComputedStyle(el); return s.display !== "none" && s.visibility !== "hidden" && el.getClientRects().length > 0 && !el.closest("[hidden]"); };
  const clipAncestor = (el) => { for (let p = el.parentElement; p; p = p.parentElement) { const s = getComputedStyle(p); if (s.overflowX !== "visible" || s.overflow === "hidden") return p; } return null; };
  const label = (el) => (el.id ? "#" + el.id : el.className && typeof el.className === "string" ? "." + el.className.split(" ").slice(0, 2).join(".") : el.tagName.toLowerCase()) + " «" + (el.textContent || "").trim().slice(0, 24) + "»";
  const where = (el) => { const f = el.closest("section[id], .gx-unit[id]"); return f ? f.id : "?"; };

  // 文字被横向裁切(不含明确用省略号截断的元素)
  const textEls = [...document.querySelectorAll("body *")].filter((el) => visible(el) && [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim()));
  for (const el of textEls) {
    if (el.closest(".ellipsis, .lbl, .ds, .arg, .nm, .grow, .gx-cap, .sr, svg, .ui-term, .ui-code, .ui-cmd, .tb-title, [data-allow-clip]")) continue;
    const st = getComputedStyle(el);
    if (st.textOverflow === "ellipsis") continue;
    const r = el.getBoundingClientRect();
    const c = clipAncestor(el);
    if (!c) continue;
    const cr = c.getBoundingClientRect();
    if (r.right > cr.right + 1.5 && r.left < cr.right && r.top < cr.bottom && r.bottom > cr.top) out.clippedText.push(where(el) + " " + label(el) + ` (+${Math.round(r.right - cr.right)}px)`);
  }
  // 弹层必须完整可见:不被祖先裁切、不出画框
  document.querySelectorAll(".ui-pop:not(.static), .ui-popover:not(.static), .ui-tooltip:not(.static), .ui-sheet, .ui-scrim .ui-dialog").forEach((el) => {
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

  // 文字对比度(合成半透明背景)
  const parse = (c) => { const m = c.match(/rgba?\(([^)]+)\)/); if (!m) return null; const p = m[1].split(/[ ,/]+/).filter(Boolean).map(Number); return { r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1 }; };
  const lum = (c) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); }; return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b); };
  const blend = (top, bot) => ({ r: top.r * top.a + bot.r * (1 - top.a), g: top.g * top.a + bot.g * (1 - top.a), b: top.b * top.a + bot.b * (1 - top.a), a: 1 });
  const bgOf = (el) => { const stack = []; for (let p = el; p; p = p.parentElement) { const s = getComputedStyle(p); const c = parse(s.backgroundColor); if (c && c.a > 0) { stack.push(c); if (c.a >= 1) break; } if (s.backgroundImage && s.backgroundImage !== "none") return null; } let base = { r: 255, g: 255, b: 255, a: 1 }; if (document.documentElement.dataset.theme === "dark") base = { r: 11, g: 11, b: 13, a: 1 }; for (let i = stack.length - 1; i >= 0; i--) base = blend(stack[i], base); return base; };
  const seen = new Set();
  for (const el of textEls) {
    if (el.closest("svg, .ui-skel, .ui-media, .ui-term, [aria-disabled=true], [disabled], .is-disabled, .ui-option[aria-disabled], .gx-sw, .ui-badge.sq, .ui-scrim > :not(.ui-dialog, .ui-cmdk), .is-loading, [data-allow-contrast]")) continue;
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
import fs from "node:fs";
import os from "node:os";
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
try { browser = await chromium.launch(); } catch { browser = await chromium.launch({ executablePath: findChromium() }); }
let fail = 0;
const only = process.env.ONLY; // 可选:只跑一页,如 ONLY=gallery.html
for (const page of ["gallery.html", "frames.html"].filter((x) => !only || x === only)) {
  for (const theme of THEMES) {
    for (const { w, h } of SIZES) {
      const ctx = await browser.newContext({ viewport: { width: page === "frames.html" ? w + 96 : w, height: h }, deviceScaleFactor: 1 });
      const p = await ctx.newPage();
      const errors = [];
      p.on("pageerror", (e) => errors.push(String(e)));
      p.on("console", (m) => m.type() === "error" && errors.push(m.text()));
      const url = pathToFileURL(path.join(here, page)).href + `?theme=${theme}&size=${w}`;
      await p.goto(url);
      await p.waitForFunction(() => document.documentElement.dataset.ready === "1");
      await p.waitForTimeout(150);
      // 截图时评审工具条不悬浮,免得盖住画框顶栏(不改变布局尺寸)
      await p.addStyleTag({ content: ".fx-bar, .gx-bar { position: static !important; }" });
      const r = await p.evaluate(audit, page === "frames.html" ? FRAME_ANCHORS : GALLERY_ANCHORS);
      // 右栏预览页签的每种文件:逐个切换后再审一遍(默认隐藏的面板不会进上面那次审计)
      const pvShots = [];
      if (page === "frames.html") {
        const kinds = await p.$$eval("[data-pv]", (bs) => bs.map((b) => b.dataset.pv));
        for (const k of kinds) {
          await p.click(`[data-pv="${k}"]`);
          await p.mouse.move(1, 1); // 鼠标移开,截图里不出现悬停态
          await p.waitForTimeout(60);
          const rr = await p.evaluate(audit, []);
          for (const key of ["clippedText", "clippedPopovers", "missingIcons", "lowContrast"]) for (const x of rr[key]) if (!r[key].includes(x) && !r[key].some((y) => y.endsWith("] " + x))) r[key].push(`[预览 ${k}] ${x}`);
          pvShots.push(k);
          if (shotDir && w === 1440) await (await p.$("#preview-single-tab .fx-frame")).screenshot({ path: path.join(shotDir, `frames-${theme}-${w}-pv-${k}.png`) });
        }
        await p.click('[data-pv="xlsx"]');
      }
      const bad = r.overflowX > 0 || r.clippedText.length || r.clippedPopovers.length || r.missingAnchors.length || r.brokenLinks.length || r.missingIcons.length || r.lowContrast.length || errors.length;
      if (bad) fail++;
      console.log(`${bad ? "✗" : "✓"} ${page} ${theme} ${w}×${h} · 画框 ${r.frames} · 单元 ${r.units} · 横向溢出 ${r.overflowX}px · 文字裁切 ${r.clippedText.length} · 弹层裁切 ${r.clippedPopovers.length} · 缺锚点 ${r.missingAnchors.length} · 断链 ${r.brokenLinks.length} · 缺图标 ${r.missingIcons.length} · 低对比 ${r.lowContrast.length} · 脚本错误 ${errors.length}`);
      for (const k of ["clippedText", "clippedPopovers", "missingAnchors", "brokenLinks", "missingIcons", "lowContrast"]) for (const x of r[k].slice(0, 12)) console.log(`    ${k}: ${x}`);
      for (const e of errors.slice(0, 5)) console.log(`    error: ${e}`);
      if (shotDir) {
        await p.mouse.move(1, 1);
        const name = `${page.replace(".html", "")}-${theme}-${w}`;
        if (page === "frames.html") {
          const frames = await p.$$("section[id] > .fx-frame");
          for (const f of frames) { const id = await f.evaluate((el) => el.dataset.shot || el.closest("section").id); await f.screenshot({ path: path.join(shotDir, `${name}-${id}.png`) }); }
        } else if (w === 1440) {
          const units = await p.$$(".gx-unit");
          for (const [i, u] of units.entries()) await u.screenshot({ path: path.join(shotDir, `${name}-u${String(i).padStart(2, "0")}.png`) });
        } else await p.screenshot({ path: path.join(shotDir, `${name}.png`), fullPage: true });
      }
      await ctx.close();
    }
  }
}
await browser.close();
console.log(fail ? `\n${fail} 组未通过` : "\n全部通过");
process.exit(fail ? 1 : 0);
