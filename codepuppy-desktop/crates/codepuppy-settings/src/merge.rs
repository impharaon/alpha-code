//! Field-level three-way rebase of a stale `ui` submission onto the current authority.
//!
//! A leaf is a scalar preference (`general.followup`) or one keybind (`keybinds.<command>`).
//! The submission rebases when every leaf it changed relative to its base was left alone by
//! the concurrent commit, or was changed there to the same value.

use std::collections::BTreeMap;

use codepuppy_contracts::settings::CodePuppySettings;
use serde_json::{Map, Value};

type Path = Vec<String>;

fn collect(value: &Value, prefix: &mut Path, out: &mut BTreeMap<Path, Value>) {
    match value {
        Value::Object(map) => {
            for (key, child) in map {
                prefix.push(key.clone());
                collect(child, prefix, out);
                prefix.pop();
            }
        }
        leaf => {
            out.insert(prefix.clone(), leaf.clone());
        }
    }
}

fn leaves(settings: &CodePuppySettings) -> Option<BTreeMap<Path, Value>> {
    let value = serde_json::to_value(settings).ok()?;
    let mut out = BTreeMap::new();
    collect(&value, &mut Vec::new(), &mut out);
    Some(out)
}

/// Leaves that differ between `from` and `to`, with their value in `to` (`None` = removed).
fn changes(from: &BTreeMap<Path, Value>, to: &BTreeMap<Path, Value>) -> BTreeMap<Path, Option<Value>> {
    from.keys()
        .chain(to.keys())
        .filter(|path| from.get(*path) != to.get(*path))
        .map(|path| (path.clone(), to.get(path).cloned()))
        .collect()
}

fn apply(target: &mut Value, path: &[String], leaf: Option<Value>) -> Option<()> {
    let (last, parents) = path.split_last()?;
    let mut node: &mut Map<String, Value> = target.as_object_mut()?;
    for key in parents {
        node = node.get_mut(key)?.as_object_mut()?;
    }
    match leaf {
        Some(value) => node.insert(last.clone(), value),
        None => node.remove(last),
    };
    Some(())
}

/// Rebases `candidate` (edited from `base`) onto `current`. `None` when a leaf conflicts.
pub fn rebase(
    base: &CodePuppySettings,
    candidate: &CodePuppySettings,
    current: &CodePuppySettings,
) -> Option<CodePuppySettings> {
    let base_leaves = leaves(base)?;
    let ours = changes(&base_leaves, &leaves(candidate)?);
    let theirs = changes(&base_leaves, &leaves(current)?);
    if ours.iter().any(|(path, value)| theirs.get(path).is_some_and(|their| their != value)) {
        return None;
    }
    let mut merged = serde_json::to_value(current).ok()?;
    for (path, value) in ours {
        apply(&mut merged, &path, value)?;
    }
    serde_json::from_value(merged).ok()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::session::PromptDelivery;

    use super::*;

    #[test]
    fn disjoint_fields_from_two_windows_both_survive() {
        let base = CodePuppySettings::default();
        let mut window_a = base.clone();
        window_a.general.followup = PromptDelivery::Steer;
        let mut window_b = base.clone();
        window_b.appearance.font_size = 16;
        let merged = rebase(&base, &window_a, &window_b).unwrap();
        assert_eq!(merged.general.followup, PromptDelivery::Steer);
        assert_eq!(merged.appearance.font_size, 16);
    }

    #[test]
    fn the_same_field_changed_differently_conflicts() {
        let base = CodePuppySettings::default();
        let mut window_a = base.clone();
        window_a.appearance.font_size = 18;
        let mut window_b = base.clone();
        window_b.appearance.font_size = 16;
        assert_eq!(rebase(&base, &window_a, &window_b), None);
    }

    #[test]
    fn converging_on_the_same_value_is_not_a_conflict() {
        let base = CodePuppySettings::default();
        let mut both = base.clone();
        both.general.show_custom_agents = true;
        assert_eq!(rebase(&base, &both, &both), Some(both));
    }

    #[test]
    fn keybinds_merge_per_command_including_removals() {
        let mut base = CodePuppySettings::default();
        base.keybinds.insert("palette".into(), "cmd+k".into());
        let mut window_a = base.clone();
        window_a.keybinds.remove("palette");
        let mut window_b = base.clone();
        window_b.keybinds.insert("terminal".into(), "cmd+j".into());
        let merged = rebase(&base, &window_a, &window_b).unwrap();
        assert_eq!(merged.keybinds.keys().collect::<Vec<_>>(), ["terminal"]);
        let mut rebound = base.clone();
        rebound.keybinds.insert("palette".into(), "cmd+p".into());
        assert_eq!(rebase(&base, &window_a, &rebound), None, "removal against a rebinding conflicts");
    }
}
