//! A picture the assistant has the cloud make, as its chat shows it: what it was asked to show, and what came of it.

use codepuppy_contracts::entities::RequestId;
use codepuppy_contracts::primitives::Sha256Digest;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MadePicture {
    /// What was asked for, in the words of the assistant.
    pub prompt: String,
    pub outcome: PictureOutcome,
}

/// Only what the call itself says. One nobody knows the end of is no picture: whether it was paid for is not known,
/// and nobody is told to ask for it again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PictureOutcome {
    /// The cloud is at it.
    Asked,
    /// It was saved, and compared with the one the cloud has.
    Saved {
        /// The whole path.
        path: String,
        digest: Sha256Digest,
        pixels: Option<(u32, u32)>,
    },
    /// It was paid for and did not get onto this computer then. The cloud keeps it, and it is fetched again for nothing.
    Kept {
        request: RequestId,
        why: NotSaved,
        /// What was said of it, which names it as the cloud does.
        said: String,
        /// Where it was asked to be, from the project on.
        named: Option<String>,
    },
    /// Nothing was made and nothing was paid.
    Refused(PictureRefusal),
    Cancelled,
}

/// Why nothing was made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PictureRefusal {
    /// The plan of the account is used up.
    Allowance,
    /// The wallet has too little.
    Wallet,
    Suspended,
    /// Too many at once.
    Rate,
    /// It was described at too great length.
    TooLong,
    /// The cloud was not reached.
    Network,
    Other,
}

impl PictureRefusal {
    /// What the `code` of a failure says.
    pub fn of_code(code: &str) -> Self {
        match code {
            "account_allowance_exhausted" => Self::Allowance,
            "account_wallet_insufficient" => Self::Wallet,
            "account_suspended" => Self::Suspended,
            "account_admission_rate_exceeded" | "rate-limited" => Self::Rate,
            "pipeline_input_invalid" => Self::TooLong,
            "unreachable" | "not-received" | "no-cloud-endpoint" => Self::Network,
            _ => Self::Other,
        }
    }

    /// Whether money helps.
    pub const fn is_about_money(self) -> bool {
        matches!(self, Self::Allowance | Self::Wallet)
    }
}

/// Why a picture that was paid for is not on this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NotSaved {
    Network,
    /// What came is not what the cloud has.
    Incomplete,
    /// Whoever asked for it is not signed in any more.
    SignedOut,
    /// The cloud does not have it any more.
    Gone,
    /// There is no room for it here.
    Full,
    Other,
}

impl NotSaved {
    /// What the `code` of a failure says. That there is no room it does not tell apart.
    pub fn of_code(code: &str) -> Self {
        match code {
            "network" => Self::Network,
            "size-mismatch" | "sha256-mismatch" => Self::Incomplete,
            "not-authenticated" | "account-changed" => Self::SignedOut,
            "not-found" => Self::Gone,
            _ => Self::Other,
        }
    }
}

/// What became of a picture that was not saved at first, as far as the one knows who keeps what was paid for. `O` says how
/// far that is with one it still has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Since<'a, O> {
    /// It was saved, from the project on.
    Here(&'a str),
    /// It is kept until it is here, and so far it is.
    Owed(O),
    /// Nothing of it is kept any more, or the account is not here that paid for it.
    LetGo,
}

/// How it is with a picture by now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureNow<'a, O> {
    /// The cloud is at it.
    Asked,
    Cancelled,
    Refused(PictureRefusal),
    Saved {
        /// From the project on, or the whole path of one that is not in it.
        path: &'a str,
        pixels: Option<(u32, u32)>,
    },
    /// It is paid for and not here. `why` it was not saved at first.
    Owed {
        why: NotSaved,
        how: O,
    },
    /// It is paid for, and whoever did is not signed in.
    OfNobodyHere,
    /// Whether it was saved since nobody here can say.
    Untold,
}

impl MadePicture {
    /// How it is with it by now: `since` it was not saved at first, that became of it. `file` is its place from the project
    /// on, where that is known. `is_it` says whether what lies there is this picture, and is told whether that place was
    /// asked for.
    pub fn now<'a, O>(
        &'a self,
        since: Since<'a, O>,
        file: Option<&'a str>,
        is_it: impl Fn(bool) -> bool,
    ) -> PictureNow<'a, O> {
        let (why, is_named) = match &self.outcome {
            PictureOutcome::Asked => return PictureNow::Asked,
            PictureOutcome::Cancelled => return PictureNow::Cancelled,
            PictureOutcome::Refused(why) => return PictureNow::Refused(*why),
            PictureOutcome::Saved { path, pixels, .. } => {
                return PictureNow::Saved { path: file.unwrap_or(path), pixels: *pixels };
            }
            PictureOutcome::Kept { why, named, .. } => (*why, named.is_some()),
        };
        match (since, file) {
            (Since::Here(path), _) => PictureNow::Saved { path, pixels: None },
            (Since::Owed(how), _) => PictureNow::Owed { why, how },
            // It was saved since, which nobody keeps. What lies where it was asked to be can be another one.
            (Since::LetGo, Some(path)) if is_it(is_named) => PictureNow::Saved { path, pixels: None },
            (Since::LetGo, _) if why == NotSaved::SignedOut => PictureNow::OfNobodyHere,
            (Since::LetGo, _) => PictureNow::Untold,
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const PLACE: &str = "images/cat.png";

    fn made(outcome: PictureOutcome) -> MadePicture {
        MadePicture { prompt: String::from("a cat"), outcome }
    }

    fn kept(why: NotSaved, named: Option<&str>) -> MadePicture {
        let (request, said) = (RequestId::new("req_1").unwrap(), String::from("the image was not saved"));
        made(PictureOutcome::Kept { request, why, said, named: named.map(str::to_owned) })
    }

    const fn saved(path: &str) -> PictureNow<'_, u8> {
        PictureNow::Saved { path, pixels: None }
    }

    /// Whoever keeps what was paid for says it, for as long as that has it. Then what lies at its place does, where that is
    /// this picture.
    #[test]
    fn a_picture_that_was_not_saved_at_first_is_where_it_came_to_since() {
        let (own, named) = (kept(NotSaved::Network, None), kept(NotSaved::Network, Some(PLACE)));
        assert_eq!(own.now(Since::Here(PLACE), None, |_| false), saved(PLACE));
        let owed = PictureNow::Owed { why: NotSaved::Network, how: 7_u8 };
        assert_eq!(own.now(Since::Owed(7), Some(PLACE), |_| true), owed);
        // A name of its own is of that one alone. Where it was asked to be something else can lie.
        let other_lies_there = |is_named: bool| !is_named;
        assert_eq!(own.now(Since::LetGo, Some(PLACE), other_lies_there), saved(PLACE));
        assert_eq!(named.now(Since::LetGo, Some(PLACE), other_lies_there), PictureNow::<u8>::Untold);
        assert_eq!(named.now(Since::LetGo, Some(PLACE), |_| true), saved(PLACE));
        assert_eq!(own.now(Since::LetGo, None, |_| true), PictureNow::<u8>::Untold, "nobody knows where it was to be");
        let of_another = kept(NotSaved::SignedOut, None);
        assert_eq!(of_another.now(Since::LetGo, None, |_| true), PictureNow::<u8>::OfNobodyHere);
        assert_eq!(of_another.now(Since::LetGo, Some(PLACE), |_| true), saved(PLACE), "it was saved since");
    }

    #[test]
    fn a_picture_that_was_saved_is_told_by_its_place_in_the_project_and_one_outside_by_its_whole_path() {
        let (path, digest) = (format!("/work/{PLACE}"), Sha256Digest::hash_bytes(b"a cat"));
        let picture = made(PictureOutcome::Saved { path: path.clone(), digest, pixels: Some((4, 3)) });
        for (file, shown) in [(Some(PLACE), PLACE), (None, path.as_str())] {
            let now = picture.now(Since::<u8>::LetGo, file, |_| false);
            assert_eq!(now, PictureNow::Saved { path: shown, pixels: Some((4, 3)) });
        }
    }
}
