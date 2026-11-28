// Code Puppy, application-authored, 2026-11-28. Start a new Word or PPT file from the bundled Chinese template.
// Shared by the docx and pptx skills; registered in ../document-skills.lock.json applicationFiles.
//
//   const { templateBasis } = require(path.join(environment.skills, "scripts", "template.cjs"));
//
// Word (docx 9.16.0): the template's styles, theme, page and source properties become the document's base.
//   const basis = await templateBasis("docx", environment);
//   const doc = new docx.Document({ ...basis.document, sections: [{ properties: { page: basis.section.page }, children }] });
//
// Excel: open basis.template.path with openpyxl; the basis only names the template.
//
// The basis only helps a new file start from the template. The render receipt's template source comes from the renderer
// comparing the finished file with the template, not from anything this script writes.
const fs = require("node:fs");
const path = require("node:path");
const { createHash } = require("node:crypto");
const { loadJSZip } = require("../pptx/scripts/apply_theme.cjs");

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

/** Reads the manifest and template and writes nothing. Throws naming the problem: no such kind, digest or version mismatch, a missing part. */
async function templateBasis(kind, environment) {
	const { template, zip, properties } = await bundledTemplate(kind, environment);
	if (kind === "docx") return docxBasis(template, zip, properties);
	return { kind, template };
}

module.exports = { templateBasis };
