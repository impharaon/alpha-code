/*
 * 评审稿共用脚本:lucide 图标与品牌图标精灵、主题 / 尺寸切换、组件的演示交互、SVG 图表原语。
 * 写法:<i data-i="search"></i> → lucide 图标;<i data-b="github"></i> → 品牌图标。
 * 图表:<div data-chart="area" data-series='[...]'></div> 等,渲染为真实 SVG。
 */
(function () {
  "use strict";

  // ── lucide 图标(24 网格,描边 1.75,圆角端点) ──
  const I = {
    search: '<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>',
    plus: '<path d="M5 12h14"/><path d="M12 5v14"/>',
    minus: '<path d="M5 12h14"/>',
    x: '<path d="M18 6 6 18"/><path d="m6 6 12 12"/>',
    check: '<path d="M20 6 9 17l-5-5"/>',
    "chevron-right": '<path d="m9 18 6-6-6-6"/>',
    "chevron-left": '<path d="m15 18-6-6 6-6"/>',
    "chevron-down": '<path d="m6 9 6 6 6-6"/>',
    "chevron-up": '<path d="m18 15-6-6-6 6"/>',
    "chevrons-up-down": '<path d="m7 15 5 5 5-5"/><path d="m7 9 5-5 5 5"/>',
    more: '<circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/>',
    message: '<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>',
    blocks: '<rect width="7" height="7" x="14" y="3" rx="1"/><path d="M10 21V8a1 1 0 0 0-1-1H4a1 1 0 0 0-1 1v12a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-5a1 1 0 0 0-1-1H3"/>',
    clock: '<circle cx="12" cy="12" r="10"/><path d="M12 6v6l4 2"/>',
    settings: '<path d="M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z"/><circle cx="12" cy="12" r="3"/>',
    folder: '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>',
    "folder-open": '<path d="m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"/>',
    file: '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/>',
    "file-text": '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 9H8"/><path d="M16 13H8"/><path d="M16 17H8"/>',
    "file-code": '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="m10 13-2 2 2 2"/><path d="m14 17 2-2-2-2"/>',
    "file-sheet": '<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M8 13h2"/><path d="M14 13h2"/><path d="M8 17h2"/><path d="M14 17h2"/>',
    terminal: '<path d="m4 17 6-6-6-6"/><path d="M12 19h8"/>',
    "git-compare": '<circle cx="18" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><path d="M13 6h3a2 2 0 0 1 2 2v7"/><path d="M11 18H8a2 2 0 0 1-2-2V9"/>',
    "git-branch": '<path d="M6 3v12"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>',
    "git-pr": '<circle cx="18" cy="18" r="3"/><circle cx="6" cy="6" r="3"/><path d="M13 6h3a2 2 0 0 1 2 2v7"/><path d="M6 9v12"/>',
    "panel-right": '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/>',
    "panel-left": '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M9 3v18"/>',
    "panel-bottom": '<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 15h18"/>',
    "arrow-up": '<path d="m5 12 7-7 7 7"/><path d="M12 19V5"/>',
    "arrow-left": '<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>',
    "arrow-right": '<path d="M5 12h14"/><path d="m12 5 7 7-7 7"/>',
    "arrow-up-right": '<path d="M7 7h10v10"/><path d="M7 17 17 7"/>',
    "arrow-down-right": '<path d="m7 7 10 10"/><path d="M17 7v10H7"/>',
    "arrow-up-down": '<path d="m21 16-4 4-4-4"/><path d="M17 20V4"/><path d="m3 8 4-4 4 4"/><path d="M7 4v16"/>',
    "corner-down-left": '<path d="m9 10-5 5 5 5"/><path d="M20 4v7a4 4 0 0 1-4 4H4"/>',
    square: '<rect width="12" height="12" x="6" y="6" rx="2" fill="currentColor" stroke="none"/>',
    paperclip: '<path d="m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48"/>',
    at: '<circle cx="12" cy="12" r="4"/><path d="M16 8v5a3 3 0 0 0 6 0v-1a10 10 0 1 0-4 8"/>',
    mic: '<path d="M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z"/><path d="M19 10v2a7 7 0 0 1-14 0v-2"/><path d="M12 19v3"/>',
    image: '<rect width="18" height="18" x="3" y="3" rx="2"/><circle cx="9" cy="9" r="2"/><path d="m21 15-3.086-3.086a2 2 0 0 0-2.828 0L6 21"/>',
    video: '<path d="m16 13 5.223 3.482a.5.5 0 0 0 .777-.416V7.87a.5.5 0 0 0-.752-.432L16 10.5"/><rect x="2" y="6" width="14" height="12" rx="2"/>',
    download: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m7 10 5 5 5-5"/><path d="M12 15V3"/>',
    upload: '<path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m17 8-5-5-5 5"/><path d="M12 3v12"/>',
    external: '<path d="M15 3h6v6"/><path d="M10 14 21 3"/><path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"/>',
    copy: '<rect width="14" height="14" x="8" y="8" rx="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>',
    "zoom-in": '<circle cx="11" cy="11" r="8"/><path d="m21 21-4.35-4.35"/><path d="M11 8v6"/><path d="M8 11h6"/>',
    "zoom-out": '<circle cx="11" cy="11" r="8"/><path d="m21 21-4.35-4.35"/><path d="M8 11h6"/>',
    maximize: '<path d="M15 3h6v6"/><path d="M9 21H3v-6"/><path d="M21 3l-7 7"/><path d="M3 21l7-7"/>',
    play: '<path d="M7 4.5v15a.8.8 0 0 0 1.2.7l12.2-7.5a.8.8 0 0 0 0-1.4L8.2 3.8A.8.8 0 0 0 7 4.5z" fill="currentColor" stroke="none"/>',
    pause: '<rect x="6" y="4" width="4" height="16" rx="1" fill="currentColor" stroke="none"/><rect x="14" y="4" width="4" height="16" rx="1" fill="currentColor" stroke="none"/>',
    volume: '<path d="M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298z"/><path d="M16 9a5 5 0 0 1 0 6"/><path d="M19.364 18.364a9 9 0 0 0 0-12.728"/>',
    cloud: '<path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z"/>',
    monitor: '<rect width="20" height="14" x="2" y="3" rx="2"/><path d="M8 21h8"/><path d="M12 17v4"/>',
    "hard-drive": '<path d="M22 12H2"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/><path d="M6 16h.01"/><path d="M10 16h.01"/>',
    database: '<ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5V19A9 3 0 0 0 21 19V5"/><path d="M3 12A9 3 0 0 0 21 12"/>',
    key: '<path d="M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z"/><circle cx="16.5" cy="7.5" r=".5" fill="currentColor"/>',
    shield: '<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>',
    "shield-check": '<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="m9 12 2 2 4-4"/>',
    user: '<path d="M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2"/><circle cx="12" cy="7" r="4"/>',
    bell: '<path d="M10.268 21a2 2 0 0 0 3.464 0"/><path d="M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326"/>',
    sun: '<circle cx="12" cy="12" r="4"/><path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/><path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.34 17.66-1.41 1.41"/><path d="m19.07 4.93-1.41 1.41"/>',
    moon: '<path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/>',
    keyboard: '<path d="M10 8h.01"/><path d="M12 12h.01"/><path d="M14 8h.01"/><path d="M16 12h.01"/><path d="M18 8h.01"/><path d="M6 8h.01"/><path d="M7 16h10"/><path d="M8 12h.01"/><rect width="20" height="16" x="2" y="4" rx="2"/>',
    globe: '<circle cx="12" cy="12" r="10"/><path d="M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20"/><path d="M2 12h20"/>',
    notebook: '<path d="M2 6h4"/><path d="M2 10h4"/><path d="M2 14h4"/><path d="M2 18h4"/><rect width="16" height="20" x="4" y="2" rx="2"/><path d="M9.5 8h5"/><path d="M9.5 12H16"/><path d="M9.5 16H14"/>',
    book: '<path d="M12 7v14"/><path d="M3 18a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h5a4 4 0 0 1 4 4 4 4 0 0 1 4-4h5a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6a3 3 0 0 0-3 3 3 3 0 0 0-3-3z"/>',
    wallet: '<path d="M19 7V4a1 1 0 0 0-1-1H5a2 2 0 0 0 0 4h15a1 1 0 0 1 1 1v4h-3a2 2 0 0 0 0 4h3a1 1 0 0 0 1-1v-2a1 1 0 0 0-1-1"/><path d="M3 5v14a2 2 0 0 0 2 2h15a1 1 0 0 0 1-1v-4"/>',
    chart: '<path d="M3 3v16a2 2 0 0 0 2 2h16"/><path d="M18 17V9"/><path d="M13 17V5"/><path d="M8 17v-3"/>',
    gauge: '<path d="m12 14 4-4"/><path d="M3.34 19a10 10 0 1 1 17.32 0"/>',
    sliders: '<path d="M21 4h-7"/><path d="M10 4H3"/><path d="M21 12h-9"/><path d="M8 12H3"/><path d="M21 20h-5"/><path d="M12 20H3"/><path d="M14 2v4"/><path d="M8 10v4"/><path d="M16 18v4"/>',
    calendar: '<path d="M8 2v4"/><path d="M16 2v4"/><rect width="18" height="18" x="3" y="4" rx="2"/><path d="M3 10h18"/>',
    history: '<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/><path d="M12 7v5l4 2"/>',
    trash: '<path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/><path d="M10 11v6"/><path d="M14 11v6"/>',
    pencil: '<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/><path d="m15 5 4 4"/>',
    eye: '<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/>',
    code: '<path d="m16 18 6-6-6-6"/><path d="m8 6-6 6 6 6"/>',
    lock: '<rect width="18" height="11" x="3" y="11" rx="2"/><path d="M7 11V7a5 5 0 0 1 10 0v4"/>',
    bot: '<path d="M12 8V4H8"/><rect width="16" height="12" x="4" y="8" rx="2"/><path d="M2 14h2"/><path d="M20 14h2"/><path d="M15 13v2"/><path d="M9 13v2"/>',
    package: '<path d="M11 21.73a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73z"/><path d="M12 22V12"/><path d="m3.3 7 7.703 4.734a2 2 0 0 0 1.994 0L20.7 7"/><path d="m7.5 4.27 9 5.15"/>',
    plug: '<path d="M12 22v-5"/><path d="M9 8V2"/><path d="M15 8V2"/><path d="M18 8v5a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V8Z"/>',
    zap: '<path d="M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z"/>',
    command: '<path d="M15 6v12a3 3 0 1 0 3-3H6a3 3 0 1 0 3 3V6a3 3 0 1 0-3 3h12a3 3 0 1 0-3-3"/>',
    wrench: '<path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z"/>',
    "circle-check": '<circle cx="12" cy="12" r="10"/><path d="m9 12 2 2 4-4"/>',
    "circle-alert": '<circle cx="12" cy="12" r="10"/><path d="M12 8v4"/><path d="M12 16h.01"/>',
    "circle-x": '<circle cx="12" cy="12" r="10"/><path d="m15 9-6 6"/><path d="m9 9 6 6"/>',
    "circle-help": '<circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3"/><path d="M12 17h.01"/>',
    alert: '<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>',
    info: '<circle cx="12" cy="12" r="10"/><path d="M12 16v-4"/><path d="M12 8h.01"/>',
    loader: '<path d="M21 12a9 9 0 1 1-6.219-8.56"/>',
    refresh: '<path d="M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8"/><path d="M21 3v5h-5"/><path d="M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16"/><path d="M8 16H3v5"/>',
    undo: '<path d="M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8"/><path d="M3 3v5h5"/>',
    link: '<path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/>',
    filter: '<path d="M3 6h18"/><path d="M7 12h10"/><path d="M10 18h4"/>',
    "pause-circle": '<circle cx="12" cy="12" r="10"/><path d="M10 15V9"/><path d="M14 15V9"/>',
    presentation: '<path d="M2 3h20"/><path d="M21 3v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V3"/><path d="m7 21 5-5 5 5"/>',
    workflow: '<rect width="8" height="8" x="3" y="3" rx="2"/><path d="M7 11v4a2 2 0 0 0 2 2h4"/><rect width="8" height="8" x="13" y="13" rx="2"/>',
    table: '<path d="M12 3v18"/><rect width="18" height="18" x="3" y="3" rx="2"/><path d="M3 9h18"/><path d="M3 15h18"/>',
    map: '<path d="M14.106 5.553a2 2 0 0 0 1.788 0l3.659-1.83A1 1 0 0 1 21 4.619v12.764a1 1 0 0 1-.553.894l-4.553 2.277a2 2 0 0 1-1.788 0l-4.212-2.106a2 2 0 0 0-1.788 0l-3.659 1.83A1 1 0 0 1 3 19.381V6.618a1 1 0 0 1 .553-.894l4.553-2.277a2 2 0 0 1 1.788 0z"/><path d="M15 5.764v15"/><path d="M9 3.236v15"/>',
    compass: '<path d="m16.24 7.76-1.804 5.411a2 2 0 0 1-1.265 1.265L7.76 16.24l1.804-5.411a2 2 0 0 1 1.265-1.265z"/><circle cx="12" cy="12" r="10"/>',
    cpu: '<rect width="16" height="16" x="4" y="4" rx="2"/><rect width="6" height="6" x="9" y="9" rx="1"/><path d="M15 2v2"/><path d="M15 20v2"/><path d="M2 15h2"/><path d="M2 9h2"/><path d="M20 15h2"/><path d="M20 9h2"/><path d="M9 2v2"/><path d="M9 20v2"/>',
    server: '<rect width="20" height="8" x="2" y="2" rx="2"/><rect width="20" height="8" x="2" y="14" rx="2"/><path d="M6 6h.01"/><path d="M6 18h.01"/>',
    activity: '<path d="M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"/>',
    archive: '<rect width="20" height="5" x="2" y="3" rx="1"/><path d="M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8"/><path d="M10 12h4"/>',
    grip: '<circle cx="9" cy="12" r="1"/><circle cx="9" cy="5" r="1"/><circle cx="9" cy="19" r="1"/><circle cx="15" cy="12" r="1"/><circle cx="15" cy="5" r="1"/><circle cx="15" cy="19" r="1"/>',
    "square-terminal": '<path d="m7 11 2-2-2-2"/><path d="M11 13h4"/><rect width="18" height="18" x="3" y="3" rx="2"/>',
    "log-out": '<path d="m16 17 5-5-5-5"/><path d="M21 12H9"/><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"/>',
    "list-tree": '<path d="M21 12h-8"/><path d="M21 6H8"/><path d="M21 18h-8"/><path d="M3 6v4c0 1.1.9 2 2 2h3"/><path d="M3 10v6c0 1.1.9 2 2 2h3"/>',
    layers: '<path d="M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83z"/><path d="m22 17.65-9.17 4.16a2 2 0 0 1-1.66 0L2 17.65"/><path d="m22 12.65-9.17 4.16a2 2 0 0 1-1.66 0L2 12.65"/>',
    hash: '<path d="M4 9h16"/><path d="M4 15h16"/><path d="M10 3 8 21"/><path d="M16 3l-2 18"/>',
    pin: '<path d="M12 17v5"/><path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"/>',
    send: '<path d="M14.536 21.686a.5.5 0 0 0 .937-.024l6.5-19a.496.496 0 0 0-.635-.635l-19 6.5a.5.5 0 0 0-.024.937l7.93 3.18a2 2 0 0 1 1.112 1.11z"/><path d="m21.854 2.147-10.94 10.939"/>',
    "skip-fwd": '<path d="M4 4l10 8-10 8z" fill="currentColor" stroke="none"/><path d="M19 5v14"/>',
    circle: '<circle cx="12" cy="12" r="10"/>',
    ban: '<circle cx="12" cy="12" r="10"/><path d="m4.9 4.9 14.2 14.2"/>',
  };

  // ── 品牌图标(仅用于真实品牌;不用单字母方块冒充) ──
  const B = {
    github: '<path fill="currentColor" d="M12 .3a12 12 0 0 0-3.8 23.38c.6.12.83-.26.83-.57L9 21.07c-3.34.72-4.04-1.61-4.04-1.61-.55-1.39-1.34-1.76-1.34-1.76-1.08-.74.09-.73.09-.73 1.2.09 1.83 1.24 1.83 1.24 1.07 1.83 2.81 1.3 3.5 1 .1-.78.42-1.31.76-1.61-2.67-.3-5.47-1.33-5.47-5.93 0-1.31.47-2.38 1.24-3.22-.14-.3-.54-1.52.1-3.18 0 0 1-.32 3.3 1.23a11.5 11.5 0 0 1 6 0c2.28-1.55 3.29-1.23 3.29-1.23.64 1.66.24 2.88.12 3.18a4.65 4.65 0 0 1 1.23 3.22c0 4.61-2.8 5.63-5.48 5.92.42.36.81 1.1.81 2.22l-.01 3.29c0 .31.2.69.82.57A12 12 0 0 0 12 .3"/>',
    excel: '<rect x="6.5" y="2.5" width="15" height="19" rx="2" fill="#21A366"/><path d="M6.5 8.8h15v6.4h-15z" fill="#107C41"/><path d="M14 2.5h5.5a2 2 0 0 1 2 2v4.3H14z" fill="#33C481"/><rect x="2.5" y="6.5" width="11" height="11" rx="1.8" fill="#107C41"/><path d="M5.3 9.2h2l1.1 2 1.1-2h1.9l-1.95 2.8 2 2.8h-2l-1.15-2.05-1.15 2.05h-1.95l2-2.8z" fill="#fff"/>',
    word: '<rect x="6.5" y="2.5" width="15" height="19" rx="2" fill="#2B7CD3"/><path d="M6.5 8.8h15v6.4h-15z" fill="#185ABD"/><path d="M14 2.5h5.5a2 2 0 0 1 2 2v4.3H14z" fill="#41A5EE"/><rect x="2.5" y="6.5" width="11" height="11" rx="1.8" fill="#185ABD"/><path d="M4.6 9.2h1.6l.85 3.6.95-3.6h1.4l.95 3.6.85-3.6h1.55l-1.6 5.6h-1.45L8 11.3l-.95 3.5H5.6z" fill="#fff"/>',
    ppt: '<rect x="6.5" y="2.5" width="15" height="19" rx="2" fill="#ED6C47"/><path d="M14 2.5h5.5a2 2 0 0 1 2 2v4.3H14z" fill="#FF8F6B"/><path d="M6.5 15.2h15v4.3a2 2 0 0 1-2 2h-11a2 2 0 0 1-2-2z" fill="#D35230"/><rect x="2.5" y="6.5" width="11" height="11" rx="1.8" fill="#C43E1C"/><path d="M6.1 9.2h2.6c1.35 0 2.15.72 2.15 1.86 0 1.2-.86 1.92-2.2 1.92h-1v1.82H6.1zm1.55 1.2v1.4h.9c.5 0 .8-.26.8-.7s-.3-.7-.8-.7z" fill="#fff"/>',
    pdf: '<path d="M6 2.5h8.5l5 5v12.5a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 20V4A1.5 1.5 0 0 1 6 2.5z" fill="#E5322D"/><path d="M14.5 2.5v4a1 1 0 0 0 1 1h4z" fill="#F58A86"/><path d="M8 17.6c1.6-1.1 3.1-3.9 3.6-6.4.3-1.5-.4-1.9-.8-1.3-.5.8.2 3.1 1.9 4.8 1.2 1.2 3 1.7 3.4 1 .3-.6-.9-1.2-3.2-1-2.5.2-4.6 1.5-5 2.3-.2.5.1.8.1.6z" fill="none" stroke="#fff" stroke-width="1.1" stroke-linejoin="round"/>',
    sqlite: '<path d="M4.5 6c0-1.66 3.36-3 7.5-3s7.5 1.34 7.5 3v12c0 1.66-3.36 3-7.5 3s-7.5-1.34-7.5-3z" fill="#0F80CC"/><ellipse cx="12" cy="6" rx="7.5" ry="3" fill="#5FB3E6"/><path d="M15.3 8.6c-1.9 1.6-3.2 4.4-3.6 9.4M11.7 18c.6-2.4 1.7-4 3-4.9" fill="none" stroke="#fff" stroke-width="1.4" stroke-linecap="round"/>',
    figma: '<path d="M8.6 2h3.4v6.4H8.6a3.2 3.2 0 0 1 0-6.4z" fill="#F24E1E"/><path d="M12 2h3.4a3.2 3.2 0 0 1 0 6.4H12z" fill="#FF7262"/><path d="M8.6 8.4H12v6.4H8.6a3.2 3.2 0 0 1 0-6.4z" fill="#A259FF"/><circle cx="15.4" cy="11.6" r="3.2" fill="#1ABCFE"/><path d="M8.6 14.8H12V18a3.2 3.2 0 1 1-3.4-3.2z" fill="#0ACF83"/>',
    slack: '<rect x="9" y="2.5" width="3" height="8.5" rx="1.5" fill="#36C5F0"/><rect x="2.5" y="9" width="6" height="3" rx="1.5" fill="#36C5F0"/><rect x="13" y="9" width="8.5" height="3" rx="1.5" fill="#2EB67D"/><rect x="13" y="2.5" width="3" height="6" rx="1.5" fill="#2EB67D"/><rect x="12" y="13" width="3" height="8.5" rx="1.5" fill="#ECB22E"/><rect x="15.5" y="12" width="6" height="3" rx="1.5" fill="#ECB22E"/><rect x="2.5" y="12" width="8.5" height="3" rx="1.5" fill="#E01E5A"/><rect x="8" y="15.5" width="3" height="6" rx="1.5" fill="#E01E5A"/>',
    notion: '<rect x="3" y="2.5" width="18" height="19" rx="3" fill="#fff" stroke="#111" stroke-width="1.4"/><path d="M8.2 7h2.1l4 6.3V7h1.6v10h-1.9l-4.2-6.5V17H8.2z" fill="#111"/>',
    linear: '<circle cx="12" cy="12" r="9.5" fill="#5E6AD2"/><path d="M4.2 14.3l5.5 5.5M3.3 10.9l9.8 9.8M4.3 7.4l12.3 12.3M6.6 5.1l12.3 12.3M9.5 3.4l11.1 11.1" stroke="#fff" stroke-width="1" opacity=".9"/>',
    drive: '<path d="M8 3h8l7 12h-8z" fill="#FFBA00"/><path d="M8 3 1 15l4 6.5 7-12z" fill="#00AC47"/><path d="M5 21.5h14l4-6.5H9z" fill="#4285F4"/>',
    gmail: '<path d="M3.5 19H6V9.7L2 6.7v10.8A1.5 1.5 0 0 0 3.5 19z" fill="#4285F4"/><path d="M18 19h2.5a1.5 1.5 0 0 0 1.5-1.5V6.7l-4 3z" fill="#34A853"/><path d="M18 5.5v4.2l4-3V5.6c0-1.4-1.6-2.2-2.7-1.3z" fill="#FBBC04"/><path d="M6 9.7V5.5l6 4.5 6-4.5v4.2l-6 4.5z" fill="#EA4335"/><path d="M2 5.6v1.1l4 3V5.5L4.7 4.3C3.6 3.4 2 4.2 2 5.6z" fill="#C5221F"/>',
    vscode: '<path d="M17.2 2.3 9.4 9.6 4.9 6.2 3 7.1v9.8l1.9.9 4.5-3.4 7.8 7.3 3.8-1.6V3.9z" fill="#0078D4"/><path d="M17.2 7.6v8.8L11.4 12z" fill="#fff"/><path d="M4.9 9.3 7.4 12l-2.5 2.7z" fill="#fff"/>',
    anthropic: '<path d="M13.83 4.5h-3.4L4 19.5h3.48l1.27-3.2h6.5l1.27 3.2H20zm-4 9.1 2.12-5.36 2.13 5.36z" fill="currentColor"/>',
    chrome: '<circle cx="12" cy="12" r="10" fill="#DB4437"/><path d="M12 2a10 10 0 0 1 8.66 5H12a5 5 0 0 0-4.33 2.5L3.34 7A10 10 0 0 1 12 2z" fill="#DB4437"/><path d="M20.66 7A10 10 0 0 1 12 22l4.33-7.5A5 5 0 0 0 16.33 9.5 5 5 0 0 0 12 7z" fill="#FFCD40"/><path d="M12 22A10 10 0 0 1 3.34 7l4.33 7.5A5 5 0 0 0 12 17h4.33z" fill="#0F9D58"/><circle cx="12" cy="12" r="4" fill="#fff"/><circle cx="12" cy="12" r="3.1" fill="#4285F4"/>',
    libreoffice: '<path d="M6 2.5h8.5l5 5V20a1.5 1.5 0 0 1-1.5 1.5H6A1.5 1.5 0 0 1 4.5 20V4A1.5 1.5 0 0 1 6 2.5z" fill="#18A303"/><path d="M14.5 2.5v4a1 1 0 0 0 1 1h4z" fill="#8ED07F"/><path d="M8 11h8M8 14h8M8 17h5" stroke="#fff" stroke-width="1.4" stroke-linecap="round"/>',
  };

  function sprite() {
    const sym = (p, id, body, vb) => `<symbol id="${p}-${id}" viewBox="${vb || "0 0 24 24"}">${body}</symbol>`;
    let s = '<svg width="0" height="0" style="position:absolute" aria-hidden="true">';
    for (const k in I) s += sym("i", k, I[k]);
    for (const k in B) s += sym("b", k, B[k]);
    return s + "</svg>";
  }

  function hydrateIcons(root) {
    root.querySelectorAll("i[data-i]").forEach((el) => {
      const n = el.dataset.i;
      const cls = ["ic", el.className].filter(Boolean).join(" ");
      el.outerHTML = `<svg class="${cls}" aria-hidden="true"><use href="#i-${n}"/></svg>`;
    });
    root.querySelectorAll("i[data-b]").forEach((el) => {
      const cls = ["brand", el.className].filter(Boolean).join(" ");
      el.outerHTML = `<svg class="${cls}" aria-hidden="true"><use href="#b-${el.dataset.b}"/></svg>`;
    });
  }

  // ── SVG 图表原语(Area / Bar / Donut / Sparkline / Line) ──
  const ns = (tag, a, txt) => { let s = `<${tag}`; for (const k in a) s += ` ${k}="${a[k]}"`; return txt == null ? s + "/>" : s + ">" + txt + `</${tag}>`; };
  const nice = (v) => { const p = Math.pow(10, Math.floor(Math.log10(v))); const m = v / p; return (m <= 1 ? 1 : m <= 2 ? 2 : m <= 2.5 ? 2.5 : m <= 5 ? 5 : 10) * p; };
  const fmt = (v, u) => (v === 0 ? "0" : u ? v + u : String(v));

  function axes(w, h, pad, max, ticks, labels, unit) {
    let s = "";
    for (let i = 0; i <= ticks; i++) {
      const y = pad.t + (h - pad.t - pad.b) * (1 - i / ticks);
      s += ns("line", { class: "grid", x1: pad.l, x2: w - pad.r, y1: y, y2: y });
      s += ns("text", { class: "axis", x: pad.l - 8, y: y + 3.5, "text-anchor": "end" }, fmt(Math.round((max * i) / ticks * 10) / 10, unit));
    }
    labels.forEach((t, i) => {
      const x = pad.l + ((w - pad.l - pad.r) * (i + 0.5)) / labels.length;
      s += ns("text", { class: "axis", x, y: h - 6, "text-anchor": "middle" }, t);
    });
    return s;
  }

  function area(el) {
    const w = +el.dataset.w || 560, h = +el.dataset.h || 200, unit = el.dataset.unit || "";
    const series = JSON.parse(el.dataset.series), labels = JSON.parse(el.dataset.labels);
    const stacked = el.dataset.stack === "1";
    const pad = { t: 10, r: 8, b: 24, l: 40 };
    const n = labels.length;
    const sums = labels.map((_, i) => series.reduce((a, s) => a + s.v[i], 0));
    const max = el.dataset.max ? +el.dataset.max : nice(Math.max(...(stacked ? sums : series.flatMap((s) => s.v))) * 1.1);
    const X = (i) => pad.l + ((w - pad.l - pad.r) * (i + 0.5)) / n;
    const Y = (v) => pad.t + (h - pad.t - pad.b) * (1 - v / max);
    let s = axes(w, h, pad, max, 4, labels, unit);
    const base = labels.map(() => 0);
    const id = "g" + Math.random().toString(36).slice(2, 7);
    series.forEach((se, k) => {
      const top = se.v.map((v, i) => (stacked ? base[i] + v : v));
      const pts = top.map((v, i) => `${X(i).toFixed(1)},${Y(v).toFixed(1)}`);
      const bot = (stacked ? base : labels.map(() => 0)).map((v, i) => `${X(i).toFixed(1)},${Y(v).toFixed(1)}`).reverse();
      s += `<defs><linearGradient id="${id}${k}" x1="0" x2="0" y1="0" y2="1"><stop offset="0" stop-color="var(--a-chart-${se.c})" stop-opacity="${stacked ? 0.55 : 0.28}"/><stop offset="1" stop-color="var(--a-chart-${se.c})" stop-opacity="${stacked ? 0.3 : 0.02}"/></linearGradient></defs>`;
      s += ns("polygon", { points: pts.concat(bot).join(" "), fill: `url(#${id}${k})` });
      s += ns("polyline", { points: pts.join(" "), fill: "none", stroke: `var(--a-chart-${se.c})`, "stroke-width": 1.75, "stroke-linejoin": "round", "stroke-linecap": "round" });
      if (stacked) top.forEach((v, i) => (base[i] = v));
    });
    const hi = el.dataset.hi != null ? +el.dataset.hi : -1;
    if (hi >= 0) {
      const v = stacked ? sums[hi] : series[0].v[hi];
      s += ns("line", { x1: X(hi), x2: X(hi), y1: pad.t, y2: h - pad.b, stroke: "var(--a-border-strong)", "stroke-dasharray": "3 3" });
      s += ns("circle", { cx: X(hi), cy: Y(v), r: 3.5, fill: "var(--a-bg-canvas)", stroke: `var(--a-chart-${series[series.length - 1].c})`, "stroke-width": 2 });
    }
    el.innerHTML = `<svg class="ui-chart" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" role="img">${s}</svg>`;
  }

  function bar(el) {
    const w = +el.dataset.w || 420, h = +el.dataset.h || 200, unit = el.dataset.unit || "";
    const series = JSON.parse(el.dataset.series), labels = JSON.parse(el.dataset.labels);
    const pad = { t: 14, r: 8, b: 24, l: 40 };
    const max = el.dataset.max ? +el.dataset.max : nice(Math.max(...series.flatMap((s) => s.v)) * 1.12);
    const n = labels.length, gw = (w - pad.l - pad.r) / n, bw = Math.min(18, (gw * 0.62) / series.length);
    let s = axes(w, h, pad, max, 4, labels, unit);
    series.forEach((se, k) => se.v.forEach((v, i) => {
      const x = pad.l + gw * i + gw / 2 - (bw * series.length) / 2 + k * bw + 1;
      const y = pad.t + (h - pad.t - pad.b) * (1 - v / max);
      s += ns("rect", { x: x.toFixed(1), y: y.toFixed(1), width: bw - 2, height: (h - pad.b - y).toFixed(1), rx: 2.5, fill: `var(--a-chart-${se.c})` });
      if (el.dataset.vals === "1") s += ns("text", { class: "val", x: (x + (bw - 2) / 2).toFixed(1), y: y - 4, "text-anchor": "middle" }, fmt(v, unit));
    }));
    el.innerHTML = `<svg class="ui-chart" width="${w}" height="${h}" viewBox="0 0 ${w} ${h}" role="img">${s}</svg>`;
  }

  function donut(el) {
    const d = +el.dataset.size || 140, th = +el.dataset.thick || 16;
    const parts = JSON.parse(el.dataset.parts), total = parts.reduce((a, p) => a + p.v, 0);
    const r = (d - th) / 2, c = 2 * Math.PI * r;
    let off = 0, s = ns("circle", { cx: d / 2, cy: d / 2, r, fill: "none", stroke: "var(--a-bg-inset)", "stroke-width": th });
    parts.forEach((p) => {
      const len = (p.v / total) * c;
      s += ns("circle", { cx: d / 2, cy: d / 2, r, fill: "none", stroke: `var(--a-chart-${p.c})`, "stroke-width": th, "stroke-dasharray": `${Math.max(0, len - 2).toFixed(2)} ${c.toFixed(2)}`, "stroke-dashoffset": (-off).toFixed(2), transform: `rotate(-90 ${d / 2} ${d / 2})` });
      off += len;
    });
    if (el.dataset.center) s += ns("text", { class: "val", x: d / 2, y: d / 2 + 2, "text-anchor": "middle", style: "font-size:18px" }, el.dataset.center);
    if (el.dataset.sub) s += ns("text", { class: "axis", x: d / 2, y: d / 2 + 18, "text-anchor": "middle" }, el.dataset.sub);
    el.innerHTML = `<svg class="ui-chart ui-ring" width="${d}" height="${d}" viewBox="0 0 ${d} ${d}">${s}</svg>`;
  }

  function spark(el) {
    const w = +el.dataset.w || 96, h = +el.dataset.h || 28, v = JSON.parse(el.dataset.v), c = el.dataset.c || "1";
    const max = Math.max(...v), min = Math.min(...v), rg = max - min || 1;
    const pts = v.map((x, i) => `${((w - 4) * i) / (v.length - 1) + 2},${(h - 3 - ((h - 6) * (x - min)) / rg).toFixed(1)}`);
    const last = pts[pts.length - 1].split(",");
    el.innerHTML = `<svg class="ui-chart" width="${w}" height="${h}"><polyline points="${pts.join(" ")}" fill="none" stroke="var(--a-chart-${c})" stroke-width="1.6" stroke-linejoin="round" stroke-linecap="round"/><circle cx="${last[0]}" cy="${last[1]}" r="2.2" fill="var(--a-chart-${c})"/></svg>`;
  }

  // 运行时长柱(自动化历史)
  function bars(el) {
    const v = JSON.parse(el.dataset.v), st = JSON.parse(el.dataset.st || "[]"), w = +el.dataset.w || 120, h = +el.dataset.h || 28;
    const max = Math.max(...v), bw = w / v.length;
    let s = "";
    v.forEach((x, i) => {
      const bh = Math.max(3, ((h - 2) * x) / max);
      const col = st[i] === "e" ? "var(--a-error)" : st[i] === "w" ? "var(--a-warning)" : "var(--a-chart-5)";
      s += ns("rect", { x: (i * bw + 1).toFixed(1), y: (h - bh).toFixed(1), width: (bw - 2).toFixed(1), height: bh.toFixed(1), rx: 1.5, fill: col });
    });
    el.innerHTML = `<svg class="ui-chart" width="${w}" height="${h}">${s}</svg>`;
  }

  // 音频波形
  function wave(el) {
    const w = +el.dataset.w || 360, h = +el.dataset.h || 48, n = +el.dataset.n || 72, at = +el.dataset.at || 0.4;
    let s = "", seed = 7;
    const rnd = () => ((seed = (seed * 9301 + 49297) % 233280) / 233280);
    const bw = w / n;
    for (let i = 0; i < n; i++) {
      const amp = 0.25 + 0.75 * Math.abs(Math.sin(i * 0.37) * 0.6 + rnd() * 0.5);
      const bh = Math.max(3, Math.min(h, h * amp));
      s += ns("rect", { x: (i * bw + 0.75).toFixed(1), y: ((h - bh) / 2).toFixed(1), width: (bw - 1.5).toFixed(1), height: bh.toFixed(1), rx: 1, fill: i / n < at ? "var(--a-text)" : "var(--a-border-strong)" });
    }
    el.innerHTML = `<svg class="ui-chart" width="${w}" height="${h}">${s}</svg>`;
  }

  function charts(root) {
    const map = { area, bar, donut, spark, bars, wave };
    root.querySelectorAll("[data-chart]").forEach((el) => map[el.dataset.chart] && map[el.dataset.chart](el));
  }

  // ── 演示交互 ──
  function wire(root) {
    root.addEventListener("click", (e) => {
      const t = e.target.closest("[role=switch]");
      if (t && t.getAttribute("aria-disabled") !== "true") { t.setAttribute("aria-checked", t.getAttribute("aria-checked") === "true" ? "false" : "true"); flashSaved(t); }
      const cb = e.target.closest(".ui-check[role=checkbox]");
      if (cb && cb.getAttribute("aria-disabled") !== "true") cb.setAttribute("aria-checked", cb.getAttribute("aria-checked") === "true" ? "false" : "true");
      const seg = e.target.closest(".ui-seg-item");
      if (seg) { seg.parentElement.querySelectorAll(".ui-seg-item").forEach((x) => x.setAttribute("aria-checked", x === seg ? "true" : "false")); }
      const rd = e.target.closest("[role=radio]");
      if (rd && rd.closest("[role=radiogroup]")) rd.closest("[role=radiogroup]").querySelectorAll("[role=radio]").forEach((x) => x.setAttribute("aria-checked", x === rd ? "true" : "false"));
      const tab = e.target.closest("[role=tab]");
      if (tab && !e.target.closest(".x")) {
        const list = tab.closest("[role=tablist]");
        list.querySelectorAll("[role=tab]").forEach((x) => x.setAttribute("aria-selected", x === tab ? "true" : "false"));
        const g = list.dataset.panels;
        if (g) document.querySelectorAll(`[data-panel-of="${g}"]`).forEach((p) => (p.hidden = p.dataset.panel !== tab.dataset.panel));
      }
      const stp = e.target.closest("[data-toggle]");
      if (stp) { const tg = document.getElementById(stp.dataset.toggle); if (tg) { tg.hidden = !tg.hidden; stp.setAttribute("aria-expanded", String(!tg.hidden)); } }
      const th = e.target.closest("th.sort");
      if (th) sortTable(th);
      const sc = e.target.closest(".ui-shortcut[data-rec]");
      if (sc) startRecord(sc);
      const pv = e.target.closest("[data-pv]");
      if (pv) switchPreview(pv);
    });
  }

  function flashSaved(sw) {
    const row = sw.closest(".sr-row");
    if (!row) return;
    let tag = row.querySelector(".save");
    if (!tag) return;
    tag.className = "save ok";
    tag.innerHTML = '<svg class="ic s12"><use href="#i-check"/></svg>已保存';
    tag.style.opacity = 1;
    clearTimeout(tag._t);
    tag._t = setTimeout(() => (tag.style.opacity = 0), 1400);
  }

  function sortTable(th) {
    const table = th.closest("table"), idx = [...th.parentElement.children].indexOf(th);
    const dir = th.classList.contains("is-sorted") && th.dataset.dir === "desc" ? "asc" : "desc";
    table.querySelectorAll("th").forEach((x) => { x.classList.remove("is-sorted"); delete x.dataset.dir; });
    th.classList.add("is-sorted"); th.dataset.dir = dir;
    const tb = table.tBodies[0];
    const rows = [...tb.rows].sort((a, b) => {
      const va = a.cells[idx].dataset.v ?? a.cells[idx].textContent, vb = b.cells[idx].dataset.v ?? b.cells[idx].textContent;
      const na = parseFloat(va), nb = parseFloat(vb);
      const r = !isNaN(na) && !isNaN(nb) ? na - nb : String(va).localeCompare(String(vb), "zh");
      return dir === "asc" ? r : -r;
    });
    rows.forEach((r) => tb.appendChild(r));
    const si = th.querySelector(".si");
    if (si) si.innerHTML = `<svg class="ic s12"><use href="#i-${dir === "asc" ? "chevron-up" : "chevron-down"}"/></svg>`;
  }

  function startRecord(el) {
    if (el.classList.contains("is-recording")) return;
    const prev = el.innerHTML;
    el.classList.add("is-recording");
    el.innerHTML = '<span class="rec"><i class="rec-dot"></i>按下新的组合键</span><span class="reset"><span class="ui-kbd">esc</span></span>';
    const map = { Meta: "⌘", Control: "⌃", Alt: "⌥", Shift: "⇧" };
    const onKey = (ev) => {
      ev.preventDefault();
      if (ev.key === "Escape") return done(prev);
      if (map[ev.key]) return;
      const keys = [];
      if (ev.metaKey) keys.push("⌘"); if (ev.ctrlKey) keys.push("⌃"); if (ev.altKey) keys.push("⌥"); if (ev.shiftKey) keys.push("⇧");
      keys.push(ev.key.length === 1 ? ev.key.toUpperCase() : ev.key);
      done(`<span class="ui-kbds">${keys.map((k) => `<span class="ui-kbd">${k}</span>`).join("")}</span><span class="reset"><svg class="ic s14"><use href="#i-undo"/></svg></span>`);
    };
    const done = (html) => { el.classList.remove("is-recording"); el.innerHTML = html; window.removeEventListener("keydown", onKey, true); };
    window.addEventListener("keydown", onKey, true);
  }

  function switchPreview(btn) {
    const host = btn.closest("[data-pv-host]");
    if (!host) return;
    const k = btn.dataset.pv;
    host.querySelectorAll("[data-pv]").forEach((b) => b.setAttribute("aria-checked", b === btn ? "true" : "false"));
    host.querySelectorAll("[data-pv-pane]").forEach((p) => (p.hidden = p.dataset.pvPane !== k));
    const lbl = host.querySelector("[data-pv-title]");
    if (lbl && btn.dataset.title) lbl.innerHTML = btn.dataset.title;
    // 右栏页签跟随:「文件」等固定页签与唯一的预览页签
    const tab = btn.dataset.tab || "preview";
    host.querySelectorAll("[data-rtab]").forEach((t) => t.setAttribute("aria-selected", t.dataset.rtab === tab ? "true" : "false"));
  }

  // ── 主题 / 尺寸切换(画框外工具条) ──
  window.UI = {
    theme(t) {
      document.documentElement.dataset.theme = t;
      document.querySelectorAll("[data-set-theme]").forEach((b) => b.setAttribute("aria-checked", b.dataset.setTheme === t ? "true" : "false"));
      try { localStorage.setItem("cp-theme", t); } catch (_) {}
    },
    size(s) {
      document.body.classList.toggle("is-1280", s === "1280");
      document.querySelectorAll("[data-set-size]").forEach((b) => b.setAttribute("aria-checked", b.dataset.setSize === s ? "true" : "false"));
    },
  };

  document.addEventListener("DOMContentLoaded", () => {
    document.body.insertAdjacentHTML("afterbegin", sprite());
    hydrateIcons(document);
    charts(document);
    wire(document);
    const q = new URLSearchParams(location.search);
    let saved = null;
    try { saved = localStorage.getItem("cp-theme"); } catch (_) {}
    UI.theme(q.get("theme") || saved || "light");
    UI.size(q.get("size") || "1440");
    document.querySelectorAll("[data-set-theme]").forEach((b) => b.addEventListener("click", () => UI.theme(b.dataset.setTheme)));
    document.querySelectorAll("[data-set-size]").forEach((b) => b.addEventListener("click", () => UI.size(b.dataset.setSize)));
    document.documentElement.dataset.ready = "1";
  });
})();
