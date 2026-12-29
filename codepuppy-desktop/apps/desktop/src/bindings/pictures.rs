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

#[cfg(test)]
#[allow(clippy::panic, clippy::unwrap_used)]
mod tests {
    use codepuppy_cloud::delivery::LocalIoFailure;
    use codepuppy_cloud::{FirstPartyCloudTool, RunPhase};
    use codepuppy_contracts::entities::{AccountId, RequestId};
    use codepuppy_contracts::primitives::{Sha256Digest, UtcTimestamp};

    use super::*;

    /// What an image tool says of one that was paid for and not saved.
    const SAID: &str = "the image was not saved; the cloud keeps it as art_1";

    fn run(delivery: Option<Delivery>) -> RunActivity {
        RunActivity {
            request_id: RequestId::new("req_1").unwrap(),
            account: AccountId::new("a").unwrap(),
            tool: FirstPartyCloudTool::ImageGenerate,
            job: None,
            phase: RunPhase::Answered,
            kind: None,
            created_at: UtcTimestamp::from_epoch_millis(0),
            order: None,
            request_body: None,
            failure: None,
            ended_at: None,
            delivery,
            answer: None,
            saved_files: vec![String::from("images/cat.png")],
            is_stopping: false,
        }
    }

    fn kept(why: NotSaved, said: &str, named: Option<&str>) -> MadePicture {
        let request = RequestId::new("req_1").unwrap();
        let outcome = PictureOutcome::Kept { request, why, said: said.to_owned(), named: named.map(str::to_owned) };
        MadePicture { prompt: String::from("a cat"), outcome }
    }

    fn drawn(is_as_made: bool) -> OnShelf {
        let picture = codepuppy_preview::Picture { width: 1, height: 1, rgba: vec![0; 4].into() };
        OnShelf::Drawn { picture, is_as_made }
    }

    /// Where `picture` is, or why it is not here and whether it can be fetched again.
    fn how(picture: &MadePicture, on_shelf: Option<&OnShelf>, run: Option<&RunActivity>) -> Result<String, String> {
        let folder = CanonicalDirectory::new("/work/alpha").unwrap();
        let file = file_of(picture, &folder, run);
        match standing(picture, file.as_ref(), on_shelf, run) {
            PictureStanding::Saved { path, .. } => Ok(path),
            PictureStanding::Kept { why, is_had, .. } => Err(format!("{why:?} {is_had}")),
            PictureStanding::Fetched => Err(String::from("fetched")),
            PictureStanding::Untold => Err(String::from("untold")),
            other => panic!("{other:?}"),
        }
    }

    /// A picture that was paid for and not saved at first is as the ledger of what was paid for says, for as long as that
    /// has it.
    #[test]
    fn a_picture_that_was_not_saved_at_first_is_as_the_ledger_says() {
        let blocked = |disk| Delivery::LocalBlocked(LocalIoFailure::Write(disk));
        let is = |why: Message, is_had: bool| Err(format!("{why:?} {is_had}"));
        for (delivery, expected) in [
            (Delivery::Saved, Ok(String::from("images/cat.png"))),
            (Delivery::Fetching, Err(String::from("fetched"))),
            (Delivery::Retrying, is(Message::PictureKeptNetwork, true)),
            (blocked(DiskFailure::NoSpace), is(Message::PictureKeptFull, true)),
            (blocked(DiskFailure::Other), is(Message::PictureKeptOther, true)),
            (Delivery::Gone, is(Message::PictureKeptGone, false)),
            (Delivery::Failed, is(Message::PictureKeptNetwork, true)),
        ] {
            let picture = kept(NotSaved::Network, SAID, None);
            assert_eq!(how(&picture, None, Some(&run(Some(delivery)))), expected, "{delivery:?}");
        }
    }

    /// Once the ledger let go of it, what lies at its place says it: a name of its own is of this one alone, and at a
    /// place that was asked for something else can lie, so there it has to be what was made.
    #[test]
    fn a_picture_the_ledger_let_go_of_is_here_when_its_file_is_the_one_that_was_made() {
        let digest = Sha256Digest::hash_bytes(b"a cat").to_hex();
        let (own, named) = (kept(NotSaved::Network, SAID, None), format!("{SAID} (sha256 {digest})"));
        let named = kept(NotSaved::Network, &named, Some("images/mine.png"));
        let place = String::from(".codepuppy/runs/art_1/artifacts/image.png");
        for (picture, is_as_made, expected) in [
            (&own, true, Ok(place.clone())),
            (&own, false, Ok(place)),
            (&named, true, Ok(String::from("images/mine.png"))),
            (&named, false, Err(String::from("untold"))),
        ] {
            assert_eq!(how(picture, Some(&drawn(is_as_made)), None), expected, "{is_as_made}");
        }
        assert_eq!(how(&own, None, None), Err(String::from("untold")), "nobody looked yet");
    }

    #[test]
    fn one_that_was_kept_while_nobody_was_signed_in_is_fetched_by_nobody() {
        let picture = kept(NotSaved::SignedOut, SAID, None);
        let said = format!("{:?} false", Message::PictureKeptSignedOut);
        assert_eq!(how(&picture, None, None), Err(said));
    }
}
