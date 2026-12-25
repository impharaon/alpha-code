//! What the connectors that work on sheets read of the office program: a file for each folder the engine has open,
//! written anew whenever something changes. Whoever calculates looks at it before, during and after the work
//! (`packages/ext/resources/office-excel/codepuppy_office/recalculate.py`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use codepuppy_contracts::entities::EngineGeneration;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_engine::sidecar_wire::{DocumentPlace, DocumentRuntimeState};
use codepuppy_platform::own_files;
use serde_json::{Value, json};

use super::{DocumentKit, own_folder, put, put_json, said, text};

/// The folder with those of every engine, below that of the documents.
pub(super) const HOSTS: &str = "python-host";
const HOST: &str = "host.json";
/// What a calculation puts the folder for its own fonts at.
const CACHE_OF_THE_JOB: &str = "{{JOB_FONT_CACHE}}";
/// Fonts a document names that no Mac has, and those of the installation that stand in for them, for whole texts and
/// never for single letters.
const FONTS: [(&str, &str); 6] = [
    ("宋体", "Noto Serif SC"),
    ("SimSun", "Noto Serif SC"),
    ("黑体", "Noto Sans SC"),
    ("SimHei", "Noto Sans SC"),
    ("微软雅黑", "Noto Sans SC"),
    ("Microsoft YaHei", "Noto Sans SC"),
];
const FONT_FOLDERS: [&str; 3] = ["/System/Library/Fonts", "/System/Library/Fonts/Supplemental", "/Library/Fonts"];
/// The library with the one program of the application that the office program runs. Those in documents stay shut.
const LIBRARIES: &str = r#"<?xml version="1.0"?><library:libraries xmlns:library="http://openoffice.org/2000/library" xmlns:xlink="http://www.w3.org/1999/xlink"><library:library library:name="Standard" library:link="false"/></library:libraries>"#;
const LIBRARY: &str = r#"<?xml version="1.0"?><library:library xmlns:library="http://openoffice.org/2000/library" library:name="Standard" library:readonly="false" library:passwordprotected="false"><library:element library:name="Module1"/></library:library>"#;

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

/// The files of a folder, written one by one, each with the digest of its content.
struct Written<'a> {
    folder: &'a Path,
    digests: BTreeMap<&'static str, String>,
}

impl Written<'_> {
    fn write(&mut self, name: &'static str, bytes: &[u8]) -> Result<(), String> {
        let (folders, file) = name.rsplit_once('/').unwrap_or(("", name));
        let folders = folders.split('/').filter(|part| !part.is_empty());
        let folder =
            folders.into_iter().try_fold(self.folder.to_path_buf(), |folder, part| own_folder(&folder, part))?;
        put(&folder, file, bytes)?;
        self.digests.insert(name, Sha256Digest::hash_bytes(bytes).to_hex());
        Ok(())
    }
}

/// Settings of the office program for one piece of work, in the empty `folder`: they are nobody else's, no program in
/// a document runs, nothing is fetched and no newer version is looked for. Its fonts are kept in `cache`.
fn prepare(kit: &DocumentKit, folder: &Path, cache: &str) -> Result<BTreeMap<&'static str, String>, String> {
    let property = |name: &str, kind: &str, value: &str| {
        format!(r#"<prop oor:name="{name}" oor:type="xs:{kind}"><value>{}</value></prop>"#, escaped(value))
    };
    let item =
        |path: &str, content: &str| format!(r#"<item oor:path="/org.openoffice.Office.{path}">{content}</item>"#);
    let pairs = FONTS.iter().enumerate().map(|(at, (font, stand_in))| {
        let pair = property("ReplaceFont", "string", font) + &property("SubstituteFont", "string", stand_in);
        let when = property("Always", "boolean", "false") + &property("OnScreenOnly", "boolean", "false");
        format!(r#"<node oor:name="_{at}" oor:op="replace">{pair}{when}</node>"#)
    });
    let fonts = format!(r#"<node oor:name="FontPairs">{}</node>"#, pairs.collect::<String>());
    let looks = property("AutoCheckEnabled", "boolean", "false") + &property("AutoDownloadEnabled", "boolean", "false");
    let settings = [
        item("Common/Font/Substitution", &(property("Replacement", "boolean", "true") + &fonts)),
        item("Common/Security/Scripting", &property("MacroSecurityLevel", "int", "3")),
        item("Writer/Content/Update", &property("Link", "int", "2")),
        item("Calc/Content/Update", &property("Link", "int", "1")),
        item("Jobs/Jobs/UpdateCheck/Arguments", &looks),
        item("Update/Update", &property("Enabled", "boolean", "false")),
    ];
    let settings = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><oor:items xmlns:oor="http://openoffice.org/2001/registry" xmlns:xs="http://www.w3.org/2001/XMLSchema">{}</oor:items>"#,
        settings.concat(),
    );
    let of_the_user = kit.home.join("Library/Fonts");
    let folders = [text(&kit.assets.join("fonts"))?].into_iter();
    let folders = folders.chain(FONT_FOLDERS.map(str::to_owned)).chain([text(&of_the_user)?]);
    let folders: String = folders.map(|folder| format!("<dir>{}</dir>", escaped(&folder))).collect();
    let stand_ins = FONTS.iter().map(|(font, stand_in)| {
        let prefer = format!("<prefer><family>{}</family></prefer>", escaped(stand_in));
        format!(r#"<alias binding="strong"><family>{}</family>{prefer}</alias>"#, escaped(font))
    });
    let fonts = format!(
        r#"<?xml version="1.0"?><!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd"><fontconfig>{folders}<cachedir>{}</cachedir>{}</fontconfig>"#,
        escaped(cache),
        stand_ins.collect::<String>(),
    );
    let mut written = Written { folder, digests: BTreeMap::new() };
    written.write("profile/user/registrymodifications.xcu", settings.as_bytes())?;
    written.write("fonts.conf", fonts.as_bytes())?;
    own_folder(folder, "font-cache")?;
    Ok(written.digests)
}

/// The same for the work in `folder` alone.
pub(super) fn prepare_job(kit: &DocumentKit, folder: &Path) -> Result<(), String> {
    prepare(kit, folder, &text(&folder.join("font-cache"))?).map(drop)
}

/// The file for one folder the engine has open.
pub(super) struct Projection {
    folder: PathBuf,
    /// What every version of it says.
    identity: Value,
    /// What it says while it counts.
    active: Value,
    sequence: u64,
}

impl Projection {
    /// Writes the first version for `location`, which the engine opened under the name `registration`, below the
    /// folder `engine` of its own.
    pub fn new(
        kit: &DocumentKit,
        engine: &Path,
        generation: EngineGeneration,
        registration: &str,
        location: &DocumentPlace,
        office: &DocumentRuntimeState,
    ) -> Result<Self, String> {
        let folder = own_folder(engine, registration)?;
        let configuration = own_folder(&folder, "configuration")?;
        let digests = prepare(kit, &configuration, CACHE_OF_THE_JOB)?;
        let mut written = Written { folder: &configuration, digests };
        let calculates = own_files::read(&kit.scripts.join("recalculate.xba")).map_err(said)?;
        written.write("profile/user/basic/script.xlc", LIBRARIES.as_bytes())?;
        written.write("profile/user/basic/Standard/script.xlb", LIBRARY.as_bytes())?;
        written.write("profile/user/basic/Standard/Module1.xba", &calculates)?;
        let files: Vec<_> = written.digests.iter().collect();
        let files = serde_json::to_vec(&files).map_err(|error| error.to_string())?;
        let mut projection = Self {
            identity: json!({
                "schemaVersion": 1,
                "sidecarGeneration": generation.get(),
                "registrationId": registration,
                "location": location,
            }),
            active: json!({
                "status": "active",
                "pinId": kit.office.id,
                "pinSha256": kit.office.sha256,
                "jobs": {
                    "root": text(&own_folder(&folder, "jobs")?)?,
                    "profileSeed": text(&configuration.join("profile"))?,
                    "fontconfigTemplate": text(&configuration.join("fonts.conf"))?,
                    "configurationSha256": Sha256Digest::hash_bytes(&files).to_hex(),
                    "timeoutMs": 180_000,
                },
            }),
            folder,
            sequence: 0,
        };
        projection.publish(office)?;
        Ok(projection)
    }

    pub fn file(&self) -> Result<String, String> {
        text(&self.folder.join(HOST))
    }

    /// The office program is `office` now.
    pub fn publish(&mut self, office: &DocumentRuntimeState) -> Result<(), String> {
        self.active["runtime"] = serde_json::to_value(office).map_err(|error| error.to_string())?;
        let says = self.active.clone();
        self.say(says)
    }

    /// The engine has the folder open no more: whoever still calculates there stops.
    pub fn invalidate(&mut self) {
        self.say(json!({ "status": "invalidated", "reason": "location-disposed" })).ok();
    }

    fn say(&mut self, says: Value) -> Result<(), String> {
        let mut whole = self.identity.clone();
        whole["sequence"] = json!(self.sequence);
        if let (Value::Object(whole), Value::Object(says)) = (&mut whole, says) {
            whole.extend(says);
        }
        put_json(&self.folder, HOST, &whole)?;
        self.sequence += 1;
        Ok(())
    }
}
