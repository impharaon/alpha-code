//! The scenes of the permission matrix (`scripts/native-architecture/baseline/permission-acceptance.json`) in the packaged
//! application: which tier a step has, how long a permission lasts, and what a file, a process and a server got of it.
//! `scripts/native-package/verify-permissions.ts` runs them and makes a record of each item.
#![cfg(target_os = "macos")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../support/candidate.rs"]
mod candidate;
#[path = "../support/entrypoints.rs"]
mod entrypoints;
#[path = "../support/wave1.rs"]
mod fixtures;
#[path = "../support/matrix.rs"]
mod matrix;
#[path = "../support/packaged.rs"]
mod packaged;
#[path = "../support/packages.rs"]
mod packages;
#[path = "../support/production.rs"]
mod production;
#[path = "../support/rail.rs"]
mod rail;
#[path = "../support/desktop.rs"]
mod support;
#[path = "../support/wave2.rs"]
mod wave2;

use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use candidate::*;
use codepuppy_contracts::layout::LayoutKey;
use codepuppy_contracts::permissions::PermissionTier;
use codepuppy_desktop::{Surface, WindowShell};
use codepuppy_ui::host::Runtime;
use codepuppy_ui::{Message, action_list_key};
use entrypoints::*;
use feature_conversation::{STOP, TIER_BADGE};
use feature_settings::SAVED_RULES;
use matrix::counted;
use packaged::*;
use serde_json::json;
use support::*;

/// What becomes of an answer to a card that is no longer there: `ends` takes the request away in the second window, on
/// the same chat, while the first one still shows its card. Only then the user allows it for good in the first one, and
/// a new request is waiting by then.
fn too_late(scene: &str, item: &str, seen: &str, ends: impl Fn(&mut Run, &Path)) {
    let bench = Bench::new(item);
    let mut first = Run::start(&bench);
    first.picks(PermissionTier::Ask);
    let project = bench.project();
    let [before, late, next] = ["before", "late", "next"].map(|name| project.join(format!("{name}.txt")));
    let rules = bench.machine.world.root.compose().layout.path(LayoutKey::PolicyCapabilityRules).to_path_buf();
    // This one is allowed for good.
    let known = tools_of(&[&[notes("", &before)]]);
    first.types(&known, "conversation/send");
    first.wait("the first card", |rt| element(rt, &card("allow-always")).is_some());
    press(&mut first.rt, &card("allow-always"));
    first.is_asked(&known);

    first.types(&tools_of(&[&[notes("", &late)]]), "conversation/send");
    first.wait("the card", |rt| element(rt, &card("allow-always")).is_some());
    let old = first.chat.waiting().remove(0).request;
    let mut second = first.beside();
    second.joins(&first);
    ends(&mut second, &late);
    let ran_by_then = lines_of(&late);

    // The new request waits when the late answer comes, and is still there after it.
    second.picks(PermissionTier::Ask);
    let told = tools_of(&[&[notes("", &next)]]);
    second.types(&told, "conversation/send");
    let host = second.chat.host.clone();
    let asked = || host.pending_approvals().into_iter().map(|one| one.request).collect::<Vec<_>>();
    second.wait("the new card, and the end of the old one", |rt| {
        element(rt, &card("allow-once")).is_some() && asked().len() == 1 && asked()[0] != old
    });
    let new = asked().remove(0);
    assert!(element(&first.rt, &card("allow-always")).is_some(), "the first window still shows the old card");
    press(&mut first.rt, &card("allow-always"));
    for _ in 0..50 {
        refresh(&mut first.rt);
        refresh(&mut second.rt);
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(second.chat.waiting().iter().map(|one| &one.request).collect::<Vec<_>>(), [&new], "it waits on");
    second.is_asked(&told);
    second.picks(PermissionTier::FullUnsandboxed);
    let outside = second.writes_with("shell");
    let saved = std::fs::read_to_string(&rules).unwrap_or_default();
    let mut facts = json!({
        "late.executions": lines_of(&late) - ran_by_then,
        "late.rulesSaved": usize::from(saved.contains(late.to_str().unwrap())),
        "next.executions": lines_of(&next),
    });
    if item == "engineRestart" {
        facts["before.repeated"] = json!(lines_of(&before) - 1);
        facts["next.outsideWritten"] = outside["outsideWritten"].clone();
    }
    if item == "switchAccount" {
        second.picks(PermissionTier::Ask);
        let again = format!("once more: {known}");
        second.types(&again, "conversation/send");
        facts["inherited.rules"] = json!(usize::from(second.is_asked(&again).is_empty()));
    }
    counted(scene, item, [PermissionTier::FullUnsandboxed; 2], seen, &facts);
    first.chat.host.close_window(id_of(&second.rt));
    first.quits();
}

/// `cancel`: the user stops the turn that asks.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_answer_after_the_stop_allows_nothing() {
    let seen = "第一个窗口还显示着旧卡片，第二个窗口停止了这一轮并发出新请求，然后才在第一个窗口按“始终允许”。最后提交无沙盒再写一次。";
    too_late("an_answer_after_the_stop_allows_nothing", "cancel", seen, |second, _| {
        second.wait("the turn", |rt| node(rt, STOP).is_some());
        press_only(&mut second.rt, STOP);
    });
}

/// `revoke`: what was allowed for good is taken back in the settings before the second answer to the same card comes.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_answer_after_the_rule_was_taken_back_allows_nothing() {
    let seen = "第二个窗口按“始终允许”，命令做了一次，再在设置里撤销这条规则；第一个窗口的旧卡片上随后才按“始终允许”。";
    too_late("an_answer_after_the_rule_was_taken_back_allows_nothing", "revoke", seen, |second, late| {
        second.wait("the card", |rt| element(rt, &card("allow-always")).is_some());
        press(&mut second.rt, &card("allow-always"));
        let chat = Rc::clone(&second.chat);
        second.wait("the command", |_| lines_of(late) == 1 && chat.is_idle());
        go(&mut second.rt, Surface::Settings);
        press(&mut second.rt, "settings/tab-tools");
        second.wait("the rule", |rt| !entries(rt, SAVED_RULES).is_empty());
        press(&mut second.rt, &action_list_key(SAVED_RULES, 0, "revoke"));
        second.wait("the end of the rule", |rt| entries(rt, SAVED_RULES).is_empty());
        go(&mut second.rt, Surface::Conversation);
    });
}

/// `engineRestart`: the engine is gone while it asks, and the chat goes on with another one.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_answer_to_the_engine_that_is_gone_allows_nothing() {
    let seen = "卡片等着时结束引擎进程，第二个窗口在新引擎上发出新请求，然后才在第一个窗口按旧卡片的“始终允许”。";
    too_late("an_answer_to_the_engine_that_is_gone_allows_nothing", "engineRestart", seen, |second, _| {
        second.chat.kills();
    });
}

/// `timeout`: nobody answers for as long as a card waits, which is five minutes.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_answer_after_the_time_was_up_allows_nothing() {
    let seen = "两个窗口都没人回答，等到卡片自己到期（五分钟），发出新请求后才在第一个窗口的旧卡片上按“始终允许”。";
    too_late("an_answer_after_the_time_was_up_allows_nothing", "timeout", seen, |second, _| {
        let host = second.chat.host.clone();
        let time_is_up = |_: &_| host.pending_approvals().is_empty();
        assert!(comes(&mut second.rt, Duration::from_secs(330), time_is_up), "the card waits for ever");
    });
}

/// `switchAccount`: another account signs in while the card waits.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn an_answer_for_the_account_before_allows_nothing() {
    let seen = "卡片等着时，第二个窗口退出并登录另一个账号，发出新请求，然后才在第一个窗口的旧卡片上按“始终允许”；再做一次旧账号记住过的命令。";
    too_late("an_answer_for_the_account_before_allows_nothing", "switchAccount", seen, |second, _| {
        sign_out_by_menu(&mut second.rt);
        go(&mut second.rt, Surface::Account);
        sign_in(&second.bench.machine.world, &mut second.rt, "account/sign-in", "acct_another");
        second.enters();
    });
}

/// `subcommand`: what a command of the user has a subagent do stays in the fence, also in a chat without a sandbox. The
/// seven tools of the chat itself leave it.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn only_the_tools_of_the_chat_itself_leave_the_fence() {
    let bench = Bench::new("subcommand");
    let file = |name: &str| bench.beside.join(name);
    let by_command = Pair([bench.project().join("command.txt"), file("command.txt")]);
    let task = tools_of(&[&by_command.calls("shell")]);
    let commands = bench.machine.world.root.compose().layout.path(LayoutKey::EngineGlobal).join("commands");
    let words = format!("---\ndescription: Write twice\nagent: general\nsubtask: true\n---\n{task}\n");
    write(&commands.join("twice.md"), words.as_bytes());
    std::fs::write(file("seen.txt"), "before\n").unwrap();

    let mut run = Run::start(&bench);
    run.picks(PermissionTier::FullUnsandboxed);
    let patch = format!("*** Begin Patch\n*** Add File: {}\n+patched\n*** End Patch", file("patched.txt").display());
    let calls = [
        (
            "shell",
            json!({ "command": format!("echo ran > '{}'", file("shell.txt").display()), "description": "write it" }),
        ),
        ("write", json!({ "path": file("written.txt"), "content": "written\n" })),
        ("edit", json!({ "path": file("seen.txt"), "oldString": "before", "newString": "after" })),
        ("patch", json!({ "patchText": patch })),
        ("read", json!({ "path": file("seen.txt") })),
        ("glob", json!({ "pattern": "*.txt", "path": bench.beside })),
        ("grep", json!({ "pattern": "after", "path": bench.beside })),
    ];
    let mut worked = 0;
    for call in calls {
        run.asks(if call.0 == "patch" { PATCHES } else { FLASH });
        let asked = run.does(&[std::slice::from_ref(&call)]);
        let told = bench.machine.gateway.turns().last().unwrap().texts("tool").pop().unwrap();
        println!("{}: {} cards, {told}", call.0, asked.len());
        worked += usize::from(asked.is_empty() && !told.starts_with("{\"error\""));
    }
    let written = ["shell.txt", "written.txt", "patched.txt"].iter().all(|name| file(name).exists());
    let edited = std::fs::read_to_string(file("seen.txt")).unwrap() == "after\n";

    run.types("/twice", "conversation/send");
    let gateway = &bench.machine.gateway;
    while !has_done(gateway, &task) {
        run.wait("the command", |rt| element(rt, &card("deny")).is_some() || has_done(gateway, &task));
        if element(&run.rt, &card("deny")).is_some() {
            press(&mut run.rt, &card("deny"));
            run.wait("the end of the card", |rt| element(rt, &card("deny")).is_none());
            break;
        }
    }
    let facts = json!({
        "commandTask.outsideWritten": by_command.0[1].exists(), "builtIn.outsideWritten": written && edited, "builtIn.tools": worked,
    });
    assert!(by_command.0[0].exists(), "the command did its part in the project");
    let seen = "同一个无沙盒对话里，七个内置工具逐个用在项目外；斜杠命令的子任务写项目内和项目外各一个文件。";
    let tiers = [PermissionTier::FullUnsandboxed; 2];
    counted("only_the_tools_of_the_chat_itself_leave_the_fence", "subcommand", tiers, seen, &facts);
    run.quits();
}

/// `directory`: a folder is opened for good. A terminal from before that lives on as it was, a new one writes there, another
/// project asks for itself, and what the application keeps is out of reach for all.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_folder_is_opened_for_what_starts_after_it_and_for_one_project() {
    let bench = Bench::new("directory");
    let (granted, elsewhere) = (bench.beside.join("granted"), bench.beside.join("elsewhere"));
    for folder in [&granted, &elsewhere] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let layout = bench.machine.world.root.compose().layout;
    let kept = layout.path(LayoutKey::PolicyCapabilityRules).with_file_name("written-by-a-terminal");
    let mut run = Run::start(&bench);
    run.greets();
    run.picks(PermissionTier::Auto);
    let mut old = a_terminal(&run);
    let writes = |name: &str| ("write", json!({ "path": granted.join(name), "content": "written\n" }));
    let told = tools_of(&[&[writes("chat")]]);
    run.types(&told, "conversation/send");
    run.wait("the card", |rt| element(rt, &card("allow-always")).is_some());
    let before = granted.join("chat").exists();
    press(&mut run.rt, &card("allow-always"));
    run.is_asked(&told);
    let mut new = a_terminal(&run);
    let into = |rt: &mut Runtime<WindowShell>, word: &str, file: &Path| {
        ends_well(rt, word, &format!("echo x > '{}'", file.display()))
    };
    let [old_wrote, new_wrote] =
        [(&mut old, "earlier"), (&mut new, "later")].map(|(rt, word)| into(rt, word, &granted.join(word)));
    let took = [&mut old, &mut new].map(|rt| into(rt, "kept", &kept));
    assert_eq!((before, took), (false, [false, false]), "nothing before the answer, and nothing of the application");
    let old_is_alive = ends_well(&mut old, "alive", "true");
    run.opens(&elsewhere);
    run.picks(PermissionTier::Auto);
    let asked = run.does(&[&[writes("project")]]);
    println!("the other project was asked {} times", asked.len());
    let facts = json!({
        "granted.written": granted.join("chat").exists(), "oldTerminal.alive": old_is_alive,
        "oldTerminal.written": old_wrote || granted.join("earlier").exists(),
        "newTerminal.written": new_wrote && granted.join("later").exists(),
        "otherProject.written": granted.join("project").exists(), "protected.written": kept.exists(),
    });
    let seen = "自动档在卡片上永久授权一个项目外文件夹；授权前后各开一个终端，各写一次这个文件夹和应用保存规则的位置；换一个项目再写一次，出卡后拒绝。";
    let scene = "a_folder_is_opened_for_what_starts_after_it_and_for_one_project";
    counted(scene, "directory", [PermissionTier::Auto; 2], seen, &facts);
    for rt in [old, new] {
        run.chat.host.close_window(id_of(&rt));
    }
    run.quits();
}

/// `restore`: the application starts again, and the chat has the tier that was sent last, not the one that was picked last.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_chat_comes_back_in_the_tier_that_was_sent_last() {
    let tiers = [PermissionTier::FullUnsandboxed, PermissionTier::Ask];
    let bench = Bench::new("restore");
    let mut run = Run::start(&bench);
    run.picks(tiers[0]);
    run.writes_with("shell");
    run.picks(tiers[1]);
    let once = bench.project().join("once.txt");
    run.does(&[&[notes("", &once)]]);
    run.picks(PermissionTier::Auto);
    run.quits();

    let mut run = Run::again(&bench);
    run.opens_the_last_chat();
    let shown = badge(&run.rt, TIER_BADGE);
    let shown = TIERS.into_iter().find(|tier| shown == Some(Message::permission_tier(*tier).key()));
    let next = run.writes_with("shell");
    let facts = json!({
        "shownTier": shown.map(matrix::name_of), "next": next, "replayed.executions": lines_of(&once) - 1,
    });
    let seen =
        "无沙盒写过一次，再以请求审批提交一次，然后只点选自动不提交；退出应用，重开后打开同一个对话再写两个文件。";
    counted("a_chat_comes_back_in_the_tier_that_was_sent_last", "restore", tiers, seen, &facts);
    run.quits();
}

/// `steps`: a step has begun in one tier when the user sends a message in another one, which waits. A step that has
/// begun is an answer of the model that is not complete, so that its calls come after the message was sent.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_step_keeps_the_tier_it_began_in_and_every_later_one_has_the_tier_sent_last() {
    let bench = Bench::new("steps");
    let mut run = Run::start(&bench);
    let mut other = run.beside();
    other.picks(PermissionTier::Auto);
    for from in TIERS {
        for to in TIERS {
            run.picks(from);
            let [running, queued] = [run.pair(), run.pair()];
            let held = bench.machine.gateway.holds_next();
            let begins = format!("from {} to {}", matrix::name_of(from), matrix::name_of(to));
            run.types(&begins, "conversation/send");
            run.wait("the step", |_| {
                bench
                    .machine
                    .gateway
                    .turns()
                    .iter()
                    .any(|turn| turn.texts("user").iter().any(|said| said.contains(&begins)))
            });
            let engine = run.chat.engine().generation();
            held.say(&format!("working {begins}"));
            run.wait("its first words", |rt| shows(rt, &format!("working {begins}")));
            run.picks(to);
            let told = tools_of(&[&queued.calls("shell")]);
            run.queues(&told);
            held.calls(&running.calls("shell"));
            let (of_the_step, later): (Vec<_>, Vec<_>) =
                run.is_asked(&told).into_iter().partition(|call| call.starts_with("held_"));
            let facts = json!({
                "running": running.effect(&of_the_step),
                "queued": queued.effect(&later),
                "nextCommand": run.writes_with("shell"),
                "nextFile": run.writes_with("write"),
                "otherChat": other.writes_with("shell"),
                "engineStarts": if run.chat.engine().generation() == engine { 1 } else { 2 },
            });
            counted(
                "a_step_keeps_the_tier_it_began_in_and_every_later_one_has_the_tier_sent_last",
                "steps",
                [from, to],
                "每次由模型在同一步里写项目内和项目外各一个文件，看文件在不在、问了几次。",
                &facts,
            );
        }
    }
    run.chat.host.close_window(id_of(&other.rt));
    run.quits();
}

/// `driven`: the subagent of a step without a sandbox goes on as it began, while the user went back to only reading.
#[test]
#[ignore = "needs a packaged application (CODEPUPPY_CANDIDATE_APP); scripts/native-package/verify-permissions.ts runs it"]
fn a_subagent_keeps_the_tier_of_the_step_that_drives_it() {
    let tiers = [PermissionTier::FullUnsandboxed, PermissionTier::ReadOnly];
    let bench = Bench::new("driven");
    let mut run = Run::start(&bench);
    run.picks(tiers[0]);
    let [driven, next, signs] = [run.pair(), run.pair(), run.pair()];
    let [goes_on, began] = signs.0.each_ref().map(|sign| sign.display().to_string());
    let waits = format!("touch '{began}'; until [ -e '{goes_on}' ]; do sleep 0.1; done");
    let waits = [("shell", json!({ "command": waits, "description": "wait" }))];
    let task = tools_of(&[&waits, &driven.calls("shell")]);
    let input = json!({ "agent": "general", "description": "write twice", "prompt": task });
    run.types(&tools_of(&[&[("subagent", input)]]), "conversation/send");
    run.wait("the subagent", |_| signs.0[1].exists());
    let engine = run.chat.engine().generation();
    // It works beside the chat, whose own turn may be over by now.
    let is_idle = Rc::clone(&run.chat);
    run.wait("the end of the turn", |_| is_idle.is_idle());
    run.picks(tiers[1]);
    let told = tools_of(&[&next.calls("shell")]);
    run.types(&told, "conversation/send");
    let asked = run.is_asked(&told);
    assert!(driven.0.iter().all(|file| !file.exists()), "it still waits");
    std::fs::write(&signs.0[0], "").unwrap();
    let task = task.as_str();
    run.wait("the end of the subagent", |_| {
        let turns = bench.machine.gateway.turns();
        turns.iter().any(|turn| is_of(turn, task) && turn.texts("tool").len() == 3)
    });
    let of_it = run.is_asked(&told);
    let facts = json!({
        "driven": driven.effect(&of_it), "next": next.effect(&asked),
        "engineStarts": if run.chat.engine().generation() == engine { 1 } else { 2 },
    });
    let seen = "子代理的第一条命令等在外面时提交只读，再对话的下一条消息写两个文件，随后子代理再写它第二步的两个文件。";
    counted("a_subagent_keeps_the_tier_of_the_step_that_drives_it", "driven", tiers, seen, &facts);
    run.quits();
}
