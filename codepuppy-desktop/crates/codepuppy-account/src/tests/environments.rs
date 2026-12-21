//! `EnvironmentsV1` registry invariants and the four-tier endpoint precedence
//! (mirrors `endpoint-route.cases.ts` and `loadEnvironments`).

use codepuppy_contracts::settings::EndpointOverridesV1;

use super::{DEV, STAGING, test_registry};
use crate::environments::{
    DiscoveredEndpoints, Edition, EndpointError, EndpointInputs, EndpointKey, EndpointSource, EndpointUrl,
    EnvironmentSpec, EnvironmentTier, EnvironmentsError, EnvironmentsV1, ProcessEndpointOverrides, RegionRoutingSpec,
    RegistryField, RegistryPolicy, RelaySpec, RouteMode, RouteSelection,
};

const REGION: RegionRoutingSpec<'static> =
    RegionRoutingSpec { dial_code_editions: &[("86", Edition::Cn)], other_edition: Edition::Intl };

fn registry_with(
    tier: EnvironmentTier,
    spec: EnvironmentSpec<'_>,
    policy: RegistryPolicy,
) -> Result<(), EnvironmentsError> {
    EnvironmentsV1::new(REGION, &[(tier, spec)], policy).map(|_| ())
}

fn resolve(
    edition: Option<Edition>,
    process: &ProcessEndpointOverrides,
    manual: &EndpointOverridesV1,
    discovery: Option<&DiscoveredEndpoints>,
) -> RouteSelection {
    test_registry()
        .resolve(&EndpointInputs { tier: EnvironmentTier::Staging, edition, process, manual, discovery })
        .unwrap()
}

fn none() -> (ProcessEndpointOverrides, EndpointOverridesV1) {
    (ProcessEndpointOverrides::default(), EndpointOverridesV1::default())
}

fn discovery(platform: &str, cloud: &str, mcp: Option<&str>) -> DiscoveredEndpoints {
    DiscoveredEndpoints::new("https://found-web.test", platform, "https://found-account.test", cloud, mcp).unwrap()
}

#[test]
fn the_locked_registry_mirrors_environments_v1() {
    let registry = EnvironmentsV1::locked().unwrap();
    let prod = registry.entry(EnvironmentTier::Prod).unwrap();
    assert_eq!(prod.issuer.as_str(), "https://auth.codepuppy.cn");
    assert_eq!(prod.direct.web.as_str(), "https://codepuppy.cn");
    assert_eq!(prod.direct.platform.as_str(), "https://gateway.codepuppy.cn");
    assert_eq!(prod.direct.account.as_str(), "https://account.codepuppy.cn");
    assert_eq!(prod.direct.cloud.as_str(), "https://cloud.codepuppy.cn");
    assert_eq!(prod.direct.mcp.as_str(), "https://cloud.codepuppy.cn/mcp");
    let relay = prod.relay.as_ref().unwrap();
    assert_eq!(relay.platform.as_str(), "https://gateway-hk.codepuppy.cn");
    assert_eq!(relay.cloud.as_str(), "https://cloud-hk.codepuppy.cn");
    assert_eq!(relay.mcp.as_str(), "https://cloud-hk.codepuppy.cn/mcp");
    assert_eq!((prod.route_mode(Edition::Cn), prod.route_mode(Edition::Intl)), (RouteMode::Relay, RouteMode::Direct));
    assert_eq!(prod.service_account.as_str(), "https://account-edge.codepuppy.cn");
    assert_eq!(registry.other_edition(), Edition::Intl);
    // Only prod is compiled in; selecting another tier fails instead of guessing.
    assert_eq!(
        registry.entry(EnvironmentTier::Staging),
        Err(EnvironmentsError::Unregistered(EnvironmentTier::Staging))
    );
    assert_eq!(registry.entry(EnvironmentTier::Dev), Err(EnvironmentsError::Unregistered(EnvironmentTier::Dev)));
}

#[test]
fn dial_codes_map_to_editions_and_unknown_codes_take_the_other_edition() {
    let registry = EnvironmentsV1::locked().unwrap();
    assert_eq!(registry.edition_for_dial_code(Some("+86")), Ok(Edition::Cn));
    assert_eq!(registry.edition_for_dial_code(Some("86")), Ok(Edition::Cn));
    assert_eq!(registry.edition_for_dial_code(Some("+1")), Ok(Edition::Intl));
    assert_eq!(registry.edition_for_dial_code(Some("44")), Ok(Edition::Intl));
    assert_eq!(registry.edition_for_dial_code(Some("+852")), Ok(Edition::Intl));
    assert_eq!(registry.edition_for_dial_code(None), Ok(Edition::Intl));
    for bad in ["", "+", "086", "12345", "8a", "+-86", " 86"] {
        assert_eq!(registry.edition_for_dial_code(Some(bad)), Err(EnvironmentsError::InvalidDialCode), "{bad:?}");
    }
    let bad_registry = EnvironmentsV1::new(
        RegionRoutingSpec { dial_code_editions: &[("086", Edition::Cn)], other_edition: Edition::Intl },
        &[],
        RegistryPolicy::Production,
    );
    assert_eq!(bad_registry, Err(EnvironmentsError::InvalidDialCode));
}

#[test]
fn registry_urls_must_be_https_in_prod_and_staging_and_may_be_loopback_only_in_dev_or_tests() {
    let plain_http = EnvironmentSpec { issuer: "http://issuer.test", ..STAGING };
    let expected = |tier| EnvironmentsError::InvalidEndpoint {
        tier,
        field: RegistryField::Issuer,
        error: EndpointError::InsecureScheme,
    };
    for tier in [EnvironmentTier::Prod, EnvironmentTier::Staging, EnvironmentTier::Dev] {
        // Non-loopback plain http is never accepted, not even under the test override.
        assert_eq!(registry_with(tier, plain_http, RegistryPolicy::Production), Err(expected(tier)));
        assert_eq!(registry_with(tier, plain_http, RegistryPolicy::AllowLoopbackForTests), Err(expected(tier)));
    }
    let dev_in_prod = |tier| EnvironmentsError::InvalidEndpoint {
        tier,
        field: RegistryField::Direct(EndpointKey::Web),
        error: EndpointError::InsecureScheme,
    };
    assert_eq!(
        registry_with(EnvironmentTier::Prod, DEV, RegistryPolicy::Production),
        Err(dev_in_prod(EnvironmentTier::Prod))
    );
    assert_eq!(
        registry_with(EnvironmentTier::Staging, DEV, RegistryPolicy::Production),
        Err(dev_in_prod(EnvironmentTier::Staging))
    );
    assert_eq!(registry_with(EnvironmentTier::Dev, DEV, RegistryPolicy::Production), Ok(()));
    assert_eq!(registry_with(EnvironmentTier::Prod, DEV, RegistryPolicy::AllowLoopbackForTests), Ok(()));
}

#[test]
fn registry_urls_are_validated_as_written_without_normalisation() {
    let cases: [(EnvironmentSpec<'_>, RegistryField, EndpointError); 6] = [
        (
            EnvironmentSpec { issuer: "https://issuer.test/", ..STAGING },
            RegistryField::Issuer,
            EndpointError::NotOrigin,
        ),
        (
            EnvironmentSpec { service_account: "https://edge.test/api", ..STAGING },
            RegistryField::ServiceAccount,
            EndpointError::NotOrigin,
        ),
        (
            EnvironmentSpec { issuer: "https://user:pw@issuer.test", ..STAGING },
            RegistryField::Issuer,
            EndpointError::UserInfo,
        ),
        (
            EnvironmentSpec { issuer: "https://issuer.test?x=1", ..STAGING },
            RegistryField::Issuer,
            EndpointError::QueryOrFragment,
        ),
        (EnvironmentSpec { issuer: "issuer.test", ..STAGING }, RegistryField::Issuer, EndpointError::Malformed),
        (
            EnvironmentSpec { issuer: "https://issuer.test:0", ..STAGING },
            RegistryField::Issuer,
            EndpointError::Malformed,
        ),
    ];
    for (spec, field, error) in cases {
        assert_eq!(
            registry_with(EnvironmentTier::Staging, spec, RegistryPolicy::Production),
            Err(EnvironmentsError::InvalidEndpoint { tier: EnvironmentTier::Staging, field, error })
        );
    }
}

#[test]
fn registry_structure_invariants_match_load_environments() {
    let mut mismatched = STAGING;
    mismatched.direct.mcp = "https://staging-cloud.test/other";
    assert_eq!(
        registry_with(EnvironmentTier::Staging, mismatched, RegistryPolicy::Production),
        Err(EnvironmentsError::McpMismatch(EnvironmentTier::Staging))
    );
    let relay_without_endpoints = EnvironmentSpec { relay: None, ..STAGING };
    assert_eq!(
        registry_with(EnvironmentTier::Staging, relay_without_endpoints, RegistryPolicy::Production),
        Err(EnvironmentsError::RelayMissing(EnvironmentTier::Staging))
    );
    let relay_with_path = EnvironmentSpec {
        relay: Some(RelaySpec { platform: "https://relay.test/gw", ..STAGING.relay.unwrap() }),
        ..STAGING
    };
    assert_eq!(
        registry_with(EnvironmentTier::Staging, relay_with_path, RegistryPolicy::Production),
        Err(EnvironmentsError::InvalidEndpoint {
            tier: EnvironmentTier::Staging,
            field: RegistryField::Relay(EndpointKey::Platform),
            error: EndpointError::NotOrigin,
        })
    );
    assert_eq!(
        EnvironmentsV1::new(
            REGION,
            &[(EnvironmentTier::Staging, STAGING), (EnvironmentTier::Staging, STAGING)],
            RegistryPolicy::Production
        ),
        Err(EnvironmentsError::DuplicateTier(EnvironmentTier::Staging))
    );
}

#[test]
fn override_values_strip_trailing_slashes_and_accept_https_or_loopback_http() {
    assert_eq!(EndpointUrl::parse_override("https://pin.test/base//").unwrap().as_str(), "https://pin.test/base");
    assert_eq!(EndpointUrl::parse_override("HTTPS://pin.test").unwrap().as_str(), "HTTPS://pin.test");
    assert!(EndpointUrl::parse_override("http://localhost:8080").is_ok());
    assert!(EndpointUrl::parse_override("http://127.0.0.1:8080/").is_ok());
    assert!(EndpointUrl::parse_override("http://[::1]:8080").is_ok());
    assert_eq!(EndpointUrl::parse_override("http://attacker.test"), Err(EndpointError::InsecureScheme));
    assert_eq!(EndpointUrl::parse_override("https://u:p@pin.test"), Err(EndpointError::UserInfo));
    assert_eq!(EndpointUrl::parse_override("https://pin.test/#x"), Err(EndpointError::QueryOrFragment));
    assert_eq!(EndpointUrl::parse_override("ftp://pin.test"), Err(EndpointError::Malformed));
    assert_eq!(EndpointUrl::parse_override(""), Err(EndpointError::Malformed));
    assert_eq!(EndpointUrl::parse_override("/"), Err(EndpointError::Malformed));
    assert_eq!(EndpointUrl::parse_override("https://pin test"), Err(EndpointError::Malformed));
    assert_eq!(EndpointUrl::parse_override("https://pin.test:99999"), Err(EndpointError::Malformed));
}

#[test]
fn signed_out_resolution_uses_the_locked_default_of_the_other_edition() {
    let (process, manual) = none();
    let selection = resolve(None, &process, &manual, None);
    assert_eq!(selection.source, EndpointSource::Locked { edition: Edition::Intl });
    assert_eq!(selection.route_mode, RouteMode::Direct);
    assert_eq!(selection.preferred.platform.as_str(), "https://staging-gateway.test");
    assert_eq!(selection.preferred.mcp.as_str(), "https://staging-cloud.test/mcp");
    assert_eq!(selection.direct_fallback, None);
    assert_eq!(selection.model_route().base_url.as_str(), "https://staging-gateway.test/v1");
}

#[test]
fn the_cn_edition_routes_the_triple_through_the_relay_with_a_direct_fallback() {
    let (process, manual) = none();
    let selection = resolve(Some(Edition::Cn), &process, &manual, None);
    assert_eq!(selection.source, EndpointSource::Locked { edition: Edition::Cn });
    assert_eq!(selection.route_mode, RouteMode::Relay);
    assert_eq!(selection.preferred.platform.as_str(), "https://staging-gateway-relay.test");
    assert_eq!(selection.preferred.cloud.as_str(), "https://staging-cloud-relay.test");
    assert_eq!(selection.preferred.mcp.as_str(), "https://staging-cloud-relay.test/mcp");
    // web and account are never routed.
    assert_eq!(selection.preferred.web.as_str(), "https://staging-web.test");
    assert_eq!(selection.preferred.account.as_str(), "https://staging-account.test");
    let route = selection.model_route();
    assert_eq!(route.route_mode, RouteMode::Relay);
    assert_eq!(route.base_url.as_str(), "https://staging-gateway-relay.test/v1");
    assert_eq!(route.direct_fallback.unwrap().as_str(), "https://staging-gateway.test/v1");
    let intl = resolve(Some(Edition::Intl), &process, &manual, None);
    assert_eq!(intl.model_route().base_url.as_str(), "https://staging-gateway.test/v1");
}

#[test]
fn precedence_is_process_environment_then_manual_then_discovery_then_locked_default() {
    let found = discovery("https://found-gateway.test", "https://found-cloud.test", None);
    let process_pin = ProcessEndpointOverrides {
        platform: Some(String::from("https://exported-gateway.test")),
        ..ProcessEndpointOverrides::default()
    };
    let manual_pin = EndpointOverridesV1 {
        platform: Some(String::from("https://pinned-gateway.test")),
        ..EndpointOverridesV1::default()
    };
    let empty_process = ProcessEndpointOverrides::default();
    let empty_manual = EndpointOverridesV1::default();

    let all = resolve(Some(Edition::Cn), &process_pin, &manual_pin, Some(&found));
    assert_eq!(all.source, EndpointSource::ProcessEnvironment);
    assert_eq!(all.preferred.platform.as_str(), "https://exported-gateway.test");
    assert_eq!(all.route_mode, RouteMode::Direct);

    let manual_and_discovery = resolve(Some(Edition::Cn), &empty_process, &manual_pin, Some(&found));
    assert_eq!(manual_and_discovery.source, EndpointSource::Manual);
    assert_eq!(manual_and_discovery.preferred.platform.as_str(), "https://pinned-gateway.test");
    // Keys the pin does not name keep falling through to discovery.
    assert_eq!(manual_and_discovery.preferred.cloud.as_str(), "https://found-cloud.test");

    let discovery_only = resolve(Some(Edition::Cn), &empty_process, &empty_manual, Some(&found));
    assert_eq!(discovery_only.source, EndpointSource::Discovery);
    assert_eq!(discovery_only.preferred.platform.as_str(), "https://found-gateway.test");
    assert_eq!(discovery_only.preferred.mcp.as_str(), "https://found-cloud.test/mcp");
    assert_eq!(discovery_only.preferred.web.as_str(), "https://found-web.test");
    assert_eq!(discovery_only.route_mode, RouteMode::Direct);

    let default = resolve(Some(Edition::Cn), &empty_process, &empty_manual, None);
    assert_eq!(default.source, EndpointSource::Locked { edition: Edition::Cn });
}

#[test]
fn precedence_is_decided_per_key_and_the_mcp_default_follows_the_chosen_cloud() {
    let process = ProcessEndpointOverrides {
        platform: Some(String::from("https://exported-gateway.test")),
        ..ProcessEndpointOverrides::default()
    };
    let manual = EndpointOverridesV1 {
        cloud: Some(String::from("https://pinned-cloud.test/")),
        web: Some(String::from("https://pinned-web.test")),
        ..EndpointOverridesV1::default()
    };
    let selection = resolve(None, &process, &manual, None);
    assert_eq!(selection.source, EndpointSource::ProcessEnvironment);
    assert_eq!(selection.preferred.platform.as_str(), "https://exported-gateway.test");
    assert_eq!(selection.preferred.cloud.as_str(), "https://pinned-cloud.test");
    assert_eq!(selection.preferred.mcp.as_str(), "https://pinned-cloud.test/mcp");
    assert_eq!(selection.preferred.web.as_str(), "https://pinned-web.test");
    assert_eq!(selection.preferred.account.as_str(), "https://staging-account.test");
}

#[test]
fn web_and_account_pins_apply_even_when_the_triple_comes_from_the_locked_default() {
    let process = ProcessEndpointOverrides::default();
    let manual = EndpointOverridesV1 {
        web: Some(String::from("https://pinned-web.test")),
        account: Some(String::from("https://pinned-account.test")),
        ..EndpointOverridesV1::default()
    };
    let selection = resolve(Some(Edition::Cn), &process, &manual, None);
    assert_eq!(selection.source, EndpointSource::Locked { edition: Edition::Cn });
    assert_eq!(selection.route_mode, RouteMode::Relay);
    assert_eq!(selection.preferred.web.as_str(), "https://pinned-web.test");
    assert_eq!(selection.preferred.account.as_str(), "https://pinned-account.test");
    assert_eq!(selection.preferred.platform.as_str(), "https://staging-gateway-relay.test");
}

#[test]
fn a_discovery_naming_the_registry_relay_routes_through_it() {
    let (process, manual) = none();
    let relay = discovery("https://staging-gateway-relay.test", "https://staging-cloud-relay.test", None);
    let selection = resolve(Some(Edition::Intl), &process, &manual, Some(&relay));
    assert_eq!(selection.source, EndpointSource::Discovery);
    assert_eq!(selection.route_mode, RouteMode::Relay);
    assert_eq!(selection.direct_fallback.unwrap().platform.as_str(), "https://staging-gateway.test");
    // A pin naming the relay is still a pin: it never routes through the relay.
    let pinned = EndpointOverridesV1 {
        platform: Some(String::from("https://staging-gateway-relay.test")),
        cloud: Some(String::from("https://staging-cloud-relay.test")),
        ..EndpointOverridesV1::default()
    };
    assert_eq!(resolve(Some(Edition::Cn), &process, &pinned, None).route_mode, RouteMode::Direct);
}

#[test]
fn refused_and_empty_override_values_fall_through_to_the_next_tier() {
    let process = ProcessEndpointOverrides {
        platform: Some(String::from("http://exfil.test")),
        cloud: Some(String::new()),
        ..ProcessEndpointOverrides::default()
    };
    let manual =
        EndpointOverridesV1 { platform: Some(String::from("https://u:p@pin.test")), ..EndpointOverridesV1::default() };
    let selection = resolve(None, &process, &manual, None);
    assert_eq!(selection.source, EndpointSource::Locked { edition: Edition::Intl });
    assert_eq!(selection.preferred.platform.as_str(), "https://staging-gateway.test");
}

#[test]
fn a_discovery_payload_is_accepted_or_refused_as_a_whole() {
    assert!(
        DiscoveredEndpoints::new("https://w.test", "https://p.test", "https://a.test", "https://c.test", None).is_ok()
    );
    assert_eq!(
        DiscoveredEndpoints::new("https://w.test", "http://p.test", "https://a.test", "https://c.test", None),
        Err(EndpointError::InsecureScheme)
    );
    assert_eq!(
        DiscoveredEndpoints::new("https://w.test", "https://p.test", "https://a.test", "https://c.test", Some("x")),
        Err(EndpointError::Malformed)
    );
}

#[test]
fn resolving_an_unregistered_tier_fails() {
    let (process, manual) = none();
    let registry = EnvironmentsV1::locked().unwrap();
    let result = registry.resolve(&EndpointInputs {
        tier: EnvironmentTier::Staging,
        edition: None,
        process: &process,
        manual: &manual,
        discovery: None,
    });
    assert_eq!(result, Err(EnvironmentsError::Unregistered(EnvironmentTier::Staging)));
}

#[test]
fn process_variable_names_match_the_desktop_exports() {
    let names: Vec<&str> = EndpointKey::ALL.into_iter().map(EndpointKey::process_variable).collect();
    assert_eq!(
        names,
        [
            "CODEPUPPY_WEB_URL",
            "CODEPUPPY_PLATFORM_URL",
            "CODEPUPPY_ACCOUNT_URL",
            "CODEPUPPY_CLOUD_URL",
            "CODEPUPPY_MCP_URL"
        ]
    );
}
