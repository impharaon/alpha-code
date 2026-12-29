//! The shared package corpus (T08), as the kernel's own tests read it (`packages/codepuppy-kernel/src/decoder.test.ts`
//! and `plugin-conversion.test.ts`): one recorded answer per case, whoever judges it.

use codepuppy_contracts::entities::{ContentDigest, InstallScope, PackageId};
use codepuppy_contracts::primitives::Sha256Digest;
use serde_json::Value;

use crate::admission::{
    AdmittedLedgerPackage, ClaimedComponent, ClaimedGrant, ClaimedMaterialization, HOST_CODE_CAPABILITY,
    InstallRefusal, LedgerEntryKind, PackageAdmissionInput, admit, canonical_json, ledger_entry_kind,
};
use crate::definition::PackageDefinition;
use crate::package_validator::AdmissionDiagnosticCode;

pub(crate) fn definitions() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../docs/verification/2026-12-23-t08-shared-package-parity/corpus/definitions.json"
    ))
    .unwrap()
}

/// The names of packages and the published lists of them, which the engine's own reader is held to as well
/// (`packages/ui-mac/src/shared/extension-runtime-snapshot-read.test.ts`).
pub(crate) fn published() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../docs/verification/2026-12-23-t08-shared-package-parity/corpus/published.json"
    ))
    .unwrap()
}

pub(crate) fn conversions() -> Value {
    serde_json::from_str(include_str!(
        "../../../../../docs/verification/2026-12-23-t08-shared-package-parity/corpus/conversions.json"
    ))
    .unwrap()
}

/// The parent of `pointer` in `value` and the last segment.
fn parent<'a>(value: &'a mut Value, pointer: &str) -> (&'a mut Value, String) {
    let (parent, last) = pointer.rsplit_once('/').unwrap();
    (value.pointer_mut(parent).unwrap(), last.replace("~1", "/").replace("~0", "~"))
}

/// The definition of one case, as JSON text: the case's own text, or its base with the listed changes.
pub(crate) fn text(corpus: &Value, case: &Value) -> String {
    if let Some(text) = case["text"].as_str() {
        return text.to_owned();
    }
    let mut value = corpus["bases"][case["base"].as_str().unwrap()].clone();
    for pointer in case["remove"].as_array().into_iter().flatten() {
        let (parent, field) = parent(&mut value, pointer.as_str().unwrap());
        parent.as_object_mut().unwrap().remove(&field).unwrap();
    }
    for (pointer, next) in case["change"].as_object().into_iter().flatten() {
        let (parent, field) = parent(&mut value, pointer);
        match parent {
            Value::Array(items) => items[field.parse::<usize>().unwrap()] = next.clone(),
            object => object[field] = next.clone(),
        }
    }
    value.to_string()
}

/// Asks for exactly what `text` declares, as an installer would, everything granted.
pub(crate) fn install(text: &str) -> Result<AdmittedLedgerPackage, InstallRefusal> {
    let value: Value = serde_json::from_str(text).unwrap();
    let host_code = value["risk"]["hostCode"] == true;
    let entries = value["entries"].as_array().cloned().unwrap_or_default();
    let content = PackageDefinition::read(&value).map(|definition| definition.content);
    admit(&PackageAdmissionInput {
        package_id: PackageId::new(value["id"].as_str().unwrap()).unwrap(),
        target_scope: InstallScope::Global,
        manifest_json: text,
        manifest_digest: Sha256Digest::hash_bytes(canonical_json(&value).as_bytes()),
        materialization: ClaimedMaterialization::Copy {
            content: content.unwrap_or(ContentDigest::new(Sha256Digest::hash_bytes(b""))),
        },
        source_key: host_code.then_some("source:corpus"),
        components: entries
            .iter()
            .filter_map(|entry| {
                let kind = ledger_entry_kind(entry["kind"].as_str()?)?;
                let runtime = ContentDigest::new(Sha256Digest::hash_bytes(b"runtime"));
                let runtime = (kind == LedgerEntryKind::HostPlugin).then_some(runtime);
                Some(ClaimedComponent { entry_id: entry["id"].as_str()?, kind, runtime })
            })
            .collect(),
        grants: host_code
            .then_some(ClaimedGrant { capability: HOST_CODE_CAPABILITY, source_key: Some("source:corpus") })
            .into_iter()
            .collect(),
    })
}

/// The name of an enum value without what it carries.
fn variant(code: &AdmissionDiagnosticCode) -> String {
    let shown = format!("{code:?}");
    shown.split(|c: char| !c.is_alphanumeric()).next().unwrap_or_default().to_owned()
}

/// This host's own reasons for a refusal, by name.
pub(crate) fn own_reasons(refusal: &InstallRefusal) -> Vec<String> {
    match refusal {
        InstallRefusal::Unreadable(field) => vec![format!("Unreadable({field})")],
        InstallRefusal::Rejected(rejection) => rejection.diagnostics.iter().map(|item| variant(&item.code)).collect(),
        other => vec![format!("{other:?}").replace('"', "")],
    }
}
