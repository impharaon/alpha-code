"""score_render_source.py <evidence root> <LibreOffice version> : AC-06 (plan 切片八「AC-04/05/06/12 实测」) over one measurement run.

For every run transcript `runs/<run>.messages.json`, the assistant's product self-checks (`codepuppy_document` action check) are tied to
the render receipts the tool returned. Each referenced receipt must show what the assistant saw came from LibreOffice:
  renderer    `libreoffice-pdfium` and a rendererVersion that starts with the pinned LibreOffice version
  pdf         the job's PDF exists, was produced by LibreOffice (PDF Producer) and its page count (pypdf) equals the receipt's pageCount
  pages       every page PNG still has the receipt's sha256 and its pixels equal PDFium's rendering of that PDF page at the job's dpi
  viewed      every page in the job's read-evidence.json that was inspected is one of these receipt pages (same number and sha256)
Independently of the check records, every image the assistant opened with `read` under the workspace's `.document-output` must be a
page of a LibreOffice receipt of this session (`reads`). Other images it opened there are listed as `derived` (typically local zooms
it cut from receipt pages, design §4.5) and must be traced in the transcript by hand; they neither pass nor fail the run. Only Word, Excel and PPT receipts are judged (AC-06's subject). A run passes when it has at least one such check, every check's receipt passes,
it opened at least one page image and all of them were LibreOffice pages. Prints JSON per run with the failing items."""
import glob, hashlib, json, os, sys
import pypdfium2
from PIL import Image, ImageChops
from pypdf import PdfReader


def digest(path):
    return hashlib.sha256(open(path, "rb").read()).hexdigest()


def page_reads(messages):
    for message in messages:
        if message.get("type") != "assistant":
            continue
        for part in message.get("content", []):
            if part.get("type") == "tool" and part.get("name") == "read":
                path = str((part.get("state") or {}).get("input", {}).get("path", ""))
                if "/.document-output/" in path and path.endswith(".png"):
                    opened = any(item.get("type") == "file" for item in (part.get("state") or {}).get("content") or [] if isinstance(item, dict))
                    yield path, opened


def tool_calls(messages):
    for message in messages:
        if message.get("type") != "assistant":
            continue
        for part in message.get("content", []):
            if part.get("type") == "tool" and part.get("name") == "codepuppy_document":
                state = part.get("state") or {}
                text = "".join(item.get("text", "") for item in state.get("content") or [] if isinstance(item, dict))
                try:
                    output = json.loads(text) if text else None
                except ValueError:
                    output = None
                yield state.get("input") or {}, output


def verify(receipt, version):
    failures = []
    if receipt["renderer"] != "libreoffice-pdfium" or not receipt["rendererVersion"].startswith(version):
        failures.append(f"renderer {receipt['renderer']} {receipt['rendererVersion'][:30]}")
    job = os.path.dirname(os.path.dirname(receipt["pages"][0]["path"]))
    pdfs = glob.glob(os.path.join(job, "pdf", "*.pdf"))
    config = json.load(open(os.path.join(job, "render.json"), encoding="utf-8"))
    if len(pdfs) != 1:
        return failures + [f"job PDF count {len(pdfs)}"], job
    reader = PdfReader(pdfs[0])
    producer = str((reader.metadata or {}).get("/Producer", ""))
    if "LibreOffice" not in producer:
        failures.append(f"PDF producer {producer!r}")
    if len(reader.pages) != receipt["pageCount"]:
        failures.append(f"PDF pages {len(reader.pages)} != receipt pageCount {receipt['pageCount']}")
    document = pypdfium2.PdfDocument(pdfs[0])
    for page in receipt["pages"]:
        if not os.path.exists(page["path"]) or digest(page["path"]) != page["sha256"]:
            failures.append(f"page {page['number']} PNG missing or changed")
            continue
        if page["number"] > len(document):
            failures.append(f"page {page['number']} beyond the PDF")
            continue
        expected = document[page["number"] - 1].render(scale=config.get("dpi", 144) / 72).to_pil().convert("RGB")
        actual = Image.open(page["path"]).convert("RGB")
        if expected.size != actual.size or ImageChops.difference(expected, actual).getbbox() is not None:
            failures.append(f"page {page['number']} pixels differ from the LibreOffice PDF")
    evidence = os.path.join(job, "read-evidence.json")
    viewed = []
    if os.path.exists(evidence):
        known = {(page["number"], page["sha256"]) for page in receipt["pages"]}
        for view in json.load(open(evidence, encoding="utf-8"))["views"]:
            if view.get("inspected"):
                viewed.append(view["page"])
                if (view["page"], view["sha256"]) not in known:
                    failures.append(f"viewed page {view['page']} is not a receipt page")
    return failures, job, viewed


def main(root, version):
    report = {}
    for path in sorted(glob.glob(os.path.join(root, "runs", "*.messages.json"))):
        run = os.path.basename(path).split(".")[0]
        receipts, checks, failedRenders = {}, [], []
        messages = json.load(open(path, encoding="utf-8"))
        for request, output in tool_calls(messages):
            if request.get("action") == "render":
                if output and output.get("status") == "rendered":
                    receipts[output["receipt"]["id"]] = output["receipt"]
                else:
                    failedRenders.append((output or {}).get("detail", "?")[:80])
            if request.get("action") == "check":
                checks.append(request.get("report") or {})
        entries = []
        for check in checks:
            receipt = receipts.get(check.get("renderId"))
            if not receipt:
                entries.append({"renderId": check.get("renderId"), "failures": ["check names no rendered receipt of this session"]})
                continue
            if receipt["kind"] not in ("docx", "xlsx", "pptx"):
                continue  # AC-06 is about Word, Excel and PPT; PDF pages come from PDFium directly and HTML/design from Chromium
            failures, job, *rest = verify(receipt, version)
            entries.append({"renderId": receipt["id"], "kind": receipt["kind"], "revision": receipt["revision"], "pageCount": receipt["pageCount"], "final": check.get("final"), "inspected": check.get("inspectedPages"), "viewed": rest[0] if rest else [], "job": job, "failures": failures})
        pages = {page["path"]: receipt for receipt in receipts.values() for page in receipt["pages"]}
        reads = [(page, opened) for page, opened in page_reads(messages)]
        opened = [page for page, ok in reads if ok]
        derived = [page for page in opened if page not in pages]
        foreign = [page for page in opened if page in pages and pages[page]["renderer"] != "libreoffice-pdfium"]
        report[run] = {
            "pass": bool(entries) and all(not entry["failures"] for entry in entries) and any(page in pages for page in opened) and not foreign,
            "reads": {"pageImagesOpened": len(opened), "distinct": len(set(opened)), "derived": derived, "notLibreOfficePages": foreign},
            "renderedReceipts": len(receipts),
            "failedRenders": failedRenders,
            "checks": entries or ("no product self-check of a Word/Excel/PPT file in this run" if checks else "no product self-check in this run"),
        }
    print(json.dumps(report, ensure_ascii=False, indent=1))


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
