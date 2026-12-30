//! Purpose-keyed credential tables, PKCE, BYOK keys and the environment secret allowlist.

use codepuppy_contracts::models::ProviderId;
use codepuppy_contracts::primitives::Redacted;

use super::{VERIFIER, at, issued, secret};
use crate::credentials::{
    AccessToken, AllowedEnvSecrets, ByokKeyStatus, ByokKeyTable, CredentialError, CredentialTable, EnvSecretName,
    KeyMark, KeySource, KeyStanding, PkceChallengeState, PlatformPurposeScope, ServiceAt, StoredKeys, TokenPurpose,
};

fn platform(scope: PlatformPurposeScope) -> TokenPurpose {
    TokenPurpose::platform(scope)
}

#[test]
fn a_bundle_must_carry_exactly_the_route_purposes() {
    let mut missing = issued("a", at(60_000), false);
    missing.platform.remove(&PlatformPurposeScope::CloudRead);
    assert_eq!(
        CredentialTable::from_issued(missing, at(0)),
        Err(CredentialError::MissingPurpose(PlatformPurposeScope::CloudRead))
    );
    let mut extra = issued("a", at(60_000), false);
    extra
        .platform
        .insert(PlatformPurposeScope::AccountKeysManage, AccessToken::new(secret("keys"), at(60_000)).unwrap());
    assert_eq!(
        CredentialTable::from_issued(extra, at(0)),
        Err(CredentialError::UnexpectedPurpose(PlatformPurposeScope::AccountKeysManage))
    );
    let mut no_refresh = issued("a", at(60_000), false);
    no_refresh.refresh_token = secret("  ");
    assert_eq!(CredentialTable::from_issued(no_refresh, at(0)), Err(CredentialError::EmptyRefreshToken));
    assert_eq!(AccessToken::new(secret(""), at(1)), Err(CredentialError::EmptyAccessToken));
    assert!(CredentialTable::from_issued(issued("a", at(60_000), true), at(0)).is_ok());
}

/// The issuer goes by its own clock. How long a token is good for is what it says, and not until when.
#[test]
fn a_token_ends_by_the_clock_of_the_machine_that_received_it() {
    for received in [-86_400_000, 0, 1_200_000] {
        let mut answer = issued("a", at(900_000), true);
        let invoke = PlatformPurposeScope::ModelInvoke;
        answer.platform.insert(invoke, AccessToken::new(secret("short"), at(300_000)).unwrap());
        let table = CredentialTable::from_issued(answer, at(received)).unwrap();
        let ends = [(platform(PlatformPurposeScope::AccountRead), 900_000), (platform(invoke), 300_000)];
        for (purpose, after) in ends.into_iter().chain([(TokenPurpose::ArchiveAccess, 900_000)]) {
            assert!(table.token_for(purpose, at(received + after - 1)).is_ok(), "{received} {purpose:?}");
            assert_eq!(table.token_for(purpose, at(received + after)), Err(CredentialError::Expired(purpose)));
        }
    }
}

#[test]
fn every_purpose_reaches_only_its_own_token() {
    let table = CredentialTable::from_issued(issued("a", at(60_000), true), at(0)).unwrap();
    for scope in PlatformPurposeScope::ROUTE_BUNDLE {
        let token = table.token_for(platform(scope), at(0)).unwrap();
        assert_eq!(token.access_token.expose_secret(), &format!("a-{}", scope.wire()));
    }
    let archive = table.token_for(TokenPurpose::ArchiveAccess, at(0)).unwrap();
    assert_eq!(archive.access_token.expose_secret(), "a-archive");
    // The archive credential is not a platform credential, and a missing archive credential is
    // never substituted by a gateway token.
    let gateway = table.token_for(platform(PlatformPurposeScope::ModelInvoke), at(0)).unwrap();
    assert_ne!(gateway, archive);
    let without_archive = CredentialTable::from_issued(issued("a", at(60_000), false), at(0)).unwrap();
    assert_eq!(
        without_archive.token_for(TokenPurpose::ArchiveAccess, at(0)),
        Err(CredentialError::NotHeld(TokenPurpose::ArchiveAccess))
    );
    assert_eq!(
        without_archive.token_for(platform(PlatformPurposeScope::AccountKeysManage), at(0)),
        Err(CredentialError::NotHeld(platform(PlatformPurposeScope::AccountKeysManage)))
    );
    assert!(without_archive.holds_platform_access());
    assert!(!without_archive.purposes().contains(&TokenPurpose::ArchiveAccess));
}

#[test]
fn expiry_is_fail_closed_at_the_expiry_instant() {
    let table = CredentialTable::from_issued(issued("a", at(60_000), true), at(0)).unwrap();
    let purpose = platform(PlatformPurposeScope::CloudDispatch);
    assert!(table.token_for(purpose, at(59_999)).is_ok());
    assert_eq!(table.token_for(purpose, at(60_000)), Err(CredentialError::Expired(purpose)));
    assert_eq!(
        table.token_for(TokenPurpose::ArchiveAccess, at(60_001)),
        Err(CredentialError::Expired(TokenPurpose::ArchiveAccess))
    );
}

#[test]
fn purposes_use_the_wire_vocabulary() {
    for scope in PlatformPurposeScope::ROUTE_BUNDLE {
        assert_eq!(PlatformPurposeScope::parse_wire(scope.wire()), Some(scope));
        assert_eq!(serde_json::to_string(&scope).unwrap(), format!("\"{}\"", scope.wire()));
    }
    assert_eq!(PlatformPurposeScope::parse_wire("billing.settle"), None);
    let wires: Vec<&str> = PlatformPurposeScope::ROUTE_BUNDLE.into_iter().map(PlatformPurposeScope::wire).collect();
    assert_eq!(wires, ["model.invoke", "cloud.dispatch", "cloud.read", "artifact.read", "account.read"]);
}

#[test]
fn a_pkce_challenge_validates_its_nonce_verifier_and_lifetime() {
    assert_eq!(
        PkceChallengeState::new(String::from(" "), secret(VERIFIER), at(0), None),
        Err(CredentialError::EmptyPkceNonce)
    );
    assert_eq!(
        PkceChallengeState::new(String::from("n"), secret("short"), at(0), None),
        Err(CredentialError::MalformedPkceVerifier)
    );
    assert_eq!(
        PkceChallengeState::new(String::from("n"), secret(&format!("{VERIFIER}+")), at(0), None),
        Err(CredentialError::MalformedPkceVerifier)
    );
    assert_eq!(
        PkceChallengeState::new(String::from("n"), secret(&"a".repeat(129)), at(0), None),
        Err(CredentialError::MalformedPkceVerifier)
    );
    let overflow = codepuppy_contracts::primitives::UtcTimestamp::from_epoch_millis(i64::MAX);
    assert_eq!(
        PkceChallengeState::new(String::from("n"), secret(VERIFIER), overflow, Some(1)),
        Err(CredentialError::PkceLifetimeOverflow)
    );
    let bounded = PkceChallengeState::new(String::from("n"), secret(VERIFIER), at(0), Some(1_000)).unwrap();
    assert!(!bounded.is_expired_at(at(999)));
    assert!(bounded.is_expired_at(at(1_000)));
    let unbounded = PkceChallengeState::new(String::from("n"), secret(VERIFIER), at(0), None).unwrap();
    assert!(!unbounded.is_expired_at(at(i64::from(u32::MAX))));
}

#[test]
fn byok_keys_are_trimmed_non_empty_and_only_their_providers_are_listed() {
    let openai = ProviderId::new("openai").unwrap();
    let deepseek = ProviderId::new("deepseek").unwrap();
    let mut keys = ByokKeyTable::default();
    assert_eq!(keys.set(openai.clone(), secret(" \t ")), Err(CredentialError::EmptyProviderKey));
    keys.set(openai.clone(), secret("  sk-openai-raw \n")).unwrap();
    keys.set(deepseek.clone(), secret("sk-deepseek-raw")).unwrap();
    assert_eq!(keys.key(&openai).unwrap().expose_secret(), "sk-openai-raw");
    assert_eq!(keys.configured_providers(), [deepseek.clone(), openai.clone()]);
    assert!(keys.remove(&deepseek));
    assert!(!keys.remove(&deepseek));
    assert_eq!(keys.configured_providers(), [openai]);
}

#[test]
fn runtime_injection_names_are_refused_for_environment_secrets() {
    for denied in [
        "DYLD_INSERT_LIBRARIES",
        "DYLD_LIBRARY_PATH",
        "NODE_OPTIONS",
        "node_options",
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "ELECTRON_RUN_AS_NODE",
        "NODE_TLS_REJECT_UNAUTHORIZED",
        "PATH",
        "CODEPUPPY_SHOT",
    ] {
        assert_eq!(EnvSecretName::parse(denied), Err(CredentialError::EnvNameDenied), "{denied}");
    }
    for malformed in ["", "A=B", "HAS SPACE", "TAB\tNAME", "NUL\0"] {
        assert_eq!(EnvSecretName::parse(malformed), Err(CredentialError::EnvNameMalformed), "{malformed:?}");
    }
    // Names the secret file accepts today keep working, including lower-case ones.
    for accepted in ["OPENAI_API_KEY", "EXA_API_KEY", "my_token", "A", "PATHS_TO_SKIP"] {
        assert_eq!(EnvSecretName::parse(accepted).unwrap().as_str(), accepted);
    }
    let mut secrets = AllowedEnvSecrets::default();
    let name = EnvSecretName::parse("EXA_API_KEY").unwrap();
    secrets.set(name.clone(), secret("exa-raw-secret"));
    assert_eq!(secrets.value(&name).unwrap().expose_secret(), "exa-raw-secret");
    assert_eq!(secrets.names(), std::slice::from_ref(&name));
    assert!(secrets.remove(&name));
    assert!(secrets.names().is_empty());
}

/// A key nobody found may be one of those that could not be read.
#[test]
fn the_key_of_a_service_is_missing_only_when_all_there_are_were_read() {
    let at = |address: &str| ServiceAt { provider: ProviderId::new("lab").unwrap(), address: address.to_owned() };
    let mark = KeyMark { source: KeySource::Saved, end: String::from("1234") };
    for (stored, other) in [
        (StoredKeys::Read, KeyStanding::Missing),
        (StoredKeys::PartlyRead, KeyStanding::Unread),
        (StoredKeys::Unread, KeyStanding::Unread),
    ] {
        let services = [(at("https://a.test"), mark.clone())].into();
        let keys = ByokKeyStatus { stored, services, ..ByokKeyStatus::default() };
        assert_eq!(keys.of_service(&at("https://a.test")), KeyStanding::There(&mark), "{stored:?}");
        assert_eq!(keys.of_service(&at("https://b.test")), other, "{stored:?}: a key is for one address");
    }
}

#[test]
fn debug_output_of_credential_material_is_redacted() {
    let table = CredentialTable::from_issued(issued("leak", at(60_000), true), at(0)).unwrap();
    let pkce = PkceChallengeState::new(String::from("nonce"), secret(VERIFIER), at(0), Some(1)).unwrap();
    let mut keys = ByokKeyTable::default();
    keys.set(ProviderId::new("openai").unwrap(), secret("leak-byok")).unwrap();
    let mut secrets = AllowedEnvSecrets::default();
    secrets.set(EnvSecretName::parse("EXA_API_KEY").unwrap(), secret("leak-env"));
    let issued = issued("leak", at(60_000), true);
    let token = AccessToken::new(Redacted::new(String::from("leak-token")), at(1)).unwrap();
    let shown = format!("{table:?} {pkce:?} {keys:?} {secrets:?} {issued:?} {token:?}");
    assert!(!shown.contains("leak"), "{shown}");
    assert!(!shown.contains(VERIFIER), "{shown}");
    assert!(shown.contains("openai") && shown.contains("EXA_API_KEY"), "{shown}");
}
