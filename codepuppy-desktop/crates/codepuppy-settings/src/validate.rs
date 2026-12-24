//! Strict `CodePuppySettings` rules, mirroring `decodeSettings` in
//! `packages/ui-mac/src/main/settings-adapters.ts`. Lengths are counted in UTF-16 code units,
//! as the reference counts `String.length`.

use std::collections::BTreeMap;
use std::ops::RangeInclusive;

use codepuppy_contracts::session::PromptDelivery;
use codepuppy_contracts::settings::{
    AppearanceSettings, CodePuppySettings, ColorScheme, GeneralSettings, MemorySettings, ModelSettings,
    NotificationSettings, PermissionSettings, SoundSettings, TitlebarPosition,
};
use serde_json::{Map, Value};

pub const FONT_SIZE: RangeInclusive<u32> = 8..=72;
/// `MEMORY_CONTEXT_MAX_ITEMS` caps the upper bound.
pub const MEMORY_MAX_ITEMS: RangeInclusive<u32> = 1..=40;
const MAX_MODEL_REF_UNITS: usize = 300;
const MAX_FONT_UNITS: usize = 256;
const MAX_KEYBINDS: usize = 1_000;
const MAX_KEYBIND_UNITS: usize = 256;
const MAX_SOUND_ID_UNITS: usize = 64;
const MAX_BUNDLE_ID_UNITS: usize = 255;
const UNSAFE_KEYS: [&str; 3] = ["__proto__", "prototype", "constructor"];

const GROUPS: [&str; 8] =
    ["general", "appearance", "keybinds", "permissions", "memory", "models", "notifications", "sounds"];
const GENERAL_BOOLEANS: [&str; 12] = [
    "autoSave",
    "releaseNotes",
    "showFileTree",
    "showNavigation",
    "showSearch",
    "showStatus",
    "showTerminal",
    "showReasoningSummaries",
    "shellToolPartsExpanded",
    "editToolPartsExpanded",
    "showSessionProgressBar",
    "showCustomAgents",
];
/// Upstream layout flags the reference accepts but the native document does not carry.
const GENERAL_LEGACY_FLAGS: [&str; 3] = ["newLayoutDesigns", "layoutTransitionEligible", "newInterfaceNoticeDismissed"];
const GENERAL_OTHERS: [&str; 4] = ["followup", "openFilesWith", "mobileTitlebarPosition", "shouldDisplayTabsToast"];

/// The first field that breaks a rule, named by its camelCase document path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("settings field `{field}` is invalid")]
pub struct InvalidSetting {
    pub field: &'static str,
}

const fn invalid(field: &'static str) -> InvalidSetting {
    InvalidSetting { field }
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// JavaScript `\s`: Unicode white space plus BOM, without NEL.
fn js_space(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

/// `^[^/\s]+\/\S+$`: a provider without slashes, a slash, then a model id; no white space,
/// no control character and no trailing slash.
fn model_ref_shape(text: &str) -> bool {
    text.split_once('/').is_some_and(|(provider, model)| {
        !provider.is_empty()
            && !model.is_empty()
            && !model.ends_with('/')
            && !text.chars().any(|c| js_space(c) || c.is_control())
    })
}

fn sound_id_shape(text: &str) -> bool {
    !text.is_empty()
        && units(text) <= MAX_SOUND_ID_UNITS
        && text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Reverse-DNS application bundle identifier (`com.vendor.App`).
fn bundle_id_shape(text: &str) -> bool {
    units(text) <= MAX_BUNDLE_ID_UNITS
        && text.contains('.')
        && text
            .split('.')
            .all(|segment| !segment.is_empty() && segment.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

fn keybind_key_ok(key: &str) -> bool {
    !key.is_empty()
        && !key.chars().any(char::is_control)
        && !UNSAFE_KEYS.contains(&key)
        && units(key) <= MAX_KEYBIND_UNITS
}

fn keybind_binding_ok(binding: &str) -> bool {
    !binding.chars().any(char::is_control) && units(binding) <= MAX_KEYBIND_UNITS
}

/// Value rules every committed `ui` section satisfies.
pub fn validate_ui(settings: &CodePuppySettings) -> Result<(), InvalidSetting> {
    let general = &settings.general;
    if !general.open_files_with.is_empty() && !bundle_id_shape(&general.open_files_with) {
        return Err(invalid("general.openFilesWith"));
    }
    let appearance = &settings.appearance;
    if !FONT_SIZE.contains(&appearance.font_size) {
        return Err(invalid("appearance.fontSize"));
    }
    for (font, field) in [
        (&appearance.mono, "appearance.mono"),
        (&appearance.sans, "appearance.sans"),
        (&appearance.terminal, "appearance.terminal"),
    ] {
        if units(font) > MAX_FONT_UNITS {
            return Err(invalid(field));
        }
    }
    if settings.keybinds.len() > MAX_KEYBINDS
        || !settings.keybinds.iter().all(|(key, binding)| keybind_key_ok(key) && keybind_binding_ok(binding))
    {
        return Err(invalid("keybinds"));
    }
    if !MEMORY_MAX_ITEMS.contains(&settings.memory.max_items) {
        return Err(invalid("memory.maxItems"));
    }
    let new_chat = &settings.models.new_chat;
    if !new_chat.is_empty() && (units(new_chat) > MAX_MODEL_REF_UNITS || !model_ref_shape(new_chat)) {
        return Err(invalid("models.newChat"));
    }
    let sounds = &settings.sounds;
    for (id, field) in [
        (&sounds.agent, "sounds.agent"),
        (&sounds.permissions, "sounds.permissions"),
        (&sounds.errors, "sounds.errors"),
    ] {
        if !sound_id_shape(id) {
            return Err(invalid(field));
        }
    }
    Ok(())
}

/// Applies the values the domain pins regardless of input (#1476: the tabs promo stays off).
pub fn normalize_ui(mut settings: CodePuppySettings) -> CodePuppySettings {
    settings.general.should_display_tabs_toast = false;
    settings
}

/// Normalizes then validates a candidate value.
pub fn checked_ui(settings: CodePuppySettings) -> Result<CodePuppySettings, InvalidSetting> {
    let settings = normalize_ui(settings);
    validate_ui(&settings)?;
    Ok(settings)
}

struct Fields<'a> {
    map: &'a Map<String, Value>,
    group: &'static str,
}

impl<'a> Fields<'a> {
    fn get(&self, key: &str) -> Option<&'a Value> {
        self.map.get(key)
    }

    fn boolean(&self, key: &str, fallback: bool, field: &'static str) -> Result<bool, InvalidSetting> {
        match self.get(key) {
            None => Ok(fallback),
            Some(Value::Bool(value)) => Ok(*value),
            Some(_) => Err(invalid(field)),
        }
    }

    fn string(&self, key: &str, fallback: &str, field: &'static str) -> Result<String, InvalidSetting> {
        match self.get(key) {
            None => Ok(fallback.to_owned()),
            Some(Value::String(value)) => Ok(value.clone()),
            Some(_) => Err(invalid(field)),
        }
    }

    /// A safe integer (`14` or `14.0`); out-of-range values fail the later range check.
    fn integer(&self, key: &str, fallback: u32, field: &'static str) -> Result<u32, InvalidSetting> {
        let Some(value) = self.get(key) else { return Ok(fallback) };
        let Value::Number(number) = value else { return Err(invalid(field)) };
        // Values outside u32 saturate; every accepted range lies strictly inside it.
        let whole = number
            .as_u64()
            .map(|whole| u32::try_from(whole).unwrap_or(u32::MAX))
            .or_else(|| number.as_i64().map(|_| 0))
            .or_else(|| {
                number
                    .as_f64()
                    .filter(|float| float.fract() == 0.0)
                    .map(|float| float.clamp(0.0, f64::from(u32::MAX)) as u32)
            });
        whole.ok_or(invalid(field))
    }

    fn allow_only(&self, allowed: &[&str]) -> Result<(), InvalidSetting> {
        if self.map.keys().all(|key| allowed.contains(&key.as_str())) { Ok(()) } else { Err(invalid(self.group)) }
    }
}

fn group<'a>(
    root: &'a Map<String, Value>,
    key: &'static str,
    empty: &'a Map<String, Value>,
) -> Result<Fields<'a>, InvalidSetting> {
    match root.get(key) {
        None => Ok(Fields { map: empty, group: key }),
        Some(Value::Object(map)) => Ok(Fields { map, group: key }),
        Some(_) => Err(invalid(key)),
    }
}

fn decode_general(fields: &Fields<'_>, defaults: &GeneralSettings) -> Result<GeneralSettings, InvalidSetting> {
    let allowed: Vec<&str> =
        GENERAL_BOOLEANS.iter().chain(&GENERAL_LEGACY_FLAGS).chain(&GENERAL_OTHERS).copied().collect();
    fields.allow_only(&allowed)?;
    for flag in GENERAL_LEGACY_FLAGS.iter().chain(["shouldDisplayTabsToast"].iter()) {
        if fields.get(flag).is_some_and(|value| !value.is_boolean()) {
            return Err(invalid("general"));
        }
    }
    let followup = match fields.get("followup") {
        None => defaults.followup,
        Some(Value::String(text)) if text == "queue" => PromptDelivery::Queue,
        Some(Value::String(text)) if text == "steer" => PromptDelivery::Steer,
        Some(_) => return Err(invalid("general.followup")),
    };
    let mobile_titlebar_position = match fields.get("mobileTitlebarPosition") {
        None => defaults.mobile_titlebar_position,
        Some(Value::String(text)) if text == "top" => TitlebarPosition::Top,
        Some(Value::String(text)) if text == "bottom" => TitlebarPosition::Bottom,
        Some(_) => return Err(invalid("general.mobileTitlebarPosition")),
    };
    Ok(GeneralSettings {
        auto_save: fields.boolean("autoSave", defaults.auto_save, "general.autoSave")?,
        release_notes: fields.boolean("releaseNotes", defaults.release_notes, "general.releaseNotes")?,
        followup,
        show_file_tree: fields.boolean("showFileTree", defaults.show_file_tree, "general.showFileTree")?,
        show_navigation: fields.boolean("showNavigation", defaults.show_navigation, "general.showNavigation")?,
        show_search: fields.boolean("showSearch", defaults.show_search, "general.showSearch")?,
        show_status: fields.boolean("showStatus", defaults.show_status, "general.showStatus")?,
        show_terminal: fields.boolean("showTerminal", defaults.show_terminal, "general.showTerminal")?,
        show_reasoning_summaries: fields.boolean(
            "showReasoningSummaries",
            defaults.show_reasoning_summaries,
            "general.showReasoningSummaries",
        )?,
        shell_tool_parts_expanded: fields.boolean(
            "shellToolPartsExpanded",
            defaults.shell_tool_parts_expanded,
            "general.shellToolPartsExpanded",
        )?,
        edit_tool_parts_expanded: fields.boolean(
            "editToolPartsExpanded",
            defaults.edit_tool_parts_expanded,
            "general.editToolPartsExpanded",
        )?,
        show_session_progress_bar: fields.boolean(
            "showSessionProgressBar",
            defaults.show_session_progress_bar,
            "general.showSessionProgressBar",
        )?,
        show_custom_agents: fields.boolean(
            "showCustomAgents",
            defaults.show_custom_agents,
            "general.showCustomAgents",
        )?,
        open_files_with: fields.string("openFilesWith", &defaults.open_files_with, "general.openFilesWith")?,
        mobile_titlebar_position,
        should_display_tabs_toast: false,
    })
}

fn decode_appearance(fields: &Fields<'_>, defaults: &AppearanceSettings) -> Result<AppearanceSettings, InvalidSetting> {
    fields.allow_only(&["fontSize", "mono", "sans", "terminal", "colorScheme"])?;
    let color_scheme = match fields.get("colorScheme") {
        None => defaults.color_scheme,
        Some(Value::String(text)) if text == "system" => ColorScheme::System,
        Some(Value::String(text)) if text == "light" => ColorScheme::Light,
        Some(Value::String(text)) if text == "dark" => ColorScheme::Dark,
        Some(_) => return Err(invalid("appearance.colorScheme")),
    };
    Ok(AppearanceSettings {
        font_size: fields.integer("fontSize", defaults.font_size, "appearance.fontSize")?,
        mono: fields.string("mono", &defaults.mono, "appearance.mono")?,
        sans: fields.string("sans", &defaults.sans, "appearance.sans")?,
        terminal: fields.string("terminal", &defaults.terminal, "appearance.terminal")?,
        color_scheme,
    })
}

fn decode_keybinds(fields: &Fields<'_>) -> Result<BTreeMap<String, String>, InvalidSetting> {
    fields
        .map
        .iter()
        .map(|(key, binding)| match binding {
            Value::String(text) => Ok((key.clone(), text.clone())),
            _ => Err(invalid("keybinds")),
        })
        .collect()
}

fn decode_sounds(fields: &Fields<'_>, defaults: &SoundSettings) -> Result<SoundSettings, InvalidSetting> {
    fields.allow_only(&["agentEnabled", "agent", "permissionsEnabled", "permissions", "errorsEnabled", "errors"])?;
    Ok(SoundSettings {
        agent_enabled: fields.boolean("agentEnabled", defaults.agent_enabled, "sounds.agentEnabled")?,
        agent: fields.string("agent", &defaults.agent, "sounds.agent")?,
        permissions_enabled: fields.boolean(
            "permissionsEnabled",
            defaults.permissions_enabled,
            "sounds.permissionsEnabled",
        )?,
        permissions: fields.string("permissions", &defaults.permissions, "sounds.permissions")?,
        errors_enabled: fields.boolean("errorsEnabled", defaults.errors_enabled, "sounds.errorsEnabled")?,
        errors: fields.string("errors", &defaults.errors, "sounds.errors")?,
    })
}

/// Decodes a stored `ui` section: missing groups and fields take their defaults, every
/// present value must have the right type and range, unknown keys are refused.
pub fn decode_ui(value: &Value) -> Result<CodePuppySettings, InvalidSetting> {
    let Value::Object(root) = value else { return Err(invalid("ui")) };
    if !root.keys().all(|key| GROUPS.contains(&key.as_str())) {
        return Err(invalid("ui"));
    }
    let defaults = CodePuppySettings::default();
    let empty = Map::new();
    let general = decode_general(&group(root, "general", &empty)?, &defaults.general)?;
    let appearance = decode_appearance(&group(root, "appearance", &empty)?, &defaults.appearance)?;
    let keybinds = decode_keybinds(&group(root, "keybinds", &empty)?)?;
    let permissions = group(root, "permissions", &empty)?;
    permissions.allow_only(&["autoApprove"])?;
    let memory = group(root, "memory", &empty)?;
    memory.allow_only(&["inject", "maxItems"])?;
    let models = group(root, "models", &empty)?;
    models.allow_only(&["newChat"])?;
    let notifications = group(root, "notifications", &empty)?;
    notifications.allow_only(&["agent", "permissions", "errors"])?;
    let sounds = decode_sounds(&group(root, "sounds", &empty)?, &defaults.sounds)?;
    let settings = CodePuppySettings {
        general,
        appearance,
        keybinds,
        permissions: PermissionSettings {
            auto_approve: permissions.boolean(
                "autoApprove",
                defaults.permissions.auto_approve,
                "permissions.autoApprove",
            )?,
        },
        memory: MemorySettings {
            inject: memory.boolean("inject", defaults.memory.inject, "memory.inject")?,
            max_items: memory.integer("maxItems", defaults.memory.max_items, "memory.maxItems")?,
        },
        models: ModelSettings { new_chat: models.string("newChat", &defaults.models.new_chat, "models.newChat")? },
        notifications: NotificationSettings {
            agent: notifications.boolean("agent", defaults.notifications.agent, "notifications.agent")?,
            permissions: notifications.boolean(
                "permissions",
                defaults.notifications.permissions,
                "notifications.permissions",
            )?,
            errors: notifications.boolean("errors", defaults.notifications.errors, "notifications.errors")?,
        },
        sounds,
    };
    checked_ui(settings)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use serde_json::json;

    use super::*;

    fn valid() -> CodePuppySettings {
        CodePuppySettings::default()
    }

    fn field_of(settings: CodePuppySettings) -> Option<&'static str> {
        validate_ui(&settings).err().map(|error| error.field)
    }

    #[test]
    fn defaults_are_valid() {
        assert_eq!(validate_ui(&valid()), Ok(()));
    }

    #[test]
    fn font_size_accepts_8_through_72_only() {
        for size in [8, 14, 72] {
            let mut settings = valid();
            settings.appearance.font_size = size;
            assert_eq!(field_of(settings), None, "{size}");
        }
        for size in [0, 7, 73] {
            let mut settings = valid();
            settings.appearance.font_size = size;
            assert_eq!(field_of(settings), Some("appearance.fontSize"), "{size}");
        }
    }

    #[test]
    fn memory_max_items_accepts_1_through_40_only() {
        for items in [1, 5, 40] {
            let mut settings = valid();
            settings.memory.max_items = items;
            assert_eq!(field_of(settings), None);
        }
        for items in [0, 41] {
            let mut settings = valid();
            settings.memory.max_items = items;
            assert_eq!(field_of(settings), Some("memory.maxItems"));
        }
    }

    #[test]
    fn new_chat_is_empty_or_provider_slash_model() {
        for model in ["", "codepuppy/claude-fable-5", "openrouter-byok/anthropic/claude"] {
            let mut settings = valid();
            settings.models.new_chat = model.into();
            assert_eq!(field_of(settings), None, "{model}");
        }
        let too_long = format!("p/{}", "m".repeat(299));
        for model in
            ["claude", "/claude", "codepuppy/", "code puppy/x", "a/b\u{3000}c", "a/b/", "a/b\u{1}c", too_long.as_str()]
        {
            let mut settings = valid();
            settings.models.new_chat = model.into();
            assert_eq!(field_of(settings), Some("models.newChat"), "{model}");
        }
        let mut at_limit = valid();
        at_limit.models.new_chat = format!("p/{}", "m".repeat(298));
        assert_eq!(field_of(at_limit), None);
    }

    #[test]
    fn sound_ids_are_lowercase_words() {
        for id in ["", "Nope", "nope 3", "nope_3", &"a".repeat(65)] {
            let mut settings = valid();
            settings.sounds.errors = id.into();
            assert_eq!(field_of(settings), Some("sounds.errors"), "{id}");
        }
    }

    #[test]
    fn keybinds_refuse_unsafe_keys_and_oversized_entries() {
        let mut unsafe_key = valid();
        unsafe_key.keybinds.insert("constructor".into(), "cmd+k".into());
        assert_eq!(field_of(unsafe_key), Some("keybinds"));
        let mut long_binding = valid();
        long_binding.keybinds.insert("palette".into(), "k".repeat(257));
        assert_eq!(field_of(long_binding), Some("keybinds"));
        let mut too_many = valid();
        too_many.keybinds = (0..1_001).map(|index| (format!("k{index}"), "x".into())).collect();
        assert_eq!(field_of(too_many), Some("keybinds"));
        for (key, binding) in [("", "cmd+k"), ("pal\u{0}ette", "cmd+k"), ("palette", "cmd+\nk")] {
            let mut settings = valid();
            settings.keybinds.insert(key.into(), binding.into());
            assert_eq!(field_of(settings), Some("keybinds"), "{key:?} {binding:?}");
        }
        let mut unbound = valid();
        unbound.keybinds.insert("palette".into(), String::new());
        assert_eq!(field_of(unbound), None, "an empty binding means unbound");
    }

    #[test]
    fn every_group_of_a_stored_ui_is_checked() {
        let cases = [
            (json!({ "general": { "autoSave": 1 } }), "general.autoSave"),
            (json!({ "appearance": { "fontSize": 7 } }), "appearance.fontSize"),
            (json!({ "keybinds": { "": "cmd+k" } }), "keybinds"),
            (json!({ "permissions": { "autoApprove": "yes" } }), "permissions.autoApprove"),
            (json!({ "memory": { "maxItems": 0 } }), "memory.maxItems"),
            (json!({ "memory": { "inject": "on" } }), "memory.inject"),
            (json!({ "models": { "newChat": "a/b/" } }), "models.newChat"),
            (json!({ "notifications": { "agent": null } }), "notifications.agent"),
            (json!({ "sounds": { "errors": "nope\t03" } }), "sounds.errors"),
        ];
        for (value, field) in cases {
            assert_eq!(decode_ui(&value).err().map(|error| error.field), Some(field), "{value}");
        }
    }

    #[test]
    fn fonts_and_editor_ids_are_bounded() {
        let mut font = valid();
        font.appearance.mono = "f".repeat(257);
        assert_eq!(field_of(font), Some("appearance.mono"));
        for editor in ["com.microsoft.VSCode", "com.todesktop.230313mzl4w4u92", "dev.zed.Zed"] {
            let mut settings = valid();
            settings.general.open_files_with = editor.into();
            assert_eq!(field_of(settings), None, "{editor}");
        }
        for editor in ["Visual Studio Code", "VSCode", "com..x"] {
            let mut settings = valid();
            settings.general.open_files_with = editor.into();
            assert_eq!(field_of(settings), Some("general.openFilesWith"), "{editor}");
        }
    }

    #[test]
    fn partial_sections_take_defaults_and_the_tabs_promo_is_pinned_off() {
        let decoded = decode_ui(&json!({
            "general": { "newLayoutDesigns": true, "showCustomAgents": true, "shouldDisplayTabsToast": true }
        }))
        .unwrap();
        let mut expected = valid();
        expected.general.show_custom_agents = true;
        assert_eq!(decoded, expected);
        assert!(!decoded.general.should_display_tabs_toast);
        assert_eq!(decode_ui(&json!({})).unwrap(), valid());
        assert_eq!(decode_ui(&json!({ "appearance": { "fontSize": 16.0 } })).unwrap().appearance.font_size, 16);
    }

    #[test]
    fn stored_values_with_wrong_types_ranges_or_unknown_keys_are_refused() {
        let cases = [
            (json!([]), "ui"),
            (json!({ "secret": "must-not-become-a-setting" }), "ui"),
            (json!({ "appearance": { "fontSize": "14" } }), "appearance.fontSize"),
            (json!({ "appearance": { "fontSize": 99 } }), "appearance.fontSize"),
            (json!({ "appearance": { "fontSize": 14.5 } }), "appearance.fontSize"),
            (json!({ "appearance": { "fontSize": -3 } }), "appearance.fontSize"),
            (json!({ "appearance": { "colorScheme": "sepia" } }), "appearance.colorScheme"),
            (json!({ "appearance": { "colorScheme": "Dark" } }), "appearance.colorScheme"),
            (json!({ "appearance": { "colorScheme": null } }), "appearance.colorScheme"),
            (json!({ "appearance": { "theme": "dark" } }), "appearance"),
            (json!({ "memory": { "inject": true, "maxItems": 41 } }), "memory.maxItems"),
            (json!({ "memory": { "maxItems": null } }), "memory.maxItems"),
            (json!({ "models": { "newChat": "claude" } }), "models.newChat"),
            (json!({ "models": { "newChat": "", "extra": true } }), "models"),
            (json!({ "general": { "followup": "later" } }), "general.followup"),
            (json!({ "general": { "showSearch": "/Users/alice/secret" } }), "general.showSearch"),
            (json!({ "general": { "mobileTitlebarPosition": "left" } }), "general.mobileTitlebarPosition"),
            (json!({ "general": { "newLayoutDesigns": "yes" } }), "general"),
            (json!({ "notifications": { "errors": "yes" } }), "notifications.errors"),
            (json!({ "sounds": { "agent": "Bad Id" } }), "sounds.agent"),
            (json!({ "keybinds": { "palette": 3 } }), "keybinds"),
            (json!({ "keybinds": "cmd+k" }), "keybinds"),
        ];
        for (value, field) in cases {
            assert_eq!(decode_ui(&value).err().map(|error| error.field), Some(field), "{value}");
        }
    }
}
