//! Content classification and carrier mapping (ADR-058 decision 2).
//!
//! Classification is honest: a detected media type, when present, is the only verdict; the
//! claimed type and then the name's extension are consulted only without one. A file claimed as
//! HTML but detected as plain text is plain text. Every kind maps to exactly one carrier, and the
//! two web carriers are fixed: documents and rich blocks go to the networkless HTML preview
//! sandbox, MCP applications to their own sandbox.

use codepuppy_contracts::entities::WebSurfaceProfile;

/// Office and PDF formats, which a web view lays out or the bundled port converts into pages of text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OfficeFormat {
    Docx,
    Xlsx,
    Pptx,
    Pdf,
}

impl OfficeFormat {
    pub const ALL: [Self; 4] = [Self::Docx, Self::Xlsx, Self::Pptx, Self::Pdf];

    /// The extension of its files.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Xlsx => "xlsx",
            Self::Pptx => "pptx",
            Self::Pdf => "pdf",
        }
    }
}

/// Rich blocks of a message that render in the HTML preview sandbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RichBlockKind {
    Mermaid,
    Math,
    Chart,
    HtmlArtifact,
}

/// What a preview entry is, and therefore how it is carried.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContentKind {
    PlainCodeOrDiff,
    MarkdownDoc,
    ImageMedia,
    OfficeDocument { format: OfficeFormat },
    SandboxedHtml,
    RichBlock { kind: RichBlockKind },
    McpInteractiveApp,
}

/// Where a kind is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Carrier {
    /// Drawn by the native UI from verified text or image bytes.
    Native,
    /// Laid out by the HTML preview sandbox where there is one that does. Otherwise converted into pages of
    /// text by the bundled port, then drawn natively.
    OfficePages,
    /// Hosted in the isolated web surface of this profile.
    Web(WebSurfaceProfile),
}

impl ContentKind {
    pub const fn carrier(self) -> Carrier {
        match self {
            Self::PlainCodeOrDiff | Self::MarkdownDoc | Self::ImageMedia => Carrier::Native,
            Self::OfficeDocument { .. } => Carrier::OfficePages,
            Self::SandboxedHtml | Self::RichBlock { .. } => Carrier::Web(WebSurfaceProfile::HtmlPreviewSandbox),
            Self::McpInteractiveApp => Carrier::Web(WebSurfaceProfile::McpAppSandbox),
        }
    }

    /// Kinds whose verified bytes are shown as text.
    pub const fn is_text(self) -> bool {
        matches!(self, Self::PlainCodeOrDiff | Self::MarkdownDoc)
    }
}

/// What the source reports about a byte resource, as the adapter read it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentFacts {
    /// File or artifact name, used only for its extension.
    pub name: String,
    /// Media type the producer declared.
    pub claimed_media_type: Option<String>,
    /// Media type a content sniffer detected; the only verdict when present.
    pub detected_media_type: Option<String>,
}

/// Those of [`CODE_EXTENSIONS`] that hold words or a table.
const PROSE_EXTENSIONS: &[&str] = &["txt", "text", "log", "csv", "tsv", "tab"];

const CODE_EXTENSIONS: &[&str] = &[
    "txt", "text", "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "json", "jsonc", "toml", "yaml", "yml", "py", "go",
    "rb", "java", "kt", "swift", "c", "h", "cc", "cpp", "hpp", "cs", "php", "lua", "zig", "css", "scss", "less", "sh",
    "bash", "zsh", "sql", "xml", "ini", "cfg", "conf", "lock", "diff", "patch", "csv", "tsv", "tab", "log", "proto",
    "graphql", "vue", "svelte", "mdx", "geojson",
];

/// The kind of a byte resource, or `None` when it cannot be previewed.
pub fn classify(facts: &ContentFacts) -> Option<ContentKind> {
    if let Some(detected) = facts.detected_media_type.as_deref() {
        return kind_of_media_type(detected);
    }
    if let Some(kind) = facts.claimed_media_type.as_deref().and_then(kind_of_media_type) {
        return Some(kind);
    }
    kind_of_extension(&facts.name)
}

/// The kind a media type names. Parameters (`; charset=utf-8`) are ignored, and a look-alike such
/// as `text/html-evil` is never HTML (it is shown as plain text, like every other `text/*`).
pub fn kind_of_media_type(media_type: &str) -> Option<ContentKind> {
    let essence = media_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    let office = |format| Some(ContentKind::OfficeDocument { format });
    match essence.as_str() {
        "text/html" | "application/xhtml+xml" => Some(ContentKind::SandboxedHtml),
        "text/markdown" | "text/x-markdown" => Some(ContentKind::MarkdownDoc),
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/svg+xml" => Some(ContentKind::ImageMedia),
        "application/pdf" => office(OfficeFormat::Pdf),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => office(OfficeFormat::Docx),
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => office(OfficeFormat::Xlsx),
        "application/vnd.openxmlformats-officedocument.presentationml.presentation" => office(OfficeFormat::Pptx),
        "application/json"
        | "application/xml"
        | "application/javascript"
        | "application/x-sh"
        | "application/toml"
        | "application/yaml" => Some(ContentKind::PlainCodeOrDiff),
        _ if essence.starts_with("text/") => Some(ContentKind::PlainCodeOrDiff),
        _ => None,
    }
}

/// Whether the user's editor opens the file `name` rather than what the system has for it: text and code
/// do, a table and a drawing do not.
pub fn opens_in_editor(name: &str) -> bool {
    let is_table = name
        .rsplit_once('.')
        .is_some_and(|(_, extension)| ["csv", "tsv", "tab"].iter().any(|table| extension.eq_ignore_ascii_case(table)));
    !is_table && kind_of_extension(name).is_some_and(ContentKind::is_text)
}

/// Whether the file `name` is a document that was made for somebody to read: an office file, a page, a
/// picture, a table or prose, and no source or setting.
pub fn is_document(name: &str) -> bool {
    match kind_of_extension(name) {
        Some(ContentKind::PlainCodeOrDiff) => name
            .rsplit_once('.')
            .is_some_and(|(_, extension)| PROSE_EXTENSIONS.iter().any(|prose| extension.eq_ignore_ascii_case(prose))),
        kind => kind.is_some(),
    }
}

/// The kind a file name's extension suggests.
pub fn kind_of_extension(name: &str) -> Option<ContentKind> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let (stem, extension) = base.rsplit_once('.')?;
    if stem.is_empty() {
        return None;
    }
    let extension = extension.to_ascii_lowercase();
    let office = |format| Some(ContentKind::OfficeDocument { format });
    match extension.as_str() {
        "html" | "htm" | "xhtml" => Some(ContentKind::SandboxedHtml),
        "md" | "markdown" => Some(ContentKind::MarkdownDoc),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" => Some(ContentKind::ImageMedia),
        "pdf" => office(OfficeFormat::Pdf),
        "docx" => office(OfficeFormat::Docx),
        "xlsx" => office(OfficeFormat::Xlsx),
        "pptx" => office(OfficeFormat::Pptx),
        other if CODE_EXTENSIONS.contains(&other) => Some(ContentKind::PlainCodeOrDiff),
        _ => None,
    }
}
