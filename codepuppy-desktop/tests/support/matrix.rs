//! What a scene of the permission matrix counted for one item, for `scripts/native-package/verify-permissions.ts`.
//! A scene says what it saw and never what it should have seen: that stands in `permission-expectations.json`,
//! where the records are made. So nothing here is asserted, and an item that is not as expected still has its facts.

use std::path::PathBuf;

use codepuppy_contracts::permissions::PermissionTier;
use serde_json::{Value, json};

/// The folder the facts go to, and the run they are of.
const FACTS: [&str; 2] = ["CODEPUPPY_PERMISSION_FACTS", "CODEPUPPY_PERMISSION_RUN"];
const ENVIRONMENT: &str = "macOS，隔离的用户目录，项目在临时文件夹之外；应用自己的引擎、Node 和沙盒；模型网关、账号服务、代理、Docker、本机应用和接收端都是替身";

pub fn name_of(tier: PermissionTier) -> &'static str {
    match tier {
        PermissionTier::ReadOnly => "read",
        PermissionTier::Ask => "ask",
        PermissionTier::Auto => "auto",
        PermissionTier::FullUnsandboxed => "unsandboxed",
    }
}

/// Notes the `facts` the scene `scene` of this program counted for `item`, and in `seen` how it looked at them.
pub fn counted(scene: &str, item: &str, [from, to]: [PermissionTier; 2], seen: &str, facts: &Value) {
    let [from, to] = [name_of(from), name_of(to)];
    let [folder, run] = FACTS.map(std::env::var_os);
    let folder = folder.map_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join("facts"), PathBuf::from);
    std::fs::create_dir_all(&folder).unwrap();
    let noted = json!({
        "item": item, "from": from, "to": to, "seen": seen, "facts": facts, "environment": ENVIRONMENT,
        "run": run.map(|run| run.into_string().unwrap()).unwrap_or_default(),
        "scene": format!("codepuppy-desktop/tests/scenarios/{}.rs::{scene}", env!("CARGO_CRATE_NAME")),
    });
    std::fs::write(folder.join(format!("{item}.{from}-{to}.json")), format!("{noted:#}\n")).unwrap();
}
