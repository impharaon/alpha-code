// Code Puppy, application-authored, 2026-11-28. Start a new Word or PPT file from the bundled Chinese template.
// Shared by the docx and pptx skills; registered in ../document-skills.lock.json applicationFiles.
//
//   const { templateBasis } = require(path.join(environment.skills, "scripts", "template.cjs"));
//
// Word (docx 9.16.0): the template's styles, theme, page and source properties become the document's base.
//   const basis = await templateBasis("docx", environment);
//   const doc = new docx.Document({ ...basis.document, sections: [{ properties: { page: basis.section.page }, children }] });
//
// PPT (PptxGenJS 4.0.1): build on the template's layouts, then applyTemplate transplants the template's master, layouts and
// theme and binds every slide to its template layout.
//   const basis = await templateBasis("pptx", environment);
//   pres.defineLayout(basis.layout); pres.layout = basis.layout.name;
//   for (const master of basis.slideMasters) pres.defineSlideMaster(master);   // as given: no added background or shapes
//   const slide = pres.addSlide({ masterName: "Title and Content" });          // a name from basis.layouts
//   slide.addText("…", { placeholder: "title" });                              // a placeholder name of that layout
//   await pres.writeFile({ fileName: deck });
//   await applyTemplate(deck, basis, environment);                             // instead of applyTheme
// Charts, tables and images are placed by coordinates as usual; take hex colors from basis.theme.colors.
// defineSlideMaster changes the objects it is given, so call templateBasis again for another deck.
//
// Excel: open basis.template.path with openpyxl; the basis only names the template.
//
// The basis only helps a new file start from the template. The render receipt's template source comes from the renderer
// comparing the finished file with the template, not from anything this script writes.
const fs = require("node:fs");
const path = require("node:path");
const { createHash } = require("node:crypto");
const { loadJSZip, checkDeck, publishDeck } = require("../pptx/scripts/apply_theme.cjs");

const KINDS = ["docx", "xlsx", "pptx"];
// Theme color slots in clrScheme order, and the docx IThemeColorsOptions key for each.
const DOCX_COLORS = { dk1: "dark1", lt1: "light1", dk2: "dark2", lt2: "light2", accent1: "accent1", accent2: "accent2", accent3: "accent3", accent4: "accent4", accent5: "accent5", accent6: "accent6", hlink: "hyperlink", folHlink: "followedHyperlink" };

const decode = (value) => value.replace(/&(lt|gt|quot|apos|amp|#x[0-9A-Fa-f]+|#[0-9]+);/g, (_, name) =>
	name === "lt" ? "<" : name === "gt" ? ">" : name === "quot" ? '"' : name === "apos" ? "'" : name === "amp" ? "&" :
	String.fromCodePoint(name[1] === "x" ? parseInt(name.slice(2), 16) : parseInt(name.slice(1), 10)));
// Attributes of the first element `tag` in `xml` (qualified names as written, values decoded).
function attributes(xml, tag) {
	const element = xml.match(new RegExp(`<${tag}(?=[\\s/>])([^>]*?)/?>`));
	if (!element) return undefined;
	return Object.fromEntries([...element[1].matchAll(/([\w:.-]+)\s*=\s*"([^"]*)"/g)].map((m) => [m[1], decode(m[2])]));
}
function block(xml, tag) {
	const found = xml.match(new RegExp(`<${tag}(?=[\\s>])[\\s\\S]*?</${tag}>`));
	return found ? found[0] : undefined;
}

async function part(zip, name, label) {
	const file = zip.file(name);
	if (!file) throw new Error(`${label} has no ${name}.`);
	return file.async("string");
}

// Six hex digits of a clrScheme slot: srgbClr@val, or sysClr@lastClr.
function slotColor(scheme, slot, label) {
	const xml = block(scheme, `a:${slot}`);
	const value = xml && ((attributes(xml, "a:srgbClr") || {}).val || (attributes(xml, "a:sysClr") || {}).lastClr);
	if (!value || !/^[0-9A-Fa-f]{6}$/.test(value)) throw new Error(`${label} theme color ${slot} is not a six-digit color.`);
	return value.toUpperCase();
}
function themeColors(theme, label) {
	const scheme = block(theme, "a:clrScheme");
	if (!scheme) throw new Error(`${label} theme has no color scheme.`);
	return Object.fromEntries(Object.keys(DOCX_COLORS).map((slot) => [slot, slotColor(scheme, slot, label)]));
}
// One fontScheme group: a:latin/a:ea/a:cs and every a:font@script.
function themeFont(theme, group, label) {
	const xml = block(theme, `a:${group}`);
	if (!xml) throw new Error(`${label} theme has no ${group}.`);
	const face = (tag) => (attributes(xml, tag) || {}).typeface ?? "";
	const scripts = Object.fromEntries([...xml.matchAll(/<a:font\b([^>]*?)\/>/g)].map((m) => {
		const attrs = Object.fromEntries([...m[1].matchAll(/([\w:.-]+)\s*=\s*"([^"]*)"/g)].map((a) => [a[1], decode(a[2])]));
		return [attrs.script, attrs.typeface];
	}));
	return { latin: face("a:latin"), eastAsia: face("a:ea"), complexScript: face("a:cs"), scripts };
}

function customProperties(xml) {
	return [...xml.matchAll(/<property\b([^>]*)>([\s\S]*?)<\/property>/g)].map((m) => ({
		name: decode((m[1].match(/\bname="([^"]*)"/) || [])[1] || ""),
		value: decode((m[2].match(/<vt:lpwstr>([\s\S]*?)<\/vt:lpwstr>/) || [])[1] || ""),
	}));
}

// The manifest entry's bytes, digest and version, and the template's own source properties.
async function bundledTemplate(kind, environment) {
	if (!KINDS.includes(kind)) throw new Error(`kind ${JSON.stringify(kind)} has no bundled template; use one of ${KINDS.join(" ")}.`);
	if (!environment || !environment.templates || !environment.nodeModules) throw new Error("pass the environment from codepuppy_document action environment (templates and nodeModules).");
	const root = path.dirname(environment.templates);
	const manifest = JSON.parse(fs.readFileSync(path.join(root, "assets.json"), "utf8"));
	const entry = manifest.templates && manifest.templates[kind];
	if (!entry) throw new Error(`assets.json has no ${kind} template.`);
	const file = path.join(root, entry.path);
	const bytes = fs.readFileSync(file);
	const sha256 = createHash("sha256").update(bytes).digest("hex");
	if (sha256 !== entry.sha256) throw new Error(`${entry.path} does not match its assets.json digest.`);
	const zip = await loadJSZip(environment.nodeModules).loadAsync(bytes);
	const properties = customProperties(await part(zip, "docProps/custom.xml", entry.path))
		.filter((p) => p.name === "CodePuppyTemplateSource" || p.name === "CodePuppyTemplateVersion");
	const id = (properties.find((p) => p.name === "CodePuppyTemplateSource") || {}).value;
	const version = (properties.find((p) => p.name === "CodePuppyTemplateVersion") || {}).value;
	if (!id || properties.length !== 2) throw new Error(`${entry.path} does not carry its source properties.`);
	if (version !== entry.version) throw new Error(`${entry.path} is version ${version}, but assets.json lists ${entry.version}.`);
	return { template: { kind, id, version, path: file, sha256 }, zip, properties };
}

async function docxBasis(template, zip, properties) {
	const label = path.basename(template.path);
	const theme = await part(zip, "word/theme/theme1.xml", label);
	const colors = themeColors(theme, label);
	// The first sectPr in document order is the first section's.
	const section = block(await part(zip, "word/document.xml", label), "w:sectPr");
	const size = section && attributes(section, "w:pgSz");
	const margin = section && attributes(section, "w:pgMar");
	const twip = (value, name) => {
		if (!/^-?\d+$/.test(String(value))) throw new Error(`${label} first section has no ${name}.`);
		return Number(value);
	};
	if (!size || !margin) throw new Error(`${label} first section has no page size or margins.`);
	return {
		kind: "docx",
		template,
		document: {
			externalStyles: await part(zip, "word/styles.xml", label),
			theme: {
				name: (attributes(theme, "a:theme") || {}).name || "",
				colors: Object.fromEntries(Object.entries(DOCX_COLORS).map(([slot, key]) => [key, colors[slot]])),
				fonts: { headings: themeFont(theme, "majorFont", label), body: themeFont(theme, "minorFont", label) },
			},
			customProperties: properties.map(({ name, value }) => ({ name, value })),
		},
		section: {
			page: {
				size: { width: twip(size["w:w"], "w:pgSz w:w"), height: twip(size["w:h"], "w:pgSz w:h") },
				margin: Object.fromEntries(["top", "right", "bottom", "left", "header", "footer"].map((key) => [key, twip(margin[`w:${key}`], `w:pgMar w:${key}`)])),
			},
		},
	};
}

const EMU = 914400;
const posix = path.posix;
// Relationships of one package part: [{ id, type, target (part name or external URL), external }].
async function relationships(zip, partName) {
	const rels = posix.join(posix.dirname(partName), "_rels", posix.basename(partName) + ".rels");
	const file = zip.file(rels);
	if (!file) return [];
	return [...(await file.async("string")).matchAll(/<Relationship\b([^>]*?)\/?>/g)].map((m) => {
		const attrs = Object.fromEntries([...m[1].matchAll(/([\w:.-]+)\s*=\s*"([^"]*)"/g)].map((a) => [a[1], decode(a[2])]));
		const external = attrs.TargetMode === "External";
		const target = external ? attrs.Target : attrs.Target.startsWith("/") ? attrs.Target.slice(1) : posix.normalize(posix.join(posix.dirname(partName), attrs.Target));
		return { id: attrs.Id, type: attrs.Type, target, external };
	});
}
const relatedOf = (rels, kind) => rels.filter((rel) => !rel.external && rel.type.endsWith("/" + kind));
const shapes = (xml) => [...xml.matchAll(/<p:sp(?:\s[^>]*)?>[\s\S]*?<\/p:sp>/g)].map((m) => m[0]);
const placeholderOf = (shape) => { const m = shape.match(/<p:ph\b[^>]*?\/>|<p:ph\b[^>]*>[\s\S]*?<\/p:ph>/); return m ? m[0] : undefined; };
const placeholderType = (ph) => (attributes(ph, "p:ph") || {}).type || "obj";
const TEXT_TYPES = { title: "title", ctrTitle: "title", body: "body", subTitle: "body", obj: "body" };
function geometry(shape) {
	const xfrm = block(shape, "a:xfrm");
	const off = xfrm && attributes(xfrm, "a:off");
	const ext = xfrm && attributes(xfrm, "a:ext");
	return off && ext ? { x: Number(off.x) / EMU, y: Number(off.y) / EMU, w: Number(ext.cx) / EMU, h: Number(ext.cy) / EMU } : undefined;
}

// The template's text placeholders of one layout, in document order; geometry from the layout, else the master's same kind.
function textPlaceholders(layout, master, label) {
	const inherited = (kind) => {
		const shape = shapes(master).find((candidate) => { const ph = placeholderOf(candidate); return ph && placeholderType(ph) === kind; });
		return shape && geometry(shape);
	};
	const counts = {};
	return shapes(layout).flatMap((shape) => {
		const ph = placeholderOf(shape);
		const type = ph && TEXT_TYPES[placeholderType(ph)];
		if (!type) return [];
		const place = geometry(shape) || inherited(type);
		if (!place) throw new Error(`${label} has a ${type} placeholder without a position on its layout or master.`);
		counts[type] = (counts[type] || 0) + 1;
		return [{ name: counts[type] === 1 ? type : type + counts[type], type, ph, ...place }];
	});
}

// The template's one master, its theme and its layouts in sldLayoutIdLst order, with their part names.
async function templateMaster(zip, label) {
	const presentation = await part(zip, "ppt/presentation.xml", label);
	const ids = [...(block(presentation, "p:sldMasterIdLst") || "").matchAll(/<p:sldMasterId\b[^>]*\br:id="([^"]*)"/g)].map((m) => m[1]);
	if (ids.length !== 1) throw new Error(`${label} must have exactly one slide master; it has ${ids.length}.`);
	const masterPath = ((await relationships(zip, "ppt/presentation.xml")).find((rel) => rel.id === ids[0]) || {}).target;
	const master = await part(zip, masterPath, label);
	const rels = await relationships(zip, masterPath);
	const themePath = (relatedOf(rels, "theme")[0] || {}).target;
	const theme = await part(zip, themePath, label);
	const layouts = [];
	for (const id of [...(block(master, "p:sldLayoutIdLst") || "").matchAll(/<p:sldLayoutId\b[^>]*\br:id="([^"]*)"/g)].map((m) => m[1])) {
		const layoutPath = (rels.find((rel) => rel.id === id) || {}).target;
		const xml = await part(zip, layoutPath, label);
		const name = decode((xml.match(/<p:cSld\b[^>]*\bname="([^"]*)"/) || [])[1] || "");
		if (!name || layouts.some((layout) => layout.name === name)) throw new Error(`${label} layout names must be present and unique; ${JSON.stringify(name)} is not.`);
		layouts.push({ name, path: layoutPath, xml, placeholders: textPlaceholders(xml, master, `${label} layout ${JSON.stringify(name)}`) });
	}
	return { presentation, masterPath, master, themePath, theme, layouts };
}

async function pptxBasis(template, zip) {
	const label = path.basename(template.path);
	const { presentation, theme, layouts } = await templateMaster(zip, label);
	const size = attributes(presentation, "p:sldSz");
	if (!size) throw new Error(`${label} has no slide size.`);
	const placeholders = (layout) => layout.placeholders.map(({ name, type, ph, x, y, w, h }) => ({ name, type, ph, x, y, w, h }));
	return {
		kind: "pptx",
		template,
		layout: { name: "CODEPUPPY_TEMPLATE", width: Number(size.cx) / EMU, height: Number(size.cy) / EMU },
		theme: { headFontFace: themeFont(theme, "majorFont", label).latin, bodyFontFace: themeFont(theme, "minorFont", label).latin, colors: themeColors(theme, label) },
		layouts: layouts.map((layout) => ({ name: layout.name, placeholders: placeholders(layout) })),
		slideMasters: layouts.map((layout) => ({
			title: layout.name,
			objects: layout.placeholders.map(({ name, type, x, y, w, h }) => ({ placeholder: { options: { name, type, x, y, w, h } } })),
		})),
	};
}

/** Reads the manifest and template and writes nothing. Throws naming the problem: no such kind, digest or version mismatch, a missing part. */
async function templateBasis(kind, environment) {
	const { template, zip, properties } = await bundledTemplate(kind, environment);
	if (kind === "docx") return docxBasis(template, zip, properties);
	if (kind === "pptx") return pptxBasis(template, zip);
	return { kind, template };
}

const CONTENT_TYPES = "[Content_Types].xml";
const overrideOf = (types, name) => (types.match(new RegExp(`<Override\\b[^>]*\\bPartName="/${name.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}"[^>]*/>`)) || [])[0];

/**
 * For a deck PptxGenJS just wrote from basis.slideMasters: transplant the template's master, all its layouts with their
 * relationships and media, and its theme; bind every slide to the same-named template layout and its placeholders; write
 * the template's source properties; publish atomically to outPath (default deckPath). Throws, leaving the deck unchanged,
 * on applyTheme's color/dash checks, a slide layout that is not in basis.layouts, or a placeholder with no counterpart.
 */
async function applyTemplate(deckPath, basis, environment, outPath = deckPath) {
	if (!basis || basis.kind !== "pptx") throw new Error("applyTemplate takes the basis from templateBasis(\"pptx\", environment). Nothing was changed.");
	const JSZip = loadJSZip(environment.nodeModules);
	const bytes = fs.readFileSync(basis.template.path);
	if (createHash("sha256").update(bytes).digest("hex") !== basis.template.sha256) throw new Error(`${basis.template.path} changed after templateBasis read it. Nothing was changed.`);
	const template = await JSZip.loadAsync(bytes);
	const deck = await JSZip.loadAsync(fs.readFileSync(deckPath));
	const label = path.basename(deckPath);
	const source = await templateMaster(template, path.basename(basis.template.path));
	// 1. The same whole-deck checks and mends as applyTheme.
	await checkDeck(deck);

	// The deck's slides, and the layout name and placeholders each one uses, read before its layouts are replaced.
	const masters = relatedOf(await relationships(deck, "ppt/presentation.xml"), "slideMaster");
	if (masters.length !== 1) throw new Error(`${label} has ${masters.length} slide masters; applyTemplate is for a deck PptxGenJS wrote. Nothing was changed.`);
	const slides = [];
	for (const rel of relatedOf(await relationships(deck, "ppt/presentation.xml"), "slide")) {
		const layoutRel = relatedOf(await relationships(deck, rel.target), "slideLayout")[0];
		const layoutXml = layoutRel && deck.file(layoutRel.target) ? await deck.file(layoutRel.target).async("string") : "";
		const name = decode((layoutXml.match(/<p:cSld\b[^>]*\bname="([^"]*)"/) || [])[1] || "");
		const layout = source.layouts.find((candidate) => candidate.name === name);
		if (!layout || !basis.layouts.some((candidate) => candidate.name === name))
			throw new Error(`${rel.target} uses the layout ${JSON.stringify(name)}, which is not a template layout. Define the layouts with basis.slideMasters and use their names in addSlide({ masterName }). Nothing was changed.`);
		slides.push({ path: rel.target, layout });
	}

	// 2. Replace PptxGenJS's master, layouts and theme with the template's, byte for byte, with what they reference.
	const removed = new Set([masters[0].target, ...relatedOf(await relationships(deck, masters[0].target), "theme").map((rel) => rel.target)]);
	for (const name of Object.keys(deck.files)) if (name.startsWith("ppt/slideLayouts/") && !name.includes("/_rels/")) removed.add(name);
	const relsOf = (name) => posix.join(posix.dirname(name), "_rels", posix.basename(name) + ".rels");
	const copied = new Set();
	for (const queue = [source.masterPath]; queue.length; ) {
		const name = queue.shift();
		if (copied.has(name)) continue;
		copied.add(name);
		for (const rel of await relationships(template, name)) if (!rel.external && !copied.has(rel.target)) queue.push(rel.target);
	}
	for (const name of removed) { deck.remove(name); deck.remove(relsOf(name)); }
	for (const name of copied) {
		if (deck.file(name)) throw new Error(`${label} already has ${name}, which the template also uses. Nothing was changed.`);
		if (!template.file(name)) throw new Error(`${basis.template.path} lacks ${name}. Nothing was changed.`);
		deck.file(name, await template.file(name).async("uint8array"));
		if (template.file(relsOf(name))) deck.file(relsOf(name), await template.file(relsOf(name)).async("uint8array"));
	}
	let types = await deck.file(CONTENT_TYPES).async("string");
	const templateTypes = await template.file(CONTENT_TYPES).async("string");
	for (const name of removed) { const entry = overrideOf(types, name); if (entry) types = types.replace(entry, ""); }
	for (const name of copied) {
		const entry = overrideOf(templateTypes, name);
		if (entry && !overrideOf(types, name)) types = types.replace("</Types>", entry + "</Types>");
		const extension = posix.extname(name).slice(1);
		const fallback = !entry && (templateTypes.match(new RegExp(`<Default\\b[^>]*\\bExtension="${extension}"[^>]*/>`, "i")) || [])[0];
		if (fallback && !new RegExp(`<Default\\b[^>]*\\bExtension="${extension}"`, "i").test(types)) types = types.replace("</Types>", fallback + "</Types>");
	}
	const presentationRels = "ppt/_rels/presentation.xml.rels";
	const masterTarget = posix.relative("ppt", source.masterPath);
	deck.file(presentationRels, (await deck.file(presentationRels).async("string")).replace(/(<Relationship\b[^>]*?\bType="[^"]*\/slideMaster"[^>]*?\bTarget=")[^"]*"/, (_, head) => `${head}${masterTarget}"`));

	// 3–4. Point every slide at its template layout, and replace PptxGenJS's placeholders with that layout's own.
	for (const slide of slides) {
		const rels = relsOf(slide.path);
		const target = posix.relative(posix.dirname(slide.path), slide.layout.path);
		deck.file(rels, (await deck.file(rels).async("string")).replace(/(<Relationship\b[^>]*?\bType="[^"]*\/slideLayout"[^>]*?\bTarget=")[^"]*"/, (_, head) => `${head}${target}"`));
		const layoutPhs = shapes(slide.layout.xml).map(placeholderOf).filter(Boolean);
		const xml = (await deck.file(slide.path).async("string")).replace(/<p:ph\b[^>]*?\/>|<p:ph\b[^>]*>[\s\S]*?<\/p:ph>/g, (ph) => {
			const idx = Number((attributes(ph, "p:ph") || {}).idx);
			if (idx >= 100 && idx < 4294967295) {
				const placeholder = slide.layout.placeholders[idx - 100];
				if (!placeholder) throw new Error(`${slide.path} has placeholder ${idx - 100 + 1} of the layout ${JSON.stringify(slide.layout.name)}, which has ${slide.layout.placeholders.length} text placeholders. Nothing was changed.`);
				return placeholder.ph;
			}
			const type = placeholderType(ph);
			const same = ["sldNum", "dt", "ftr"].includes(type) && layoutPhs.find((candidate) => placeholderType(candidate) === type);
			if (!same) throw new Error(`${slide.path} has a ${type} placeholder the layout ${JSON.stringify(slide.layout.name)} does not have. Nothing was changed.`);
			return same;
		});
		deck.file(slide.path, xml);
	}

	// 5. The template's own source properties.
	deck.file("docProps/custom.xml", await template.file("docProps/custom.xml").async("uint8array"));
	if (!overrideOf(types, "docProps/custom.xml")) types = types.replace("</Types>", '<Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/></Types>');
	deck.file(CONTENT_TYPES, types);
	const root = await deck.file("_rels/.rels").async("string");
	if (!/\/relationships\/custom-properties"/.test(root))
		deck.file("_rels/.rels", root.replace("</Relationships>", '<Relationship Id="CodePuppyTemplate" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties" Target="docProps/custom.xml"/></Relationships>'));

	// 6. Atomic publication.
	await publishDeck(deck, outPath);
}

module.exports = { templateBasis, applyTemplate };
