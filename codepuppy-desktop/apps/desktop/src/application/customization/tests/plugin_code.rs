//! What the page of a plugin says of its code, as the desk of the engines hears of it from an engine.

use super::*;

/// One engine runs a plugin in every folder it has open, and says with each sign of life which it does not run in some
/// folder. The host takes in the same list once. That a plugin loads in one folder takes nothing from that it does not
/// in another.
#[test]
fn a_plugin_that_loads_in_one_folder_and_not_in_another_is_not_called_ready() {
    let desk = Desk::new("two-folders");
    let mut rt = desk.start();
    press(&mut rt, "app/customize-packages");
    host(&rt).import_plugin(rt.state.window(), superpowers(), InstallScope::Global).unwrap();
    settle(&mut rt);
    press(&mut rt, "customization/consent:allow");
    open_installed(&mut rt);
    desk.runs_engine(&rt);
    let id = PackageId::new(superpowers().definition["id"].as_str().unwrap()).unwrap();
    let load = load_request(&desk, &PackageKey { id, scope: InstallScope::Global });
    let list = desk.published()["revision"].as_u64();
    let engine = AskingEngine { generation: desk.launcher.present().unwrap(), ..engine() };
    let folder = |name: &str| CanonicalDirectory::new(format!("/tmp/cp-hub-{name}")).unwrap();
    let not_run = |name: &str| PluginRefusal {
        package_id: load.package_id.clone(),
        scope_key: String::new(),
        entry_id: load.entry_id.clone(),
        directory: folder(name).as_str().to_owned(),
        code: HostCodeError::PolicyDenied,
    };
    // It asks to load it in the folder `name`, and does where it may.
    let loads = |rt: &mut Runtime<WindowShell>, name: &str, digest: &HostCodeDigest| {
        let answers = host(rt).sidecar_answers();
        let begin = HostCodeBeginRequest { directory: folder(name), digest: digest.clone(), ..load.clone() };
        let begun = answers.answer(&engine, &SidecarInbound::HostCodeBegin(begin));
        if let Some(HostReply::HostCodeBegin(HostCodeBeginReply::Admitted(attempt_id))) = begun {
            let (request_id, outcome) = (load.request_id.clone(), HostCodeOutcome::SetupComplete);
            let settled = HostCodeSettleRequest { request_id, attempt_id, outcome };
            answers.answer(&engine, &SidecarInbound::HostCodeSettle(settled)).unwrap();
        }
        // Its next load is another one.
        desk.clock.advance_millis(1);
        settle(rt);
        status(rt)
    };
    // Its next sign of life, with those it does not run.
    let beats = |rt: &mut Runtime<WindowShell>, refused: &[PluginRefusal]| {
        {
            let running = desk.launcher.engine.lock().unwrap();
            running.as_ref().unwrap().says(list, refused);
            running.as_ref().unwrap().keeps_saying(list, refused);
        }
        settle(rt);
        status(rt)
    };
    let (could_not, is_ready) = (says(Message::CustomizationWordNotLoaded), says(Message::CustomizationWordReady));

    let in_one = [not_run("one")];
    assert_eq!(beats(&mut rt, &in_one), could_not);
    assert_eq!(loads(&mut rt, "two", &load.digest), could_not, "it still does not run in the first folder");
    assert_eq!(beats(&mut rt, &in_one), could_not, "the same list is no news");
    assert_eq!(beats(&mut rt, &[]), is_ready, "off the list, it is as its loads went");

    // The host lets it load nothing but the files the user agreed to, which is so before the engine says it.
    let swapped = HostCodeDigest::Pinned { runtime_digest: Sha256Digest::hash_bytes(b"other files") };
    assert_eq!(loads(&mut rt, "one", &swapped), could_not);
    assert_eq!(loads(&mut rt, "two", &load.digest), could_not, "that was the other folder");
    assert_eq!(loads(&mut rt, "one", &load.digest), is_ready);
}
