use codepuppy_contracts::entities::WindowId;
use codepuppy_contracts::primitives::Sha256Digest;

use super::*;
use crate::PreviewRequestId;
use crate::content::{ContentKind, TextForm};
use crate::integrity::ExpectedIntegrity;
use crate::office::OfficeLimits;
use crate::read::{Kept, ReadCheck};

/// Documents of the producers `samples/README.md` names.
const PYTHON_DOCX: &[u8] = include_bytes!("../../samples/python-docx.docx");
const TEXTUTIL: &[u8] = include_bytes!("../../samples/textutil.docx");
const OPENPYXL: &[u8] = include_bytes!("../../samples/openpyxl.xlsx");
const XLSXWRITER: &[u8] = include_bytes!("../../samples/xlsxwriter.xlsx");
const PYTHON_PPTX: &[u8] = include_bytes!("../../samples/python-pptx.pptx");
const REPORTLAB: &[u8] = include_bytes!("../../samples/reportlab.pdf");
const QUARTZ: &[u8] = include_bytes!("../../samples/quartz.pdf");

/// Every sample with what its pages are called and say.
type Expected = (OfficeFormat, &'static [u8], &'static [(Option<&'static str>, &'static str)]);
const SAMPLES: [Expected; 7] = [
    (
        OfficeFormat::Docx,
        PYTHON_DOCX,
        &[
            (None, "季度计划\n────────\n\nFirst bold & plain text\twith a tab\n\nName │ Amount\n甲   │ 12\n\nbefore"),
            (None, "On the second page"),
        ],
    ),
    (OfficeFormat::Docx, TEXTUTIL, &[(None, "会议纪要\nAgreed & signed.\n第二段")]),
    (
        OfficeFormat::Xlsx,
        OPENPYXL,
        &[(Some("预算"), "Item     │ Cost\n电脑 <1> │ 1299.5 │  │ TRUE\n\nItem"), (Some("Second"), " │ alone")],
    ),
    (
        OfficeFormat::Xlsx,
        XLSXWRITER,
        &[(Some("Shared"), "Region     │ Total\n华东       │ 42\nRegion     │ 0\nsum of all │ 42")],
    ),
    (
        OfficeFormat::Pptx,
        PYTHON_PPTX,
        &[(Some("产品发布"), "Launch plan"), (Some("Agenda"), "First point\nSecond point\n\nleft │ right")],
    ),
    (OfficeFormat::Pdf, REPORTLAB, &[(None, "Hello (first) page\nSecond line"), (None, "Page two – café")]),
    (OfficeFormat::Pdf, QUARTZ, &[(None, "Quartz text page\n第二行 with 中文")]),
];

fn job(format: OfficeFormat, bytes: &[u8], limits: OfficeLimits) -> OfficeConversionJob {
    OfficeConversionJob {
        window: WindowId::new(1),
        request: PreviewRequestId::new(1),
        format,
        source_digest: Sha256Digest::hash_bytes(bytes),
        source_bytes: bytes.len().try_into().unwrap(),
        limits,
        cancel: CancellationToken::new(),
    }
}

fn convert_within(
    limits: OfficeLimits,
    format: OfficeFormat,
    bytes: &[u8],
) -> Result<ConvertedDocument, ConversionError> {
    convert_office(&job(format, bytes, limits), bytes)
}

fn convert(format: OfficeFormat, bytes: &[u8]) -> Result<ConvertedDocument, ConversionError> {
    convert_within(OfficeLimits::default(), format, bytes)
}

fn text_of(converted: &ConvertedDocument) -> Vec<&str> {
    converted.pages.iter().map(|page| page.text.as_str()).collect()
}

/// Bits in the order DEFLATE packs them.
#[derive(Default)]
struct Packed {
    bytes: Vec<u8>,
    bits: usize,
}

impl Packed {
    fn bit(&mut self, bit: u32) {
        if self.bits.is_multiple_of(8) {
            self.bytes.push(0);
        }
        *self.bytes.last_mut().unwrap() |= u8::try_from(bit & 1).unwrap() << (self.bits % 8);
        self.bits += 1;
    }

    /// A prefix code, which starts with its highest bit.
    fn code(&mut self, code: u32, length: u32) {
        (0..length).rev().for_each(|shift| self.bit(code >> shift));
    }
}

/// `start` and then `runs` times 258 copies of its last byte, in one block of fixed codes.
fn deflated(start: &str, runs: usize) -> Vec<u8> {
    let mut packed = Packed::default();
    // The last block, and codes of type one.
    [1, 1, 0].into_iter().for_each(|bit| packed.bit(bit));
    start.bytes().for_each(|byte| packed.code(0x30 + u32::from(byte), 8));
    for _ in 0..runs {
        packed.code(0xc5, 8);
        packed.code(0, 5);
    }
    packed.code(0, 7);
    packed.bytes
}

/// A ZIP archive (APPNOTE 6.3) of parts that are already packed by method 8, or stored by method 0.
fn zip(method: u16, parts: &[(&str, &[u8])]) -> Vec<u8> {
    let (mut archive, mut directory) = (Vec::new(), Vec::new());
    for (name, content) in parts {
        let size = u32::try_from(content.len()).unwrap().to_le_bytes();
        let name_length = u16::try_from(name.len()).unwrap().to_le_bytes();
        let mut shared = [20, 0, 0, 0].to_vec();
        shared.extend(method.to_le_bytes());
        shared.extend([0; 8]);
        shared.extend(size);
        shared.extend(size);
        shared.extend(name_length);
        shared.extend([0; 2]);
        directory.extend(b"PK\x01\x02\x14\x00");
        directory.extend(&shared);
        directory.extend([0; 10]);
        directory.extend(u32::try_from(archive.len()).unwrap().to_le_bytes());
        directory.extend(name.bytes());
        archive.extend(b"PK\x03\x04");
        archive.extend(&shared);
        archive.extend(name.bytes());
        archive.extend(*content);
    }
    let start = u32::try_from(archive.len()).unwrap();
    let count = u16::try_from(parts.len()).unwrap().to_le_bytes();
    archive.extend(&directory);
    archive.extend(b"PK\x05\x06\0\0\0\0");
    archive.extend(count);
    archive.extend(count);
    archive.extend(u32::try_from(directory.len()).unwrap().to_le_bytes());
    archive.extend(start.to_le_bytes());
    archive.extend([0; 2]);
    archive
}

fn stored(parts: &[(&str, &str)]) -> Vec<u8> {
    zip(0, &parts.iter().map(|(name, content)| (*name, content.as_bytes())).collect::<Vec<_>>())
}

/// A PDF with `objects`, numbered from one; the first is the catalog.
fn pdf_of(objects: &[&str], trailer: &str) -> Vec<u8> {
    let objects = objects.iter().zip(1..).map(|(object, number)| format!("{number} 0 obj\n{object}\nendobj\n"));
    format!("%PDF-1.7\n{}trailer\n<< /Root 1 0 R {trailer} >>\n%%EOF", objects.collect::<String>()).into_bytes()
}

fn stream_of(entries: &str, content: &str) -> String {
    format!("<< {entries} /Length {} >>\nstream\n{content}\nendstream", content.len())
}

/// A PDF of one page that draws `content` with `font` as `/F`.
fn page_of(content: &str, font: &str) -> Vec<u8> {
    let page = "<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /Font << /F 5 0 R >> \
                /XObject << /Form 6 0 R /Picture 7 0 R >> >> >>";
    let form = stream_of("/Type /XObject /Subtype /Form", "BT /F 10 Tf 0 -40 Td (from a form) Tj ET");
    let picture = stream_of("/Type /XObject /Subtype /Image /Width 1 /Height 1", "x");
    let pages = "<< /Type /Pages /Count 1 /Kids [3 0 R] >>";
    pdf_of(&["<< /Type /Catalog /Pages 2 0 R >>", pages, page, &stream_of("", content), font, &form, &picture], "")
}

const HELVETICA: &str = "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>";

#[test]
fn documents_of_every_producer_convert_to_what_they_say() {
    for (format, bytes, expected) in SAMPLES {
        let converted = convert(format, bytes).unwrap();
        let pages: Vec<_> = converted.pages.iter().map(|page| (page.title.as_deref(), page.text.as_str())).collect();
        assert_eq!(pages, expected, "{format:?}");
        assert!(converted.pages.iter().zip(0..).all(|(page, index)| page.index == index));
        assert_eq!(converted.advisories, [OfficeAdvisory::TextOnly], "{format:?}");
    }
}

#[test]
fn bytes_of_no_or_another_format_convert_to_nothing() {
    let formats = [OfficeFormat::Docx, OfficeFormat::Xlsx, OfficeFormat::Pptx, OfficeFormat::Pdf];
    let samples = SAMPLES.map(|(format, bytes, _)| (Some(format), bytes));
    let others: [(Option<OfficeFormat>, &[u8]); 4] =
        [(None, b""), (None, b"slides"), (None, b"%PDF-1.7 and nothing else"), (None, b"PK\x03\x04 cut short")];
    for (own, bytes) in samples.into_iter().chain(others) {
        for format in formats.into_iter().filter(|format| Some(*format) != own) {
            assert_eq!(convert(format, bytes), Err(ConversionError::Unreadable), "{own:?} as {format:?}");
        }
    }
    let encrypted = pdf_of(&["<< /Type /Catalog /Pages 2 0 R >>", "<< /Type /Page >>"], "/Encrypt 3 0 R");
    assert_eq!(convert(OfficeFormat::Pdf, &encrypted), Err(ConversionError::Unreadable));
}

#[test]
fn a_document_past_its_bounds_shows_what_fits_and_says_so() {
    let limits = OfficeLimits { max_pages: 1, ..OfficeLimits::default() };
    for (format, bytes, expected) in SAMPLES {
        let converted = convert_within(limits, format, bytes).unwrap();
        assert_eq!(text_of(&converted), [expected[0].1]);
        let cut = converted.advisories.contains(&OfficeAdvisory::PagesTruncated { shown: 1 });
        assert_eq!(cut, expected.len() > 1, "{format:?}");
    }

    // The limit falls inside a character, which is left out whole.
    let limits = OfficeLimits { max_text_bytes: 4, ..OfficeLimits::default() };
    let converted = convert_within(limits, OfficeFormat::Docx, TEXTUTIL).unwrap();
    assert_eq!(text_of(&converted), ["会"]);
    assert!(converted.advisories.contains(&OfficeAdvisory::TextOmitted));
}

#[test]
fn a_part_that_unpacks_to_far_more_than_its_size_is_cut_at_the_bound() {
    // 26 MB in less than 200 kB.
    let bomb = zip(8, &[("word/document.xml", &deflated("<w:document><w:t>a", 100_000))]);
    assert!(bomb.len() < 200_000);
    let limits = OfficeLimits { max_unpacked_bytes: 100_000, ..OfficeLimits::default() };
    let converted = convert_within(limits, OfficeFormat::Docx, &bomb).unwrap();
    assert!(converted.advisories.contains(&OfficeAdvisory::TextOmitted));
    assert_eq!(converted.pages[0].text.len(), 100_000 - "<w:document><w:t>".len());

    // Unpacked in full, it still shows no more text than a preview does.
    let converted = convert(OfficeFormat::Docx, &bomb).unwrap();
    assert_eq!(converted.pages[0].text.len(), OfficeLimits::default().max_text_bytes);
}

#[test]
fn a_cancelled_conversion_ends_without_a_verdict_on_the_bytes() {
    for (format, bytes, _) in SAMPLES {
        let job = job(format, bytes, OfficeLimits::default());
        job.cancel.cancel();
        assert_eq!(convert_office(&job, bytes), Err(ConversionError::Cancelled), "{format:?}");
    }
}

#[test]
fn a_damaged_document_converts_to_something_or_nothing_and_never_fails_the_app() {
    for (format, bytes, _) in SAMPLES {
        let step = bytes.len() / 150 + 1;
        for at in (0..bytes.len()).step_by(step) {
            let _ = convert(format, &bytes[..at]);
            for value in [0x00, 0xff, bytes[at] ^ 0x10] {
                let mut damaged = bytes.to_vec();
                damaged[at] = value;
                let _ = convert(format, &damaged);
            }
        }
    }
}

/// Parts as ECMA-376 describes them.
#[test]
fn a_word_document_reads_once_and_in_order() {
    let relationships = r#"<Relationships>
        <Relationship Id="r1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
            Target="/doc/main.xml"/></Relationships>"#;
    let main = "<w:document><w:body>
        <w:p><w:pPr><w:tabs><w:tab w:val='left'/></w:tabs></w:pPr><w:r><w:t>one</w:t><w:br/><w:t>two</w:t></w:r></w:p>
        <mc:AlternateContent><mc:Choice><w:p><w:r><w:t>box</w:t></w:r></w:p></mc:Choice>
            <mc:Fallback><w:p><w:r><w:t>box</w:t></w:r></w:p></mc:Fallback></mc:AlternateContent>
        <w:tbl><w:tr><w:tc><w:p><w:r><w:t>a</w:t></w:r></w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>in</w:t></w:r></w:p>
            </w:tc></w:tr></w:tbl><w:p/></w:tc><w:tc><w:p><w:r><w:t>b</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
        <w:p><w:r><w:br w:type='page'/></w:r></w:p>
        <w:p><w:r><w:lastRenderedPageBreak/><w:t>next &#x4e00;&#1;</w:t></w:r></w:p></w:body></w:document>";
    let parts = [("_rels/.rels", relationships), ("doc/main.xml", main), ("word/vbaProject.bin", "")];
    let converted = convert(OfficeFormat::Docx, &stored(&parts)).unwrap();
    assert_eq!(text_of(&converted), ["one\ntwo\nbox\n\na in │ b", "next 一"]);
    assert_eq!(converted.advisories, [OfficeAdvisory::TextOnly, OfficeAdvisory::MacrosIgnored]);
}

/// Headings are known by the name of their style, whose id is a number in a Chinese Word, or by their level.
#[test]
fn a_word_document_sets_its_headings_and_tables_apart() {
    let relationships = r#"<Relationships><Relationship Id="r1" Target="styles.xml"
        Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles"/></Relationships>"#;
    let styles = "<w:styles>
        <w:style w:type='paragraph' w:styleId='1'><w:name w:val='heading 1'/></w:style>
        <w:style w:type='paragraph' w:styleId='a3'><w:name w:val='Title'/></w:style>
        <w:style w:type='paragraph' w:styleId='own'><w:name w:val='章'/><w:pPr><w:outlineLvl w:val='1'/></w:pPr></w:style>
        <w:style w:type='paragraph' w:styleId='a'><w:name w:val='Normal'/><w:pPr><w:outlineLvl w:val='9'/></w:pPr></w:style>
        <w:style w:type='character' w:styleId='10'><w:name w:val='heading 1 char'/></w:style></w:styles>";
    let paragraph = |look: &str, text: &str| format!("<w:p><w:pPr>{look}</w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>");
    let style = |id: &str| format!("<w:pStyle w:val='{id}'/>");
    let was = "<w:pPrChange><w:pPr><w:pStyle w:val='1'/></w:pPr></w:pPrChange>";
    let row = |cells: [&str; 2]| {
        let cell = |text: &str| format!("<w:tc>{}</w:tc>", paragraph(&style("1"), text));
        format!("<w:tr>{}</w:tr>", cells.map(cell).concat())
    };
    let tabbed = "<w:p><w:r><w:t>a</w:t><w:tab/><w:t>tab</w:t><w:br/><w:t>line</w:t></w:r></w:p>";
    let main = [
        "<w:document><w:body>".to_owned(),
        paragraph(&style("a3"), "报告"),
        paragraph(&style("a"), "plain"),
        paragraph(was, "changed"),
        paragraph(&style("1"), "One"),
        format!("<w:tbl>{}<w:tr><w:tc>{tabbed}</w:tc></w:tr></w:tbl>", row(["名", "Sum"])),
        paragraph(&style("own"), "Two"),
        paragraph("<w:outlineLvl w:val='0'/>", "Three"),
        paragraph("", "the end"),
        "</w:body></w:document>".to_owned(),
    ];
    let parts = [
        ("word/document.xml", main.concat()),
        ("word/styles.xml", styles.into()),
        ("word/_rels/document.xml.rels", relationships.into()),
    ];
    let parts = parts.each_ref().map(|(name, content): &(&str, String)| (*name, content.as_str()));
    let converted = convert(OfficeFormat::Docx, &stored(&parts)).unwrap();
    let expected = "报告\n────\n\nplain\nchanged\n\nOne\n───\n\n名         │ Sum\na tab line\n\n\
                    Two\n───\n\nThree\n─────\n\nthe end";
    assert_eq!(text_of(&converted), [expected]);
}

/// A file as ISO 32000-1 describes it: objects in an object stream, a font whose codes are its own,
/// words apart by their position only, a form and a picture.
#[test]
fn a_pdf_reads_its_words_from_where_they_are_drawn() {
    let font = "<< /Type /Font /Subtype /Type1 /BaseFont /CMR10 /FirstChar 1 /Widths [500 500 500 500] \
                /Encoding << /Differences [1 /f /fi /eacute /one.oldstyle] >> >>";
    let turned = "q 0 1 -1 0 300 300 cm BT /F 10 Tf (\\1) Tj 5 0 Td (\\4) Tj ET Q";
    let content =
        format!("BT /F 10 Tf 1 0 0 1 72 700 Tm [(\\2) 20 (\\3) -300 (\\1)] TJ T* 0 -12 Td <0403> Tj ET {turned}");
    assert_eq!(text_of(&convert(OfficeFormat::Pdf, &page_of(&content, font)).unwrap()), ["ﬁé f\n1é\nf1"]);

    let content =
        "BT /F 10 Tf (before) Tj ET /Form Do /Picture Do BI /W 1 ID (Tj EI \nBT /F 10 Tf 0 -60 Td (after) Tj ET";
    let converted = convert(OfficeFormat::Pdf, &page_of(content, HELVETICA)).unwrap();
    assert_eq!(text_of(&converted), ["before\nfrom a form\nafter"]);
    assert_eq!(converted.advisories, [OfficeAdvisory::TextOnly, OfficeAdvisory::EmbeddedContentOmitted]);

    let packed = ["<< /Type /Pages /Kids [4 0 R] >>", "<< /Type /Page /Contents 5 0 R /Resources 6 0 R >>"];
    let index = format!("3 0 4 {} ", packed[0].len() + 1);
    let entries = format!("/Type /ObjStm /N 2 /First {}", index.len());
    let objects = [
        "<< /Type /Catalog /Pages 3 0 R >>",
        &stream_of(&entries, &format!("{index}{} {}", packed[0], packed[1])),
        "null",
        "null",
        &stream_of("", "BT /F 9 Tf (packed) Tj ET"),
        &format!("<< /Font << /F {HELVETICA} >> >>"),
    ];
    // The objects in the stream come last, as an update of the file would add them.
    let mut file = pdf_of(&objects, "");
    let update = String::from_utf8(pdf_of(&objects[..2], "")).unwrap();
    file.extend(update.trim_start_matches("%PDF-1.7").bytes());
    assert_eq!(text_of(&convert(OfficeFormat::Pdf, &file).unwrap()), ["packed"]);
}

#[test]
fn a_pdf_that_does_not_tell_what_its_glyphs_mean_says_that_text_is_missing() {
    let font = "<< /Type /Font /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [<< /DW 1000 >>] >>";
    let converted = convert(OfficeFormat::Pdf, &page_of("BT /F 10 Tf <00010002> Tj ET", font)).unwrap();
    assert_eq!(text_of(&converted), [""]);
    assert_eq!(converted.advisories, [OfficeAdvisory::TextOnly, OfficeAdvisory::TextOmitted]);
}

/// Small files that ask for a lot of work or memory over and over: each ends soon, within the bounds.
#[test]
fn a_pdf_that_asks_for_far_more_than_its_size_is_held_to_the_bounds() {
    // One code that means a megabyte, shown a hundred thousand times.
    let map = stream_of("", &format!("1 beginbfchar <01> <{}> endbfchar", "0061".repeat(500_000)));
    let font = "<< /Type /Font /Subtype /Type1 /ToUnicode 6 0 R >>";
    let page = "<< /Contents 5 0 R /Resources << /Font << /F 4 0 R >> >> >>";
    let content = stream_of("", &format!("BT /F 9 Tf <{}> Tj ET", "01".repeat(100_000)));
    let start = ["<< /Pages 2 0 R >>", "<< /Kids [3 0 R] >>", page];
    let file = pdf_of(&[start[0], start[1], start[2], font, &content, &map], "");
    let converted = convert(OfficeFormat::Pdf, &file).unwrap();
    assert!(converted.pages[0].text.len() <= OfficeLimits::default().max_text_bytes);
    assert!(converted.advisories.contains(&OfficeAdvisory::TextOmitted));

    // A font with a hundred thousand widths, chosen as often, and marks that never end.
    let widths = format!("<< /Subtype /Type1 /Widths [{}] >>", "500 ".repeat(100_000));
    for content in ["/F 9 Tf ".repeat(100_000), "/P BMC BT /F 9 Tf (x) Tj ET ".repeat(30_000)] {
        let file = pdf_of(&[start[0], start[1], start[2], &widths, &stream_of("", &content)], "");
        assert_eq!(convert(OfficeFormat::Pdf, &file).unwrap().pages.len(), 1);
    }
}

/// A page tree, forms and references that lead back to themselves.
#[test]
fn a_pdf_that_goes_in_circles_comes_to_an_end() {
    let catalog = "<< /Type /Catalog /Pages 2 0 R >>";
    let circle = pdf_of(&[catalog, "<< /Kids [2 0 R 3 0 R] >>", "3 0 R"], "");
    assert_eq!(convert(OfficeFormat::Pdf, &circle), Err(ConversionError::Unreadable));

    let form = stream_of("/Subtype /Form", "/X Do /X Do BT /F 9 Tf (x) Tj ET");
    let page = "<< /Contents 4 0 R /Resources << /XObject << /X 4 0 R >> >> >>";
    let limits = OfficeLimits { max_unpacked_bytes: 100_000, ..OfficeLimits::default() };
    let circle = pdf_of(&[catalog, "<< /Kids [3 0 R] >>", page, &form], "");
    assert_eq!(convert_within(limits, OfficeFormat::Pdf, &circle).unwrap().pages.len(), 1);
}

/// The archive with the header in front of its part `name` damaged: the part is listed, and nothing of it unpacks.
fn damaged(archive: &[u8], name: &str) -> Vec<u8> {
    let mut damaged = archive.to_vec();
    let named = archive.windows(name.len()).position(|bytes| bytes == name.as_bytes()).unwrap();
    assert_eq!(&damaged[named - 30..named - 26], b"PK\x03\x04", "{name}");
    damaged[named - 30] = 0;
    damaged
}

/// A sheet or a slide that cannot be unpacked is not an empty one, and one that is named and not there neither.
#[test]
fn a_part_that_cannot_be_unpacked_is_never_shown_as_an_empty_page() {
    let missing = [OfficeAdvisory::TextOnly, OfficeAdvisory::TextOmitted];
    for (format, sample, part, page) in [
        (OfficeFormat::Xlsx, OPENPYXL, "xl/worksheets/sheet2.xml", 1),
        (OfficeFormat::Pptx, PYTHON_PPTX, "ppt/slides/slide1.xml", 0),
    ] {
        let whole = convert(format, sample).unwrap();
        let mut rest = text_of(&whole);
        rest[page] = "";
        let converted = convert(format, &damaged(sample, part)).unwrap();
        assert_eq!((text_of(&converted), &converted.advisories[..]), (rest, &missing[..]), "{part}");
    }
    // The cells still say how much; the words they share are gone.
    let numbers = convert(OfficeFormat::Xlsx, &damaged(XLSXWRITER, "xl/sharedStrings.xml")).unwrap();
    assert_eq!(numbers.advisories, missing);
    assert!(numbers.pages[0].text.contains("42"));
    // Without what leads to its sheets or slides nothing of a document can be shown.
    for (format, sample, part) in [
        (OfficeFormat::Xlsx, OPENPYXL, "xl/_rels/workbook.xml.rels"),
        (OfficeFormat::Pptx, PYTHON_PPTX, "ppt/_rels/presentation.xml.rels"),
    ] {
        assert_eq!(convert(format, &damaged(sample, part)), Err(ConversionError::Unreadable), "{part}");
    }
    let workbook = "<workbook><sheets><sheet name=\"A\" r:id=\"r1\"/></sheets></workbook>";
    let leads =
        "<Relationships><Relationship Id=\"r1\" Target=\"worksheets/a.xml\" Type=\"/worksheet\"/></Relationships>";
    for named in
        [&[("xl/workbook.xml", workbook), ("xl/_rels/workbook.xml.rels", leads)][..], &[("xl/workbook.xml", workbook)]]
    {
        assert_eq!(convert(OfficeFormat::Xlsx, &stored(named)).unwrap().advisories, missing);
    }
    // How a text document looks is not its text: without its styles, or what leads to them, all of that is there.
    for part in ["word/styles.xml", "word/_rels/document.xml.rels", "_rels/.rels"] {
        let converted = convert(OfficeFormat::Docx, &damaged(PYTHON_DOCX, part)).unwrap();
        assert_eq!(converted.advisories, [OfficeAdvisory::TextOnly], "{part}");
        assert!(converted.pages[0].text.contains("First bold & plain text"), "{part}");
    }
}

/// An office program takes too long for a large one, and for anything else there is nothing to draw.
#[test]
fn an_office_program_is_asked_to_draw_presentations_of_fewer_than_two_hundred_slides() {
    let deck = |slides: usize| {
        let names: Vec<String> = (1..=slides).map(|number| format!("ppt/slides/slide{number}.xml")).collect();
        let others = ["ppt/slides/_rels/slide1.xml.rels", "ppt/slideLayouts/slideLayout1.xml", "ppt/slides/slide.xml"];
        let names = names.iter().map(String::as_str).chain(others);
        stored(&names.map(|name| (name, "<p/>")).collect::<Vec<_>>())
    };
    let is_drawn = |format, bytes: Vec<u8>| {
        let kind = ContentKind::OfficeDocument { format };
        let recorded = ExpectedIntegrity::default();
        let check = ReadCheck::new(kind, TextForm::Lines, recorded, u64::MAX, CancellationToken::new()).unwrap();
        match check.check(&[bytes]).unwrap().kept {
            Kept::Document { has_few_slides, .. } => has_few_slides,
            Kept::Text { .. } => panic!("a text"),
        }
    };
    let pptx = OfficeFormat::Pptx;
    assert!(is_drawn(pptx, PYTHON_PPTX.to_vec()) && is_drawn(pptx, deck(199)));
    assert!(!is_drawn(pptx, deck(200)) && !is_drawn(pptx, deck(0)) && !is_drawn(pptx, b"no archive".to_vec()));
    assert!(!is_drawn(OfficeFormat::Docx, deck(3)));
}
