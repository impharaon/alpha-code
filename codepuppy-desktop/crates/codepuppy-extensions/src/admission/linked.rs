//! Admission of a package that is a link to a file the user owns. There is no captured tree to judge: what it runs
//! is the file as it is when the engine loads it, so the row says where that is, and the consent is bound to it.

use super::*;

/// The ledger row of the linked package `value`, whose grammar holds.
pub(super) fn admit_linked(
    input: &PackageAdmissionInput<'_>,
    manifest_json: String,
    value: &Value,
) -> Result<AdmittedLedgerPackage, InstallRefusal> {
    let (unreadable, contradicts) = (InstallRefusal::Unreadable, InstallRefusal::Contradicts);
    let text = |at: &str| value.pointer(at).and_then(Value::as_str);
    let entries = value.get("entries").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    // Only one file of code is run where it is; anything else a folder has is copied when it is installed.
    let ([entry], Some("folder"), Some("opencode-plugin"), Some(id), Some(name)) =
        (entries, text("/source/kind"), text("/entries/0/kind"), text("/entries/0/id"), text("/entries/0/sourceName"))
    else {
        return Err(unreadable("materialization"));
    };
    let source = text("/source/locator").ok_or(unreadable("source"))?;
    if text("/link/bindingId") != Some(&Sha256Digest::hash_bytes(source.as_bytes()).to_prefixed()) {
        return Err(unreadable("link"));
    }
    if text("/id") != Some(input.package_id.as_str()) {
        return Err(contradicts("packageId"));
    }
    if input.materialization != ClaimedMaterialization::Link {
        return Err(contradicts("materialization"));
    }
    let manifest_digest = Sha256Digest::hash_bytes(manifest_json.as_bytes());
    if input.manifest_digest != manifest_digest {
        return Err(contradicts("manifestDigest"));
    }
    if input.source_key != Some(source) {
        return Err(contradicts("sourceKey"));
    }
    if input.components != [ClaimedComponent { entry_id: id, kind: LedgerEntryKind::HostPlugin, runtime: None }] {
        return Err(contradicts("components"));
    }
    let is_consent = |grant: &&ClaimedGrant<'_>| {
        **grant == ClaimedGrant { capability: HOST_CODE_CAPABILITY, source_key: Some(source) }
    };
    if let Some(other) = input.grants.iter().find(|grant| !is_consent(grant)) {
        return Err(InstallRefusal::UndeclaredGrant(other.capability.to_owned()));
    }
    let is_granted = !input.grants.is_empty();
    let grant =
        AdmittedGrantRecord { capability: HOST_CODE_CAPABILITY.to_owned(), source_key: Some(source.to_owned()) };
    Ok(AdmittedLedgerPackage {
        manifest_json,
        manifest_digest,
        source_key: Some(source.to_owned()),
        components: vec![AdmittedComponentRecord {
            kind: LedgerEntryKind::HostPlugin,
            name: name.to_owned(),
            entry_id: id.to_owned(),
            component_digest: Sha256Digest::hash_bytes(
                canonical_json(&json!({ "entry": entry, "nodes": [] })).as_bytes(),
            ),
            enabled: is_granted,
            policy_resources_json: Some(canonical_json(&json!([source]))),
            runtime: None,
        }],
        grants: is_granted.then_some(grant).into_iter().collect(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::ProjectId;

    use super::*;
    use crate::project_plugin::{PLUGIN_ENTRY, ProjectPlugin};

    #[test]
    fn a_plugin_of_a_project_is_admitted_for_its_own_file_and_with_consent_to_that_alone() {
        let plugin = ProjectPlugin::new("同步 it.js", "/work/app/.codepuppy/plugins/同步 it.js");
        let definition = plugin.definition().unwrap();
        let grants = |source| vec![ClaimedGrant { capability: HOST_CODE_CAPABILITY, source_key: Some(source) }];
        let asked = PackageAdmissionInput {
            package_id: definition.id.clone(),
            target_scope: InstallScope::Project { project_id: ProjectId::new("prj_1").unwrap() },
            manifest_json: &definition.json,
            manifest_digest: definition.digest,
            materialization: ClaimedMaterialization::Link,
            source_key: Some(plugin.source()),
            components: vec![ClaimedComponent {
                entry_id: PLUGIN_ENTRY,
                kind: LedgerEntryKind::HostPlugin,
                runtime: None,
            }],
            grants: grants(plugin.source()),
        };
        let admitted = admit(&asked).unwrap();
        let held = (admitted.manifest_json.as_str(), admitted.manifest_digest, admitted.source_key.as_deref());
        assert_eq!(held, (definition.json.as_str(), definition.digest, Some(plugin.source())));
        let [component] = &admitted.components[..] else { panic!("one component") };
        assert_eq!((component.name.as_str(), component.enabled, component.runtime), ("同步 it.js", true, None));
        assert_eq!(component.policy_resources_json, Some(json!([plugin.source()]).to_string()));
        assert_eq!(admitted.grants.len(), 1);

        // Without the consent it is known and does not run.
        let refused = admit(&PackageAdmissionInput { grants: Vec::new(), ..asked.clone() }).unwrap();
        assert_eq!((refused.components[0].enabled, refused.grants.len()), (false, 0));

        let elsewhere = "/work/other/.codepuppy/plugins/同步 it.js";
        let refuses = |input: &PackageAdmissionInput<'_>, why: InstallRefusal| assert_eq!(admit(input), Err(why));
        let undeclared = InstallRefusal::UndeclaredGrant(HOST_CODE_CAPABILITY.to_owned());
        refuses(&PackageAdmissionInput { grants: grants(elsewhere), ..asked.clone() }, undeclared);
        let contradicts = InstallRefusal::Contradicts;
        refuses(&PackageAdmissionInput { source_key: Some(elsewhere), ..asked.clone() }, contradicts("sourceKey"));
        refuses(&PackageAdmissionInput { components: Vec::new(), ..asked.clone() }, contradicts("components"));
        let other = ProjectPlugin::new("同步 it.js", elsewhere).definition().unwrap();
        refuses(&PackageAdmissionInput { package_id: other.id.clone(), ..asked.clone() }, contradicts("packageId"));
        let digest = PackageAdmissionInput { manifest_digest: other.digest, ..asked.clone() };
        refuses(&digest, contradicts("manifestDigest"));
        let copy = ClaimedMaterialization::Copy { content: ContentDigest::new(definition.digest) };
        refuses(&PackageAdmissionInput { materialization: copy, ..asked.clone() }, contradicts("materialization"));

        // A binding that names another place than the source does is of no use to anybody.
        let moved = definition.json.replace("/work/app/", "/work/other/");
        let manifest_digest = Sha256Digest::hash_bytes(moved.as_bytes());
        let moved = PackageAdmissionInput { manifest_json: &moved, manifest_digest, ..asked };
        refuses(&moved, InstallRefusal::Unreadable("link"));
    }

    #[test]
    fn a_file_is_the_same_package_for_as_long_as_it_stays_where_it_is() {
        let at = |source: &str| ProjectPlugin::new("a.js", source).package().unwrap();
        assert_eq!(at("/work/app/a.js"), at("/work/app/a.js"));
        assert_ne!(at("/work/app/a.js"), at("/work/other/a.js"));
    }
}
