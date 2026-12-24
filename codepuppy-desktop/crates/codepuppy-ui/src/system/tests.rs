//! What is said about what the toolkit answers. The system itself is asked by `native_system` of the
//! application, where a real bundle can be made.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use rune::{Env, FileDialogOptions, Runtime, Share, el};

use super::*;

#[derive(Default)]
struct Page {
    copied: Vec<Result<(), SystemFailure>>,
    chosen: Vec<Result<Option<PathBuf>, SystemFailure>>,
    shared: Vec<Result<Option<String>, SystemFailure>>,
}

fn page() -> Runtime<Page> {
    let mut rt = Runtime::new(Page::default(), |_, _| el(), (80.0, 40.0), Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

/// The header of a picture; nothing here draws it.
fn png() -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend([0, 0, 0, 2, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
    png
}

#[test]
fn a_picture_reaches_the_clipboard_as_it_is_and_what_the_system_says_comes_back() {
    let mut rt = page();
    let copy = |rt: &mut Runtime<Page>, png: Vec<u8>| {
        let mut asked = Ok(());
        rt.update(|_, tx| asked = copy_png(tx, png, |page: &mut Page, copied, _| page.copied.push(copied)));
        asked
    };
    assert_eq!(copy(&mut rt, b"GIF89a".to_vec()), Err(SystemFailure::Unsupported));
    assert!(rt.take_copy_request().is_none(), "the clipboard keeps what it had");
    for (said, heard) in [
        (Ok(()), Ok(())),
        (Err(CopyError::Superseded), Ok(())),
        (Err(CopyError::Failed(String::from("no"))), Err(SystemFailure::Unknown)),
    ] {
        copy(&mut rt, png()).unwrap();
        let asked = rt.take_copy_request().unwrap();
        assert_eq!(asked.content().image().unwrap().png(), png());
        assert!(rt.complete_copy(asked.id().unwrap(), said));
        rt.frame(0.0);
        assert_eq!(rt.state.copied.pop(), Some(heard));
    }
}

#[test]
fn a_picture_too_large_for_the_clipboard_becomes_no_png() {
    let clear = |width: u32, height: u32| vec![0; (width * height * 4) as usize];
    assert!(png_of(2, 1, &clear(2, 1)).is_some_and(|png| ClipboardImage::from_png(png).unwrap().size() == (2, 1)));
    assert!(png_of(2, 1, &clear(1, 1)).is_none(), "these are not its pixels");
    assert!(png_of(4032, 3024, &clear(4032, 3024)).is_some(), "one colour takes next to nothing");
    // Noise takes as much as its pixels: 49 MB.
    let mut noise = 1_u32;
    let mut next = || {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        noise.to_le_bytes()
    };
    let noise: Vec<u8> = (0..4032 * 3024).flat_map(|_| next()).collect();
    assert!(png_of(4032, 3024, &noise).is_none());
}

#[test]
fn a_closed_dialog_is_no_failure_and_a_refused_one_says_so() {
    let mut rt = page();
    let ask = |rt: &mut Runtime<Page>| {
        rt.update(|_, tx| {
            tx.open_folder(FileDialogOptions::new(), |page: &mut Page, answer, _| {
                page.chosen.push(answer.map_err(|refused| refused.kind()));
            });
        });
        rt.frame(0.0);
    };
    ask(&mut rt);
    ask(&mut rt);
    rt.frame(0.0);
    assert_eq!(rt.state.chosen, [Err(SystemFailure::Unknown)], "one is open already");
    rt.resolve_file_dialog(Some(PathBuf::from("/a"))).unwrap();
    rt.frame(0.0);
    ask(&mut rt);
    rt.resolve_file_dialog(None).unwrap();
    rt.frame(0.0);
    assert_eq!(rt.state.chosen[1..], [Ok(Some(PathBuf::from("/a"))), Ok(None)]);

    rt.update(|_, tx| {
        tx.share(Share::new(), (0.0, 0.0), |page: &mut Page, shared, _| {
            page.shared.push(shared.map_err(|refused| refused.kind()));
        });
    });
    rt.frame(0.0);
    rt.frame(0.0);
    assert_eq!(rt.state.shared, [Err(SystemFailure::Gone)], "there was nothing to share");
}

#[test]
fn a_locked_screen_and_another_user_both_mean_that_the_user_left() {
    for (event, change) in [
        (PowerEvent::WillSleep, PowerChange::WillSleep),
        (PowerEvent::DidWake { user: true }, PowerChange::Woke { for_user: true }),
        (PowerEvent::DidWake { user: false }, PowerChange::Woke { for_user: false }),
        (PowerEvent::ScreenLocked, PowerChange::UserLeft),
        (PowerEvent::SessionInactive, PowerChange::UserLeft),
        (PowerEvent::ScreenUnlocked, PowerChange::UserIsBack),
        (PowerEvent::SessionActive, PowerChange::UserIsBack),
    ] {
        assert_eq!(power_change(event), Some(change), "{event:?}");
    }
}

#[test]
fn a_login_item_says_what_the_user_can_do_about_it() {
    assert_eq!(login_item_state(LoginItemStatus::Enabled), Ok(LoginItemState::On));
    assert_eq!(login_item_state(LoginItemStatus::NotFound), Ok(LoginItemState::Off), "never turned on");
    assert_eq!(login_item_state(LoginItemStatus::RequiresApproval), Ok(LoginItemState::WaitsForApproval));
    assert_eq!(login_item_state(LoginItemStatus::Unsupported), Err(SystemFailure::Unsupported));
    assert_eq!(LoginItemError::Denied(String::new()).kind(), SystemFailure::NotPermitted);
    assert_eq!(LoginItemError::Failed(String::new()).kind(), SystemFailure::Unknown);
}
