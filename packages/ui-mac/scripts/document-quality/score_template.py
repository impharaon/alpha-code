"""score_template.py <deliverable.docx|pptx> <candidate template> : AC-12 (plan 切片八「AC-04/05/06/12 实测」), an independent look
at whether the deliverable carries the candidate template's styling. The product's own verdict is the render receipt's `template`
(design §4.2 r6); this script reads the containers directly so the evidence does not rest on that verdict alone.

  docx  theme  the twelve theme colours and the major/minor latin+ea fonts equal the candidate's
        styles every candidate style that defines Normal, Title or Heading1-3 is present and canonically equal
        page   the first section's page size and margins equal the candidate's first section's
  pptx  theme  as above, for the theme of every slide master
        master every deliverable slide master equals one of the candidate's (canonical XML, layout id list and relationship ids removed)
        layout every slide uses a layout whose name is one of the candidate's layouts
Also reports the CodePuppyTemplateSource custom property (a statement only). Prints JSON with each item and `match`."""
import json, re, sys, zipfile
from xml.etree import ElementTree

A = "http://schemas.openxmlformats.org/drawingml/2006/main"
W = "http://schemas.openxmlformats.org/wordprocessingml/2006/main"
P = "http://schemas.openxmlformats.org/presentationml/2006/main"
R = "http://schemas.openxmlformats.org/officeDocument/2006/relationships"


def canonical(element):
    return ElementTree.canonicalize(ElementTree.tostring(element), strip_text=True, rewrite_prefixes=True)


def theme_facts(xml):
    root = ElementTree.fromstring(xml)
    colours = []
    for slot in root.find(f".//{{{A}}}clrScheme"):
        value = slot[0]
        colours.append(value.get("lastClr") or value.get("val"))
    fonts = {f"{group}.{script}": (root.find(f".//{{{A}}}{group}/{{{A}}}{script}").get("typeface")) for group in ("majorFont", "minorFont") for script in ("latin", "ea")}
    return {"colours": colours, "fonts": fonts}


def custom_source(archive):
    if "docProps/custom.xml" not in archive.namelist():
        return None
    match = re.search(rb'name="CodePuppyTemplateSource"[^>]*>\s*<vt:lpwstr[^>]*>([^<]*)<', archive.read("docProps/custom.xml"))
    return match.group(1).decode() if match else None


def docx(deliverable, candidate):
    out = {}
    out["theme"] = theme_facts(deliverable.read("word/theme/theme1.xml")) == theme_facts(candidate.read("word/theme/theme1.xml"))
    def styles(archive):
        root = ElementTree.fromstring(archive.read("word/styles.xml"))
        return {style.get(f"{{{W}}}styleId"): canonical(style) for style in root.findall(f"{{{W}}}style")}
    mine, theirs = styles(deliverable), styles(candidate)
    keys = [key for key in ("Normal", "Title", "Heading1", "Heading2", "Heading3") if key in theirs]
    out["styles"] = {key: mine.get(key) == theirs[key] for key in keys}
    def page(archive):
        root = ElementTree.fromstring(archive.read("word/document.xml"))
        section = root.find(f".//{{{W}}}sectPr")
        size, margin = section.find(f"{{{W}}}pgSz"), section.find(f"{{{W}}}pgMar")
        return {"size": sorted((size.get(f"{{{W}}}w"), size.get(f"{{{W}}}h"))), "margin": {k: margin.get(f"{{{W}}}{k}") for k in ("top", "right", "bottom", "left", "header", "footer")}}
    out["page"] = page(deliverable) == page(candidate)
    out["match"] = out["theme"] and all(out["styles"].values()) and out["page"]
    return out


def masters(archive):
    found = {}
    for name in archive.namelist():
        if re.fullmatch(r"ppt/slideMasters/slideMaster\d+\.xml", name):
            root = ElementTree.fromstring(archive.read(name))
            for node in root.iter():
                for attribute in [key for key in node.attrib if key.startswith(f"{{{R}}}")]:
                    del node.attrib[attribute]
            listing = root.find(f"{{{P}}}sldLayoutIdLst")
            if listing is not None:
                root.remove(listing)
            rels = archive.read(name.replace("slideMasters/", "slideMasters/_rels/") + ".rels").decode()
            theme = re.search(r'Target="\.\./theme/(theme\d+\.xml)"', rels).group(1)
            found[name] = {"xml": canonical(root), "theme": theme_facts(archive.read(f"ppt/theme/{theme}"))}
    return found


def layout_names(archive, only_used=False):
    names = {}
    for name in archive.namelist():
        if re.fullmatch(r"ppt/slideLayouts/slideLayout\d+\.xml", name):
            names[name.split("/")[-1]] = ElementTree.fromstring(archive.read(name)).find(f"{{{P}}}cSld").get("name")
    if not only_used:
        return set(names.values())
    used = []
    for name in sorted(archive.namelist()):
        if re.fullmatch(r"ppt/slides/_rels/slide\d+\.xml\.rels", name):
            target = re.search(r'Target="\.\./slideLayouts/(slideLayout\d+\.xml)"', archive.read(name).decode()).group(1)
            used.append(names[target])
    return used


def pptx(deliverable, candidate):
    mine, theirs = masters(deliverable), masters(candidate)
    out = {"masters": {name: any(entry["xml"] == other["xml"] for other in theirs.values()) for name, entry in mine.items()}}
    out["theme"] = all(any(entry["theme"] == other["theme"] for other in theirs.values()) for entry in mine.values())
    allowed = layout_names(candidate)
    used = layout_names(deliverable, only_used=True)
    out["layouts"] = {"used": used, "allNamedInCandidate": all(name in allowed for name in used)}
    out["match"] = bool(mine) and all(out["masters"].values()) and out["theme"] and out["layouts"]["allNamedInCandidate"]
    return out


if __name__ == "__main__":
    path, candidate_path = sys.argv[1], sys.argv[2]
    with zipfile.ZipFile(path) as deliverable, zipfile.ZipFile(candidate_path) as candidate:
        result = (docx if path.endswith(".docx") else pptx)(deliverable, candidate)
        result["customProperty"] = custom_source(deliverable)
        result["candidate"] = candidate_path
    print(json.dumps(result, ensure_ascii=False, indent=1))
