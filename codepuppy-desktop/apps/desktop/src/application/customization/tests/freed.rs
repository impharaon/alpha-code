//! What 立即回收 of the settings leaves to the engines: each goes by the list it has read, whatever is installed by then.

use codepuppy_contracts::layout::LayoutKey;

use super::*;

/// The user removes an extension while the list the engines go by cannot be written, and has everything removed that no
/// extension needs. That takes nothing from an engine: neither what the list still names, which the next one reads, nor
/// what one that runs has read of it once another list is there. When that one has ended it goes like anything else.
#[test]
fn freeing_storage_takes_no_extension_from_an_engine_that_still_has_it() {
    let desk = Desk::new("freed-under-an-engine");
    let offer = Offer::connector(false);
    let (key, file) = (offer.key(), desk.tree(&offer.definition).join("README.md"));
    let mut rt = start_offering(&desk, std::slice::from_ref(&offer));
    install_first(&mut rt);
    desk.runs_engine(&rt);
    let mut settings = host(&rt).open_window(Surface::Settings).headless((960.0, 4000.0), Env::new(false, 2.0));
    settings.frame(0.0);
    press(&mut settings, "settings/tab-memory");
    let layout = desk.compose().layout;
    // Something else is there that nobody needs, so that there is something to press for.
    let mut frees = || {
        let left = layout.path(LayoutKey::Packages).join("0".repeat(64)).join("left");
        write_durable(&left, b"x", Confidentiality::Ordinary, &PlatformWriteHardening).unwrap();
        press(&mut settings, "settings/storage-check");
        press(&mut settings, "settings/storage-free");
        assert!(!left.exists());
        let row = page(&settings).component::<SettingRow>("settings/storage-unneeded").unwrap().clone();
        (told(&row.description.unwrap()), file.exists())
    };
    let said = |freed: usize, all: usize| format!("已回收 {freed} 个 · 共 {all} 个 · 已安装的扩展不受影响");
    let folder = layout.path(LayoutKey::RuntimeSnapshot).parent().unwrap().to_string_lossy().into_owned();
    let allow = |mode: &str| run_tool("/bin/chmod", &[mode, &folder], &desk.root);

    allow("500");
    open_installed(&mut rt);
    choose(&mut rt, Message::CustomizationRemove);
    let freed = frees();
    allow("700");
    assert_eq!((error(&rt), desk.installed_count()), (Some(CustomizationError::SnapshotUnpublished.into()), 0));
    assert!(desk.published_package(&key).is_some(), "the engines still go by the list that names it");
    assert_eq!(freed, (said(1, 1), true));

    // The next change is published, and that one with it.
    install_for(&rt, LedgerScope::Global, notes_plugin());
    assert!(desk.published_package(&key).is_none());
    assert_eq!(frees(), (said(1, 2), true), "the engine that runs has read the list before");
    desk.launcher.generation.store(0, Ordering::SeqCst);
    assert_eq!(frees(), (said(2, 1), false), "none is there any more that did");
}

/// What an engine is answered with keeps the store of the list, and what runs the connectors keeps the engines. If the
/// one kept the other as well, neither would go, and the data root would stay taken after the application has ended.
#[test]
fn whoever_keeps_the_list_of_the_packages_keeps_no_engine_with_it() {
    let desk = Desk::new("list-keeps-no-engine");
    let without_one = Arc::strong_count(&desk.launcher);
    let rt = desk.start();
    let list = host(&rt).core.borrow().extensions.runtime_snapshot().clone();
    drop(rt);
    assert_eq!(Arc::strong_count(&desk.launcher), without_one);
    drop(list);
}
