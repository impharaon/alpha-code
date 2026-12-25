//! Holds the drawings to those of the released client, as its files were taken into `tests/samples/look`.

use rune::rune_a11y::Role;
use rune::{Env, Runtime, row};

use super::*;

const LINES_AND_BRANDS: &str = include_str!("../../../../tests/samples/look/design-system/icon-paths.ts");
const HUB: &str = include_str!("../../../../tests/samples/look/extensions/hub-icons.tsx");
const VENDORS: &str = include_str!("../../../../tests/samples/look/design-system/provider-marks.ts");

/// The entries `"name": …"drawing"` of the table `name`, with their quotes taken off.
fn table(source: &str, name: &str) -> Vec<(String, String)> {
    let body = source.split_once(&format!("export const {name} = {{\n")).unwrap().1.split_once("\n}").unwrap().0;
    let entry = |line: &str| {
        let (id, rest) = line.trim().strip_prefix('"')?.split_once("\": ")?;
        let drawing = rest.split_once("body: ").map_or(rest, |(_, drawing)| drawing);
        let drawing = drawing.strip_prefix('"')?.trim_end_matches([',', ' ', '}']).strip_suffix('"')?;
        Some((id.to_owned(), drawing.replace("\\\"", "\"")))
    };
    let entries = body.lines().filter(|line| line.trim_start().starts_with('"'));
    entries.map(|line| entry(line).expect(line)).collect()
}

/// The drawing `name` of the customize centre, without the element that only holds it together.
fn of_hub(name: &str) -> String {
    let named = [format!("\n  {name}: () => (\n"), format!("\n  \"{name}\": () => (\n")];
    let after = named.iter().find_map(|start| HUB.split_once(start.as_str())).unwrap().1;
    let lines = after.split_once("\n  ),").unwrap().0.lines().map(str::trim);
    lines.filter(|line| !matches!(*line, "<>" | "</>")).collect()
}

/// The elements of a drawing: the name of each and its attributes, in their order.
fn elements(drawing: &str) -> Vec<(&str, Vec<(&str, &str)>)> {
    let tags = drawing.split('<').map(str::trim).filter(|tag| !tag.is_empty() && !tag.starts_with('/'));
    tags.map(|tag| {
        let tag = tag.trim_end_matches(['>', '/']).trim();
        let (name, mut rest) = tag.split_once(' ').unwrap();
        let mut attributes = Vec::new();
        while let Some((attribute, after)) = rest.split_once("=\"") {
            let (value, after) = after.split_once('"').unwrap();
            attributes.push((attribute.trim(), value));
            rest = after;
        }
        (name, attributes)
    })
    .collect()
}

/// Whether every piece of `path` is one straight line, so that there is nothing to fill.
fn is_lines(path: &str) -> bool {
    let pieces = path.split(['M', 'm']).filter(|piece| !piece.trim().is_empty());
    pieces
        .map(|piece| piece.matches(|letter: char| letter.is_ascii_alphabetic()).collect::<String>())
        .all(|letters| matches!(letters.as_str(), "l" | "L" | "h" | "H" | "v" | "V"))
}

/// A drawing as a painter goes through it: each fill and each line with its colour, back to front.
fn painted(drawing: &str) -> Vec<(Ink, String)> {
    let mut parts = Vec::new();
    for (name, attributes) in elements(drawing) {
        let value = |wanted: &str| attributes.iter().find(|(name, _)| *name == wanted).map(|(_, value)| *value);
        let opacity: f64 = value("opacity").map_or(1.0, |value| value.parse().unwrap());
        let ink = |color: &str| {
            if color == "currentColor" {
                return Ink::Current;
            }
            let hex = color.strip_prefix('#').unwrap();
            let long = if hex.len() == 3 { hex.chars().flat_map(|one| [one, one]).collect() } else { hex.to_owned() };
            let rgb = u32::from_str_radix(&long, 16).unwrap();
            Ink::Own(Swatch::rgba((rgb << 8) | (opacity * 255.0).round() as u32))
        };
        let is_shape = |attribute: &str| {
            !attribute.starts_with("stroke") && !matches!(attribute, "fill" | "opacity" | "shape-rendering")
        };
        let written = |lead: &str, wanted: &dyn Fn(&str) -> bool| {
            let rest = attributes.iter().filter(|(name, _)| wanted(name));
            let rest: String = rest.map(|(name, value)| format!(" {name}=\"{value}\"")).collect();
            format!("<{name} {lead}{rest}/>")
        };
        // Without a colour of its own a shape is filled in black.
        let fill = value("fill").unwrap_or("#000");
        let is_empty = value("fill").is_none() && value("d").is_some_and(is_lines);
        if fill != "none" && !is_empty {
            parts.push((ink(fill), written("fill=\"currentColor\"", &is_shape)));
        }
        if let Some(stroke) = value("stroke").filter(|stroke| *stroke != "none") {
            let pen = attributes.iter().filter(|(name, _)| name.starts_with("stroke-"));
            let pen: String = pen.map(|(name, value)| format!(" {name}=\"{value}\"")).collect();
            parts.push((ink(stroke), written(&format!("fill=\"none\" stroke=\"currentColor\"{pen}"), &is_shape)));
        }
    }
    parts
}

fn drawn(layers: &[Layer]) -> Vec<(Ink, String)> {
    layers.iter().map(|layer| (layer.ink, layer.drawing.body.to_owned())).collect()
}

#[test]
fn every_icon_and_mark_is_the_one_of_the_released_client() {
    let lines: Vec<(String, String)> =
        IconName::ALL.iter().map(|icon| (icon.id().to_owned(), icon.body().to_owned())).collect();
    let paths = table(LINES_AND_BRANDS, "ICON_PATHS");
    let (lines, own) = lines.split_at(paths.len());
    assert_eq!(lines, paths);
    assert_eq!(own.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["window", "file-search", "bug"]);
    for (id, drawing) in own {
        assert_eq!(elements(drawing), elements(&of_hub(id)), "{id}");
    }

    let ids = |entries: &[(String, String)]| entries.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>();
    let brands = table(LINES_AND_BRANDS, "BRAND_PATHS");
    assert_eq!(BrandName::ALL.iter().map(|brand| brand.id()).collect::<Vec<_>>(), ids(&brands));
    for (brand, (id, drawing)) in BrandName::ALL.iter().zip(&brands) {
        assert_eq!(drawn(brand.layers()), painted(drawing), "{id}");
    }
    let vendors = table(VENDORS, "PROVIDER_MARKS");
    assert_eq!(ProviderMark::ALL.iter().map(|vendor| vendor.id()).collect::<Vec<_>>(), ids(&vendors));
    for (vendor, (id, drawing)) in ProviderMark::ALL.iter().zip(&vendors) {
        assert_eq!(drawn(vendor.layers()), painted(drawing), "{id}");
        let grid = format!("\"{id}\": {{ viewBox: \"0 0 {0} {0}\"", vendor.layers()[0].drawing.view);
        assert!(VENDORS.contains(&grid), "{grid}");
    }
    assert_eq!(ProviderMark::of("deepseek"), ProviderMark::Deepseek);
    assert_eq!(ProviderMark::of("a vendor of tomorrow"), ProviderMark::Synthetic);
}

#[test]
fn smaller_icons_have_a_stronger_line_and_none_is_read_out() {
    let widths = [12.0, 14.0, 16.0, 18.0, 20.0].map(|size| {
        let body = IconName::Search.drawing(size).body;
        body.split_once("stroke-width=\"").unwrap().1.split_once('"').unwrap().0
    });
    assert_eq!(widths, ["2.2", "2", "1.75", "1.6", "1.5"], "as in icons.tsx");

    let every = |_: &(), _: &mut rune::Cx<()>| {
        let ink = Swatch::opaque(0x18181b);
        row()
            .children(IconName::ALL.iter().map(|name| icon(*name, 16.0, ink)))
            .children(BrandName::ALL.iter().map(|name| brand_icon(*name, 20.0, ink)))
            .children(ProviderMark::ALL.iter().map(|name| provider_mark(name.id(), 16.0, ink)))
    };
    let mut runtime = Runtime::new((), every, (4000.0, 200.0), Env::new(false, 1.0));
    runtime.frame(0.0);
    let marks =
        BrandName::ALL.iter().map(|name| name.layers()).chain(ProviderMark::ALL.iter().map(|name| name.layers()));
    let parts = IconName::ALL.len() + marks.map(<[Layer]>::len).sum::<usize>();
    assert_eq!(runtime.elements().iter().filter(|info| info.role == "icon").count(), parts);
    let read = runtime.accessibility_tree().nodes;
    assert!(read.iter().all(|(_, node)| node.label().is_none() && node.role() != Role::Image), "{read:?}");
}

#[test]
fn a_product_is_recognized_by_name_as_in_the_released_client() {
    let known = [
        ("GitHub 仓库", BrandName::Github),
        ("package:xlsx-tools", BrandName::Excel),
        ("Word 文档", BrandName::Word),
        ("read-docx", BrandName::Word),
        ("PPT", BrandName::Ppt),
        ("merge pdf", BrandName::Pdf),
        ("Google Drive", BrandName::Drive),
        ("浏览器控制", BrandName::Chrome),
        ("VS Code", BrandName::Vscode),
    ];
    for (name, brand) in known {
        assert_eq!(BrandName::of(name), Some(brand), "{name}");
    }
    for name in ["password", "word_count", "pdfs", "overdrive", "开发工具包", ""] {
        assert_eq!(BrandName::of(name), None, "{name}");
    }
}
