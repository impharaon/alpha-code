//! AC-09: identical facts give one fingerprint; every fact that changes what the call does
//! changes it. #1314: the rule table classifies each kind of call.

use std::collections::BTreeSet;

use codepuppy_contracts::entities::{RiskClassification, ToolOrigin};

use super::*;
use crate::egress_cua::EgressDestination;
use crate::tests::support::{WORKSPACE, digest, dir, facts, mcp_facts, target, tool, write_facts, writes_facts};

fn destination(host: &str, port: u16) -> EgressDestination {
    EgressDestination::new(host, port).unwrap()
}

#[test]
fn identical_facts_give_one_canonical_text_and_fingerprint() {
    let shown = facts(ApprovalAction::Shell { program: String::from("git status") }, &["git status --short"]);
    let golden = concat!(
        r#"{"action":{"kind":"shell","program":"git status"},"bindingEvidenceDigest":null,"#,
        r#""canonicalToolId":"builtin::read","namespace":null,"normalizedResources":["git status --short"],"#,
        r#""origin":"builtin","targetIdentity":null,"version":1,"workspaceDirectory":"/work/repo"}"#,
    );
    assert_eq!(canonical_approval_json(&shown), golden, "sorted keys, no insignificant whitespace");
    let rebuilt = facts(ApprovalAction::Shell { program: String::from("git status") }, &["git status --short"]);
    assert_eq!(canonical_permission_fingerprint(&shown), canonical_permission_fingerprint(&rebuilt));
    assert_eq!(*canonical_permission_fingerprint(&shown).digest(), Sha256Digest::hash_bytes(golden.as_bytes()));

    // Device and inode numbers keep their exact value as decimal strings.
    let write = write_facts(target("/work/repo/out", "/work/repo/out", u64::MAX, 7));
    let text = canonical_approval_json(&write);
    assert!(text.contains(r#""deviceId":"18446744073709551615","inodeId":"7""#), "{text}");
    // One target reads as it always has; several are their list, in the order of the card.
    let one = |inode: u64, path: &str| {
        format!(
            r#"{{"canonicalDir":"{path}","deviceId":"1","inodeId":"{inode}","isProtectedSubpath":false,"requestedPath":"{path}"}}"#
        )
    };
    let targets = [target("/a", "/a", 1, 1), target("/b", "/b", 1, 2)];
    let [first, second] = [one(1, "/a"), one(2, "/b")];
    let single = canonical_approval_json(&write_facts(targets[0].clone()));
    assert!(single.contains(&format!(r#""targetIdentity":{first},"#)), "{single}");
    let several = canonical_approval_json(&writes_facts(targets.to_vec()));
    assert!(several.contains(&format!(r#""targetIdentity":[{first},{second}],"#)), "{several}");
}

#[test]
fn every_fact_that_changes_the_call_changes_the_fingerprint() {
    let base = write_facts(target("/work/repo/out", "/work/repo/out", 1, 100));
    let mut variants = vec![base.clone()];
    let mut vary = |change: &dyn Fn(&mut ApprovalFacts)| {
        let mut changed = base.clone();
        change(&mut changed);
        variants.push(changed);
    };
    vary(&|f| f.normalized_resources.push(String::from("--force")));
    vary(&|f| f.normalized_resources = vec![String::from("/work/repo/out/other.txt")]);
    let shown = target("/work/repo/out", "/work/repo/out", 1, 100);
    let other = target("/work/other", "/work/other", 1, 200);
    for targets in [
        vec![DirectoryTargetIdentity { inode_id: 101, ..shown.clone() }],
        vec![DirectoryTargetIdentity { device_id: 2, ..shown.clone() }],
        vec![DirectoryTargetIdentity { canonical_dir: dir("/etc"), ..shown.clone() }],
        vec![DirectoryTargetIdentity { requested_path: String::from("/work/repo/link"), ..shown.clone() }],
        vec![DirectoryTargetIdentity { is_protected_subpath: true, ..shown.clone() }],
        vec![],
        // One more, the same ones in another order, and a change of the last alone.
        vec![shown.clone(), other.clone()],
        vec![other.clone(), shown.clone()],
        vec![shown.clone(), DirectoryTargetIdentity { inode_id: 201, ..other }],
        vec![shown.clone(), shown],
    ] {
        vary(&|f| f.target_identity = DirectoryTargets::new(targets.clone()));
    }
    vary(&|f| f.binding_evidence_digest = Some(digest(1)));
    vary(&|f| f.canonical_tool_id = tool("builtin::edit"));
    vary(&|f| f.origin = ToolOrigin::Plugin);
    vary(&|f| f.namespace = Some(String::from("fs")));
    vary(&|f| f.action = ApprovalAction::Read);
    vary(&|f| f.workspace_directory = Some(dir("/work/other")));
    vary(&|f| f.workspace_directory = None);
    let count = variants.len();
    let distinct: BTreeSet<_> = variants.iter().map(canonical_permission_fingerprint).collect();
    assert_eq!(distinct.len(), count, "each changed fact gives its own fingerprint");

    // Only the MCP binding digest differs: the fingerprint differs.
    assert_ne!(canonical_permission_fingerprint(&mcp_facts(1)), canonical_permission_fingerprint(&mcp_facts(2)));
    // The order of command pieces is significant.
    let ordered = facts(ApprovalAction::Shell { program: String::from("cd") }, &["cd /tmp", "rm -rf x"]);
    let swapped = facts(ApprovalAction::Shell { program: String::from("cd") }, &["rm -rf x", "cd /tmp"]);
    assert_ne!(canonical_permission_fingerprint(&ordered), canonical_permission_fingerprint(&swapped));
}

#[test]
fn strings_are_escaped_like_json_stringify_and_cannot_forge_structure() {
    let tricky = facts(ApprovalAction::Read, &["a\"b\\c\nd\u{1}\u{1f}é\t"]);
    let text = canonical_approval_json(&tricky);
    assert!(text.contains(r#"["a\"b\\c\nd\u0001\u001fé\t"]"#), "{text}");
    // A resource that spells two resources is still one resource.
    let forged = facts(ApprovalAction::Read, &["a\",\"b"]);
    let two = facts(ApprovalAction::Read, &["a", "b"]);
    assert_ne!(canonical_permission_fingerprint(&forged), canonical_permission_fingerprint(&two));
}

#[test]
fn risk_follows_the_1314_rule_table() {
    use RiskClassification::{High, Low, Mid};
    let shell = |program: &str, pieces: &[&str]| facts(ApprovalAction::Shell { program: program.to_owned() }, pieces);
    let outbound = |transport| ApprovalAction::Outbound { destination: destination("api.example.com", 443), transport };
    let cases: Vec<(&str, ApprovalFacts, RiskClassification)> = vec![
        ("read inside", facts(ApprovalAction::Read, &["src/main.rs", "/work/repo/README.md"]), Low),
        ("search the workspace", facts(ApprovalAction::Read, &[]), Low),
        ("read .git/config", facts(ApprovalAction::Read, &[".git/config"]), Low),
        ("read outside (absolute)", facts(ApprovalAction::Read, &["/etc/hosts"]), Mid),
        ("read outside (parent)", facts(ApprovalAction::Read, &["../secrets.txt"]), Mid),
        ("read a sibling with a shared prefix", facts(ApprovalAction::Read, &["/work/repository/x"]), Mid),
        ("read home", facts(ApprovalAction::Read, &["~/notes"]), Mid),
        ("read credentials", facts(ApprovalAction::Read, &["/Users/a/.ssh/id_ed25519"]), High),
        (
            "read the keys of a cloud tool",
            facts(ApprovalAction::Read, &["/Users/a/.config/gcloud/credentials.db"]),
            High,
        ),
        ("read the settings of others", facts(ApprovalAction::Read, &["/Users/a/.config/gh/config.yml"]), Mid),
        ("read system accounts", facts(ApprovalAction::Read, &["/etc/shadow"]), High),
        ("write inside", facts(ApprovalAction::Write, &["src/lib.rs"]), Mid),
        ("write outside", facts(ApprovalAction::Write, &["/tmp/x"]), High),
        ("write a git hook", facts(ApprovalAction::Write, &[".git/hooks/pre-commit"]), High),
        ("write a shell start-up file", facts(ApprovalAction::Write, &["/work/repo/.zshrc"]), High),
        ("write target outside", write_facts(target("/srv/out", "/srv/out", 1, 1)), High),
        ("write target inside", write_facts(target("/work/repo/out", "/work/repo/out", 1, 1)), Mid),
        ("opaque shell", shell("ls", &["ls -la"]), Mid),
        ("two-word benign shell", shell("git status", &["git status"]), Mid),
        ("destructive shell", shell("rm", &["rm -rf build"]), High),
        ("destructive shell by path", shell("/bin/rm", &["/bin/rm x"]), High),
        ("windows destructive shell", shell("Remove-Item", &["Remove-Item x"]), High),
        ("mkfs variant", shell("mkfs.ext4", &["mkfs.ext4 /dev/sda1"]), High),
        ("git push", shell("git push", &["git push origin main"]), High),
        ("networked shell", shell("curl", &["curl https://x.test"]), High),
        ("destructive piece after a benign head", shell("ls", &["ls", "sudo rm -rf /"]), High),
        ("shell naming credentials", shell("cat", &["cat ~/.aws/credentials"]), High),
        ("a cloud tool itself", shell("gcloud", &["gcloud info"]), Mid),
        ("package install", facts(ApprovalAction::PackageInstall, &["left-pad"]), Mid),
        ("outbound https", facts(outbound(OutboundTransport::Https), &[]), Mid),
        ("outbound cleartext", facts(outbound(OutboundTransport::Cleartext), &[]), High),
        (
            "raw tunnel",
            facts(ApprovalAction::NetworkTunnel { destination: destination("db.example.com", 5432) }, &[]),
            High,
        ),
        ("observe the screen", facts(ApprovalAction::ComputerUse { class: ComputerUseClass::Observe }, &[]), Mid),
        ("drive the desktop", facts(ApprovalAction::ComputerUse { class: ComputerUseClass::Act }, &[]), High),
        ("drive a page", facts(ApprovalAction::ComputerUse { class: ComputerUseClass::Page }, &[]), High),
        ("verified host code", facts(ApprovalAction::HostCode { verified: true }, &[]), Mid),
        ("unverified host code", facts(ApprovalAction::HostCode { verified: false }, &[]), High),
        ("other tool", mcp_facts(1), Mid),
    ];
    for (name, case, expected) in cases {
        assert_eq!(classify_risk(&case), expected, "{name}");
    }
    // Without a workspace nothing can be placed inside one.
    let homeless = ApprovalFacts { workspace_directory: None, ..facts(ApprovalAction::Read, &["src/main.rs"]) };
    assert_eq!(classify_risk(&homeless), Mid);
    assert!(path_within("/work/repo/a", WORKSPACE) && path_within(WORKSPACE, WORKSPACE));
    assert!(!path_within("/work/repository", WORKSPACE));
    assert!(path_within("C:\\work\\repo\\a", "C:/work/repo"));
}

#[test]
fn risk_from_metadata_is_the_single_judge_with_safe_fallback() {
    use RiskClassification::{High, Low, Mid};
    let valid = |level: &str, kind: &str| {
        serde_json::json!({
            "codepuppyRisk": { "version": 1, "level": level, "kind": kind, "rules": ["r1"] }
        })
    };
    assert_eq!(risk_from_metadata(&valid("low", "workspace-read")), Some(Low));
    assert_eq!(risk_from_metadata(&valid("medium", "shell")), Some(Mid));
    assert_eq!(risk_from_metadata(&valid("high", "exfiltration")), Some(High));
    assert_eq!(risk_from_metadata(&valid("critical", "exfiltration")), Some(High));
    assert_eq!(risk_from_metadata(&valid("critical", "unknown")), Some(High));

    for bad in [
        serde_json::json!({}),
        serde_json::json!({ "codepuppyRisk": "low" }),
        serde_json::json!({ "codepuppyRisk": null }),
        serde_json::json!({ "codepuppyRisk": { "version": 2, "level": "low", "kind": "shell", "rules": [] } }),
        serde_json::json!({ "codepuppyRisk": { "version": 1, "level": "none", "kind": "shell", "rules": [] } }),
        serde_json::json!({ "codepuppyRisk": { "version": 1, "level": "low", "kind": "benign", "rules": [] } }),
        serde_json::json!({ "codepuppyRisk": { "version": 1, "level": "low", "kind": "shell" } }),
    ] {
        assert_eq!(risk_from_metadata(&bad), None, "{bad}");
    }

    let mcp = mcp_facts(1);
    assert_eq!(effective_risk(&mcp, Some(High)), High);
    assert_eq!(effective_risk(&mcp, Some(Low)), Low);
    assert_eq!(effective_risk(&mcp, None), Mid);
}
