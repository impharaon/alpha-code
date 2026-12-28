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

/// Recordings and films, and the pictures a page shows as they are: they move, are drawn, or are not decoded here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaFormat {
    Mp3,
    M4a,
    Aac,
    Wav,
    Ogg,
    Opus,
    Flac,
    Mp4,
    Mov,
    Webm,
    Ogv,
    Gif,
    Svg,
    Avif,
}

impl MediaFormat {
    pub const ALL: [Self; 14] = [
        Self::Mp3,
        Self::M4a,
        Self::Aac,
        Self::Wav,
        Self::Ogg,
        Self::Opus,
        Self::Flac,
        Self::Mp4,
        Self::Mov,
        Self::Webm,
        Self::Ogv,
        Self::Gif,
        Self::Svg,
        Self::Avif,
    ];

    /// The extension of its files.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::M4a => "m4a",
            Self::Aac => "aac",
            Self::Wav => "wav",
            Self::Ogg => "ogg",
            Self::Opus => "opus",
            Self::Flac => "flac",
            Self::Mp4 => "mp4",
            Self::Mov => "mov",
            Self::Webm => "webm",
            Self::Ogv => "ogv",
            Self::Gif => "gif",
            Self::Svg => "svg",
            Self::Avif => "avif",
        }
    }

    /// What a page is told it is.
    pub const fn media_type(self) -> &'static str {
        match self {
            Self::Mp3 => "audio/mpeg",
            Self::M4a => "audio/mp4",
            Self::Aac => "audio/aac",
            Self::Wav => "audio/wav",
            Self::Ogg | Self::Opus => "audio/ogg",
            Self::Flac => "audio/flac",
            Self::Mp4 => "video/mp4",
            Self::Mov => "video/quicktime",
            Self::Webm => "video/webm",
            Self::Ogv => "video/ogg",
            Self::Gif => "image/gif",
            Self::Svg => "image/svg+xml",
            Self::Avif => "image/avif",
        }
    }

    pub const fn is_picture(self) -> bool {
        matches!(self, Self::Gif | Self::Svg | Self::Avif)
    }

    pub const fn is_film(self) -> bool {
        matches!(self, Self::Mp4 | Self::Mov | Self::Webm | Self::Ogv)
    }

    /// The recording or film whose files end with `extension` (`features/preview/media.ts` in the released client).
    fn of_extension(extension: &str) -> Option<Self> {
        match extension {
            "oga" => Some(Self::Ogg),
            "m4v" => Some(Self::Mp4),
            other => Self::ALL.into_iter().find(|format| format.name() == other && !format.is_picture()),
        }
    }

    /// The recording or film a media type names.
    fn of_media_type(essence: &str) -> Option<Self> {
        match essence {
            "audio/mp3" => Some(Self::Mp3),
            "audio/m4a" | "audio/x-m4a" => Some(Self::M4a),
            "audio/x-wav" | "audio/wave" | "audio/vnd.wave" => Some(Self::Wav),
            "audio/opus" => Some(Self::Opus),
            "audio/x-flac" => Some(Self::Flac),
            "video/x-m4v" => Some(Self::Mp4),
            other => Self::ALL.into_iter().find(|format| format.media_type() == other && !format.is_picture()),
        }
    }
}

/// What the preview sandbox shows by a page of the application or a view of the system, and not as the page the
/// document is itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PageFormat {
    Office(OfficeFormat),
    Media(MediaFormat),
}

impl PageFormat {
    pub fn all() -> impl Iterator<Item = Self> {
        OfficeFormat::ALL.into_iter().map(Self::Office).chain(MediaFormat::ALL.into_iter().map(Self::Media))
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
    OfficeDocument {
        format: OfficeFormat,
    },
    /// A recording or a film.
    Recording {
        format: MediaFormat,
    },
    SandboxedHtml,
    RichBlock {
        kind: RichBlockKind,
    },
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
    /// Played by a page of the application in the preview sandbox, where there is one that does.
    Player,
    /// Hosted in the isolated web surface of this profile.
    Web(WebSurfaceProfile),
}

impl ContentKind {
    pub const fn carrier(self) -> Carrier {
        match self {
            Self::PlainCodeOrDiff | Self::MarkdownDoc | Self::ImageMedia => Carrier::Native,
            Self::OfficeDocument { .. } => Carrier::OfficePages,
            Self::Recording { .. } => Carrier::Player,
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

/// How a text is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextForm {
    Lines,
    /// The rows of a table, divided by this letter where the file says by which.
    Table(Option<char>),
    Json,
}

impl TextForm {
    /// The form of a text of which this is known, from the first of it that tells one.
    pub fn of(facts: &ContentFacts) -> Self {
        let types = [facts.detected_media_type.as_deref(), facts.claimed_media_type.as_deref()];
        let by_type = types.into_iter().flatten().find_map(|media_type| {
            let essence = media_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
            match essence.as_str() {
                "text/csv" | "application/csv" => Some(Self::Table(None)),
                "text/tab-separated-values" => Some(Self::Table(Some('\t'))),
                "application/json" | "text/json" => Some(Self::Json),
                other => other.ends_with("+json").then_some(Self::Json),
            }
        });
        by_type.unwrap_or_else(|| {
            let ending = facts.name.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase());
            match ending.as_deref() {
                Some("csv") => Self::Table(None),
                Some("tsv" | "tab") => Self::Table(Some('\t')),
                Some("json" | "geojson") => Self::Json,
                _ => Self::Lines,
            }
        })
    }
}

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
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/svg+xml" | "image/avif" => {
            Some(ContentKind::ImageMedia)
        }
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
        _ => MediaFormat::of_media_type(&essence).map(|format| ContentKind::Recording { format }),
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
/// picture, a recording, a table or prose, and no source or setting.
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
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "avif" => Some(ContentKind::ImageMedia),
        "pdf" => office(OfficeFormat::Pdf),
        "docx" => office(OfficeFormat::Docx),
        "xlsx" => office(OfficeFormat::Xlsx),
        "pptx" => office(OfficeFormat::Pptx),
        other if CODE_EXTENSIONS.contains(&other) => Some(ContentKind::PlainCodeOrDiff),
        other => MediaFormat::of_extension(other).map(|format| ContentKind::Recording { format }),
    }
}
