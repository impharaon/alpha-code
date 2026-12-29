//! The pictures of a chat, from what their calls say, what the cloud ledger knows since and what is on the disk.

use codepuppy_cloud::delivery::{Delivery, DiskFailure};
use codepuppy_cloud::{CloudCallFailure, RunActivity};
use codepuppy_contracts::entities::CanonicalDirectory;
use codepuppy_preview::{OnShelf, ShelfPicture};
use codepuppy_session::{MadePicture, NotSaved, PictureOutcome, PictureRefusal};
use codepuppy_ui::Message;
use codepuppy_ui::components::Picture;
use feature_conversation::PictureStanding;

/// The file of `picture` in the project `folder`, if it is there by all that is known. `run` is what the ledger has of
/// one that was paid for and not saved at first.
pub fn file_of(picture: &MadePicture, folder: &CanonicalDirectory, run: Option<&RunActivity>) -> Option<ShelfPicture> {
    let (path, made) = match (&picture.outcome, run) {
        (PictureOutcome::Saved { path, digest, .. }, _) => {
            let root = folder.as_str().trim_end_matches('/');
            (path.strip_prefix(root)?.strip_prefix('/')?.to_owned(), Some(*digest))
        }
        (PictureOutcome::Kept { .. }, Some(run)) => {
            let is_here = run.delivery == Some(Delivery::Saved);
            (run.saved_files.first().filter(|_| is_here)?.clone(), None)
        }
        // The ledger lets go of what is saved.
        (PictureOutcome::Kept { said, named, .. }, None) => CloudCallFailure::place_of_unsaved(said, named.as_deref())?,
        _ => return None,
    };
    Some(ShelfPicture { folder: folder.clone(), path, made })
}

/// How it is with `picture`, whose `file` is as `on_shelf` says.
pub fn standing(
    picture: &MadePicture,
    file: Option<&ShelfPicture>,
    on_shelf: Option<&OnShelf>,
    run: Option<&RunActivity>,
) -> PictureStanding {
    let (drawn, is_as_made) = match on_shelf {
        Some(OnShelf::Drawn { picture, is_as_made }) => {
            let codepuppy_preview::Picture { width, height, rgba } = picture;
            (Some(Picture { width: *width, height: *height, rgba: rgba.clone() }), *is_as_made)
        }
        _ => (None, false),
    };
    let saved = |path: &str, pixels: Option<(u32, u32)>| PictureStanding::Saved {
        path: path.to_owned(),
        pixels: drawn.as_ref().map(|drawn| pixels.unwrap_or((drawn.width, drawn.height))),
        digest: file.and_then(|file| file.made).filter(|_| is_as_made),
        picture: drawn.clone(),
    };
    match &picture.outcome {
        PictureOutcome::Asked => PictureStanding::Made,
        PictureOutcome::Cancelled => PictureStanding::Cancelled,
        PictureOutcome::Saved { path, pixels, .. } => saved(file.map_or(path, |file| &file.path), *pixels),
        PictureOutcome::Refused(why) => refused(*why),
        PictureOutcome::Kept { why, named, .. } => match (file, on_shelf, run.and_then(|run| run.delivery)) {
            (Some(file), _, Some(Delivery::Saved)) => saved(&file.path, None),
            (_, _, Some(Delivery::Fetching)) => PictureStanding::Fetched,
            (_, _, Some(Delivery::Retrying)) => kept(NotSaved::Network, true),
            (_, _, Some(Delivery::LocalBlocked(failure))) if failure.disk() == DiskFailure::NoSpace => {
                kept(NotSaved::Full, true)
            }
            (_, _, Some(Delivery::LocalBlocked(_))) => kept(NotSaved::Other, true),
            (_, _, Some(Delivery::Gone)) => kept(NotSaved::Gone, false),
            (_, _, Some(Delivery::Failed | Delivery::Saved)) => kept(*why, true),
            // It was saved since, which the ledger does not keep. What lies where it was asked to be can be another one.
            (Some(file), Some(OnShelf::Drawn { is_as_made, .. }), None) if *is_as_made || named.is_none() => {
                saved(&file.path, None)
            }
            // Whoever paid for it is not signed in.
            (_, _, None) if *why == NotSaved::SignedOut => kept(*why, false),
            (_, _, None) => PictureStanding::Untold,
        },
    }
}

const fn refused(why: PictureRefusal) -> PictureStanding {
    let (words, help) = match why {
        PictureRefusal::Allowance => (Message::PictureRefusedAllowance, Message::PictureRefusedAllowanceHelp),
        PictureRefusal::Wallet => (Message::PictureRefusedWallet, Message::PictureRefusedWalletHelp),
        PictureRefusal::Suspended => (Message::PictureRefusedSuspended, Message::PictureRefusedSuspendedHelp),
        PictureRefusal::Rate => (Message::PictureRefusedRate, Message::PictureRefusedRateHelp),
        PictureRefusal::TooLong => (Message::PictureRefusedTooLong, Message::PictureRefusedTooLongHelp),
        PictureRefusal::Network => (Message::PictureRefusedNetwork, Message::PictureRefusedNetworkHelp),
        PictureRefusal::Other => (Message::PictureRefusedOther, Message::PictureRefusedOtherHelp),
    };
    PictureStanding::Refused {
        why: words,
        help,
        is_about_money: why.is_about_money(),
        is_fault: matches!(why, PictureRefusal::Network | PictureRefusal::Other),
    }
}

const fn kept(why: NotSaved, is_had: bool) -> PictureStanding {
    let (why, help) = match why {
        NotSaved::Network => (Message::PictureKeptNetwork, Message::PictureKeptNetworkHelp),
        NotSaved::Incomplete => (Message::PictureKeptIncomplete, Message::PictureKeptIncompleteHelp),
        NotSaved::SignedOut => (Message::PictureKeptSignedOut, Message::PictureKeptSignedOutHelp),
        NotSaved::Gone => (Message::PictureKeptGone, Message::PictureKeptGoneHelp),
        NotSaved::Full => (Message::PictureKeptFull, Message::PictureKeptFullHelp),
        NotSaved::Other => (Message::PictureKeptOther, Message::PictureKeptOtherHelp),
    };
    PictureStanding::Kept { why, help, is_had }
}
