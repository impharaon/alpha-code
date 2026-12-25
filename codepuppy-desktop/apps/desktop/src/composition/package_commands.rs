//! What the package managers of one engine are told of a shell command beside the word of that engine: what the
//! installed extensions declare (`declaredAddonCommands`), and where its fence leaves programs open to change.

use std::path::Path;

use codepuppy_contracts::storage::RawReadOutcome;
use codepuppy_engine::sidecar_wire::PackageManagerAuthorization;
use codepuppy_platform::package_managers::{EnginePackageManagers, PackageLease, ShellCommand};
use codepuppy_storage::ExtensionRuntimeSnapshotStore;
use serde_json::Value;

use crate::application::approval_desk::WriteFence;

/// Takes on what of `asked` may run outside `fence`. `None` when nothing can.
pub(super) fn authorize(
    packages: &EnginePackageManagers,
    asked: &PackageManagerAuthorization,
    extensions: &ExtensionRuntimeSnapshotStore,
    fence: Option<&WriteFence>,
) -> Option<PackageLease> {
    // Nearly every command of a shell plans nothing.
    let declared = if asked.plan.is_empty() { Vec::new() } else { declared_commands(extensions) };
    let command = ShellCommand {
        text: &asked.command,
        shell: &asked.shell,
        cwd: Path::new(&asked.cwd),
        approved: &asked.approved_commands,
        declared: &declared,
        is_open: &|real| fence.is_none_or(|fence| may_write(fence, real)),
    };
    packages.authorize(&command, asked.plan.clone()).ok()
}

/// Whether a program in `fence` may write `real`.
fn may_write(fence: &WriteFence, real: &Path) -> bool {
    let is_free = |real: &str| fence.free.iter().any(|place| place.holds(real));
    fence.writable.iter().any(|folder| real.starts_with(folder.as_str())) || real.to_str().is_none_or(is_free)
}

/// The commands the connectors that are on install an add-on with, word for word. None when it cannot be told: they
/// stay in the fence.
fn declared_commands(extensions: &ExtensionRuntimeSnapshotStore) -> Vec<Vec<String>> {
    let Ok(RawReadOutcome::Bytes(bytes)) = extensions.read() else { return Vec::new() };
    let Ok(snapshot) = serde_json::from_slice::<Value>(&bytes) else { return Vec::new() };
    let packages = snapshot.get("packages").and_then(Value::as_array).into_iter().flatten();
    let entries = packages.filter_map(|package| package.get("entries")?.as_array()).flatten();
    entries.filter_map(declared_command).collect()
}

fn declared_command(of: &Value) -> Option<Vec<String>> {
    let entry = of.get("entry")?;
    let is_on = of.get("enabled")?.as_bool()? && !of.get("tripped")?.as_bool()?;
    let is_local = entry.get("kind")? == "mcp" && entry.get("transport")? == "stdio";
    let words = entry.pointer("/setup/addon/command")?.as_array().filter(|_| is_on && is_local)?;
    let words: Option<Vec<_>> = words.iter().map(|word| word.as_str().map(str::to_owned)).collect();
    words.filter(|words| !words.is_empty())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use codepuppy_contracts::entities::CanonicalDirectory;
    use codepuppy_permissions::free_writes::OpenPlace;
    use serde_json::json;

    use super::*;

    #[test]
    fn an_extension_declares_a_command_only_while_its_connector_is_on() {
        let entry = |transport: &str, words: Value| json!({ "kind": "mcp", "transport": transport, "setup": { "addon": { "command": words } } });
        let row = |entry: Value, enabled: bool, tripped: bool| {
            declared_command(&json!({ "entry": entry, "enabled": enabled, "tripped": tripped }))
        };
        let words = vec![String::from("uvx"), String::from("a b")];
        assert_eq!(row(entry("stdio", json!(["uvx", "a b"])), true, false), Some(words));
        assert_eq!(row(entry("stdio", json!(["uvx"])), false, false), None);
        assert_eq!(row(entry("stdio", json!(["uvx"])), true, true), None);
        assert_eq!(row(entry("http", json!(["uvx"])), true, false), None);
        assert_eq!(row(entry("stdio", json!([])), true, false), None);
        assert_eq!(row(json!({ "kind": "mcp", "transport": "stdio" }), true, false), None);
    }

    #[test]
    fn a_program_of_the_project_or_of_a_place_nobody_is_asked_about_is_open() {
        let fence = WriteFence {
            revision: 0,
            writable: vec![CanonicalDirectory::new("/work").unwrap()],
            free: vec![OpenPlace::Folder("/home/.local/bin".into())],
        };
        let open = ["/work/run", "/home/.local/bin/uvx", "/opt/homebrew/bin/uvx", "/workshop/run"];
        assert_eq!(open.map(|path| may_write(&fence, Path::new(path))), [true, true, false, false]);
    }
}
