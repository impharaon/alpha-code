#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Mutex;

use codepuppy_contracts::entities::{
    AccountEpoch, EngineGeneration, EnginePurpose, ServerConnectionKey, ServerEndpoint, ServerOwner,
};
use codepuppy_permissions::tool_policy::{ToolClass, ToolPolicyState};

use super::*;
use crate::connection::{ConnectionIdentity, ConnectionSpec, EngineConnections};
use crate::test_support::{LoopbackServer, Reply, Request};

/// The rows of `packages/ext/src/policy/tool-policy-rpc.test.ts`: what the engine's route answers.
fn refused(status: u16, kind: &str) -> Reply {
    Reply::Json(status, json!({ "_tag": "RpcError", "type": kind, "message": "said by the extension" }))
}

fn asked<T>(
    answer: impl Fn(&Request) -> Reply + Send + Sync + 'static,
    call: impl FnOnce(&EngineConnectionHandle) -> T,
) -> (T, Vec<(String, Value)>) {
    let server = LoopbackServer::start(answer);
    let key = ServerConnectionKey {
        endpoint: ServerEndpoint::new(server.url()).unwrap(),
        owner: ServerOwner::External,
        generation: EngineGeneration::new(1),
    };
    let identity = ConnectionIdentity { key, account_epoch: AccountEpoch::new(1), purpose: EnginePurpose::Interactive };
    let connections = EngineConnections::new();
    let said = call(&connections.open(ConnectionSpec::new(identity, None)).unwrap());
    let of = |request: &Request| {
        let body = if request.body.is_empty() { Value::Null } else { request.json() };
        (request.line(), body)
    };
    (said, server.requests().iter().map(of).collect())
}

fn work() -> CanonicalDirectory {
    CanonicalDirectory::new("/work/项目").unwrap()
}

fn shell_off() -> ToolPolicyRecord {
    let shell = ToolPolicySelector::Tool { canonical: String::from("builtin::shell") };
    ToolPolicyRecord::new(shell, ToolPolicyState::Disabled, None).unwrap()
}

#[test]
fn a_rule_is_named_with_the_folder_and_whose_rules_are_meant() {
    let folder = work();
    let done = |_: &Request| Reply::Json(200, json!({}));
    let at = "location%5Bdirectory%5D=%2Fwork%2F%E9%A1%B9%E7%9B%AE";
    let route = |method: &str| format!("POST /api/rpc/codepuppy.tool-policy/{method}?{at}");
    let record = json!({ "selector": { "level": "tool", "canonical": "builtin::shell" }, "state": "disabled" });

    let (said, sent) = asked(done, |engine| engine.set_tool_rule(Some(&folder), ToolRulesOf::Folder, &shell_off()));
    assert_eq!((said, sent), (Ok(()), vec![(route("setRecord"), json!({ "input": { "record": record } }))]));
    let (_, sent) = asked(done, |engine| engine.set_tool_rule(Some(&folder), ToolRulesOf::Everywhere, &shell_off()));
    assert_eq!(sent[0].1, json!({ "input": { "record": record, "scope": "user" } }));

    let plugins = ToolPolicySelector::Class { class: ToolClass::Plugin };
    let (said, sent) = asked(done, |engine| engine.remove_tool_rule(Some(&folder), ToolRulesOf::Folder, &plugins));
    let selector = json!({ "level": "class", "class": "plugin" });
    assert_eq!((said, sent), (Ok(()), vec![(route("removeRecord"), json!({ "input": { "selector": selector } }))]));

    let reset = |_: &Request| Reply::Json(200, json!({ "output": { "workspace": "prj_1", "backup": "/b" } }));
    let (said, sent) = asked(reset, |engine| engine.reset_tool_rules(None, ToolRulesOf::Everywhere));
    let everywhere = json!({ "input": { "scope": "user" } });
    assert_eq!(said, Ok(String::from("prj_1")));
    assert_eq!(sent, [(String::from("POST /api/rpc/codepuppy.tool-policy/reset"), everywhere)]);
}

#[test]
fn what_the_extension_says_against_a_change_is_told_apart() {
    let folder = work();
    for (status, kind, said) in [
        (503, "ServiceUnavailable", ToolRulesError::Starting),
        (400, "quarantined", ToolRulesError::Quarantined),
        (400, "invalid-record", ToolRulesError::InvalidRule),
        (400, "rpc.invalid_input", ToolRulesError::InvalidRule),
        (400, "write-failed", ToolRulesError::NotWritten),
        (500, "RpcInternalError", ToolRulesError::NotWritten),
        (400, "other", ToolRulesError::NoAnswer),
        (404, "", ToolRulesError::NoAnswer),
    ] {
        let of =
            |engine: &EngineConnectionHandle| engine.set_tool_rule(Some(&folder), ToolRulesOf::Folder, &shell_off());
        let (answered, sent) = asked(move |_| refused(status, kind), of);
        assert_eq!((answered, sent.len()), (Err(said), 1), "{status} {kind}: sent once");
    }
    let (dropped, sent) = asked(|_| Reply::Drop, |engine| engine.tool_inventory(Some(&folder), ToolRulesOf::Folder));
    assert_eq!((dropped, sent.len()), (Err(ToolRulesError::NoAnswer), 1));
    let strange = |_: &Request| Reply::Json(200, json!({ "output": { "version": 1 } }));
    let (strange, _) = asked(strange, |engine| engine.tool_inventory(Some(&folder), ToolRulesOf::Folder));
    assert_eq!(strange, Err(ToolRulesError::Malformed));
}

/// Right after a folder was opened the RPC of its plugins is not there yet; nothing was done by then.
#[test]
fn a_folder_that_is_still_opening_is_asked_again_once_it_has_its_plugins() {
    let folder = work();
    let heard = Mutex::new(0);
    let answer = move |request: &Request| {
        if request.target.starts_with("/api/plugin") {
            return Reply::Json(200, json!({ "data": [{ "id": "codepuppy" }] }));
        }
        let mut heard = heard.lock().unwrap();
        *heard += 1;
        if *heard == 1 { refused(400, "rpc.unavailable") } else { Reply::Json(200, json!({})) }
    };
    let (said, sent) = asked(answer, |engine| engine.set_tool_rule(Some(&folder), ToolRulesOf::Folder, &shell_off()));
    assert_eq!((said, sent.len()), (Ok(()), 3));
    let without = |request: &Request| match request.target.starts_with("/api/plugin") {
        true => Reply::Json(200, json!({ "data": [{ "id": "other" }] })),
        false => refused(400, "rpc.unavailable"),
    };
    let (said, _) = asked(without, |engine| engine.tool_inventory(Some(&folder), ToolRulesOf::Folder));
    assert_eq!(said, Err(ToolRulesError::NotWired));
}
