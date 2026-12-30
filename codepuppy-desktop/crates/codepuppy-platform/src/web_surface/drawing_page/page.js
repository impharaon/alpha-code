// Draws one formula or one diagram of an answer, with the libraries of the released client and their settings
// there (`features/timeline/{math,mermaid}.ts`), or a drawing (SVG) that came as a file, and says how large it is;
// the application takes the picture. This page has no network and no data but the one source it is given, and
// decides nothing: what is wrong with a source it says in the words of the library.
"use strict";
(() => {
  // Nothing moves here, and a page in no window has no frames: what waits for one would wait for ever.
  globalThis.requestAnimationFrame = (then) => setTimeout(() => then(performance.now()), 0);
  globalThis.cancelAnimationFrame = clearTimeout;

  // What a letter reaches over its own edge, in pixels.
  const MARGIN = 4;
  const place = document.querySelector("#place");
  let [number, theme] = [0, ""];

  const script = (name) =>
    new Promise((loaded, failed) => {
      const element = document.createElement("script");
      element.addEventListener("load", loaded);
      element.addEventListener("error", failed);
      element.src = name;
      document.head.append(element);
    });

  const formula = ({ kind, source, size, ink, width }) => {
    place.style.fontSize = `${size}px`;
    place.style.color = ink;
    // A long formula goes on in the next line of its place, and the number of one stands at the edge of it.
    place.style[kind === "line" ? "maxWidth" : "minWidth"] = width ? `${width}px` : "";
    const settings = { displayMode: kind === "apart", throwOnError: true, trust: false, output: "html" };
    place.innerHTML = katex.renderToString(source.trim(), settings);
  };

  /** Has the library at hand, in the colours for a light or a dark window. */
  const prepared = async (dark) => {
    if (!globalThis.mermaid) await script("mermaid.js");
    const wanted = dark ? "dark" : "default";
    if (theme === wanted) return;
    const flowchart = { htmlLabels: false };
    mermaid.initialize({ startOnLoad: false, securityLevel: "strict", htmlLabels: false, flowchart, theme: wanted });
    theme = wanted;
  };

  const diagram = async ({ source }) => {
    const id = `drawing${++number}`;
    try {
      await mermaid.parse(source);
      place.innerHTML = (await mermaid.render(id, source)).svg;
    } finally {
      for (const left of [id, `d${id}`, `i${id}`]) {
        const element = document.getElementById(left);
        if (element && !place.contains(element)) element.remove();
      }
    }
    // It is as wide as it wants to be: whoever shows it makes it fit.
    const svg = place.querySelector("svg");
    const own = Number.parseFloat(svg?.style.maxWidth) || svg?.viewBox.baseVal?.width;
    if (own) Object.assign(svg.style, { width: `${own}px`, maxWidth: "none", height: "auto" });
  };

  // It is an image, as in the released client: nothing in it runs, and it loads nothing.
  const picture = async ({ source }) => {
    const image = new Image();
    image.src = source;
    place.append(image);
    await image.decode();
    // One that is broken is empty, and no reason to give this page up.
    if (!image.naturalWidth) throw new Error("it is empty");
  };

  const fonts = async () => {
    // Asked for its size, the page begins to load the fonts it needs.
    place.getBoundingClientRect();
    for (const face of document.fonts) if (face.status === "loading") await face.loaded;
  };

  /** Where what was drawn lies, and where the letters of its first line stand. */
  const measured = (kind) => {
    const pieces = [...place.querySelectorAll(kind === "line" ? ".base" : ":scope > *")];
    if (pieces.length === 0) return undefined;
    const all = pieces.map((piece) => piece.getBoundingClientRect());
    const edge = (side, of) => of(...all.map((rect) => rect[side]));
    const [left, top, bottom] = [edge("left", Math.min), edge("top", Math.min), edge("bottom", Math.max)];
    let base = bottom;
    if (kind === "line") {
      const mark = document.createElement("span");
      mark.style.display = "inline-block";
      pieces[0].prepend(mark);
      base = mark.getBoundingClientRect().bottom;
      mark.remove();
    }
    return { left, top, width: edge("right", Math.max) - left, ascent: base - top, descent: bottom - base };
  };

  const draws = { line: formula, apart: formula, diagram, picture };

  // Answers with the size, with what is wrong with the source, or with neither when nothing came of it.
  globalThis.draw = async (request) => {
    const { kind, dark } = request;
    place.className = kind;
    place.removeAttribute("style");
    place.replaceChildren();
    if (kind === "diagram") await prepared(dark);
    try {
      await draws[kind](request);
    } catch (error) {
      return JSON.stringify({ refused: String(error?.message ?? error) });
    }
    await fonts();
    const found = measured(kind);
    if (!found) return "{}";
    // The letters stand on a whole pixel, and the picture ends with one.
    const [width, ascent, descent] = [found.width, found.ascent, found.descent].map((side) => Math.ceil(side - 0.01));
    // An image ends at its edge.
    const margin = kind === "picture" ? 0 : MARGIN;
    place.style.left = `${margin - found.left}px`;
    place.style.top = `${margin - found.top + ascent - found.ascent}px`;
    return JSON.stringify({ width, height: ascent + descent, ascent, margin });
  };
})();
