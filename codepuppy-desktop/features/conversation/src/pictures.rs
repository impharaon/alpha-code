//! A picture the assistant had made: it stands under the answer of its turn, with what can be done with it.

use codepuppy_contracts::entities::PartId;
use codepuppy_contracts::primitives::Sha256Digest;
use codepuppy_ui::components::{Button, ButtonLook, Picture, PictureCard, PictureSign, PictureTray};
use codepuppy_ui::theme::Tone;
use codepuppy_ui::{ChoiceLabel, I18nCatalog, Message, Node, UiIntent, nodes};

use crate::turns::{item_key, mark};
use crate::{TimeView, TimelineItemView, TimelineRowView};

/// The presses on one: which of [`PicturePress`] of which call.
pub(crate) const MADE_PICTURES: &str = "conversation/made-pictures";
/// The most characters of its description a picture is called by.
const NAME: usize = 80;

/// A picture a call has the cloud make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MadePictureView {
    /// What it was asked to show.
    pub prompt: String,
    pub standing: PictureStanding,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PictureStanding {
    /// The cloud is at it.
    Made,
    /// It is paid for and on its way here.
    Fetched,
    Saved {
        /// Where, from the folder of the chat on.
        path: String,
        /// `None` until it was read, and when it is not there any more.
        picture: Option<Picture>,
        pixels: Option<(u32, u32)>,
        /// Of its file, while that is what the cloud made.
        digest: Option<Sha256Digest>,
    },
    /// It is paid for and not here.
    Kept {
        why: Message,
        help: Message,
        /// Whether it can be fetched again.
        is_had: bool,
    },
    Refused {
        why: Message,
        help: Message,
        /// Whether money helps.
        is_about_money: bool,
        /// Nothing the user or the account did is in the way.
        is_fault: bool,
    },
    Cancelled,
    /// Whether it was saved since nobody here can say, so nothing is said of it.
    Untold,
}

/// What a press on one asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PicturePress {
    /// See it as large as there is room.
    View,
    /// Put a copy where the user wants it.
    SaveCopy,
    /// Open it with what the system has for it.
    Open,
    /// Get it from the cloud again, for nothing.
    FetchAgain,
    TopUp,
}

impl PicturePress {
    const ALL: [Self; 5] = [Self::View, Self::SaveCopy, Self::Open, Self::FetchAgain, Self::TopUp];

    /// Whether the card of `picture` has it.
    const fn is_offered(self, picture: &MadePictureView) -> bool {
        match (self, &picture.standing) {
            (Self::View | Self::SaveCopy | Self::Open, PictureStanding::Saved { picture, .. }) => picture.is_some(),
            (Self::FetchAgain, PictureStanding::Kept { is_had, .. }) => *is_had,
            (Self::TopUp, PictureStanding::Refused { is_about_money, .. }) => *is_about_money,
            _ => false,
        }
    }

    fn intent(self, part: &PartId) -> UiIntent {
        let number = Self::ALL.iter().position(|press| *press == self).unwrap_or_default();
        UiIntent::Choose { listbox: MADE_PICTURES, index: mark(part) | number }
    }
}

/// What the press `number` on `row` asks for, if its card has that now.
pub(crate) fn pressed(row: &TimelineRowView, number: usize) -> Option<PicturePress> {
    let TimelineItemView::ToolCard(card) = &row.item else { return None };
    let (picture, press) = (card.picture.as_deref()?, *PicturePress::ALL.get(number)?);
    press.is_offered(picture).then_some(press)
}

/// The card of `picture`, which the call `part` had made; `time` is when. None for one nothing is said of.
pub(crate) fn card(part: &PartId, picture: &MadePictureView, time: TimeView, catalog: &I18nCatalog) -> Option<Node> {
    let key = format!("{}:picture", item_key(part));
    let button = |press: PicturePress, name: &str, words: Message| {
        Button::new(format!("{key}:{name}"), words).sm().press(press.intent(part))
    };
    let card = PictureCard::new(key.clone(), Message::PictureTitle, picture.prompt.clone());
    let source = (Message::PictureFactSource.into(), Message::PictureFactSourceValue.into());
    let card = match &picture.standing {
        PictureStanding::Made => {
            let card = card.state(PictureSign::Live, Message::PictureMaking).since(time.since());
            return Some(card.place(PictureTray::Empty(None)).hint(Message::PictureHint).into());
        }
        PictureStanding::Fetched => {
            let place = PictureTray::Empty(Some(Message::PicturePlaceSaving.into()));
            return Some(card.state(PictureSign::Busy, Message::PictureSaving).place(place).into());
        }
        PictureStanding::Saved { path, picture: shown, pixels, digest } => {
            let name: String = picture.prompt.chars().take(NAME).collect();
            let check = digest.as_ref().map(|digest| {
                let (digest, same) = (digest.to_hex(), catalog.text(Message::PictureFactCheckOk));
                let (first, last) = (digest.get(..4).unwrap_or_default(), digest.get(60..).unwrap_or_default());
                (Message::PictureFactCheck.into(), format!("{same} sha256 {first}…{last}").into())
            });
            let file: (ChoiceLabel, ChoiceLabel) = (Message::PictureFactFile.into(), path.clone().into());
            let card = card.details([Some(file), check, Some(source)].into_iter().flatten().collect());
            let Some(shown) = shown else { return Some(card.into()) };
            card.place(PictureTray::Shown {
                picture: shown.clone(),
                name: catalog.filled(Message::PictureViewOf, &name).into(),
                press: PicturePress::View.intent(part),
            })
            .measures(pixels.map(|(width, height)| format!("{width} × {height}")))
            .actions(nodes![
                button(PicturePress::View, "view", Message::PictureView),
                button(PicturePress::SaveCopy, "save", Message::PictureSaveTo),
                button(PicturePress::Open, "open", Message::PictureOpen),
            ])
        }
        PictureStanding::Kept { why, help, is_had } => {
            let again = is_had.then(|| {
                button(PicturePress::FetchAgain, "again", Message::PictureFetchAgain).look(ButtonLook::Primary).into()
            });
            card.state(PictureSign::Failed, Message::PictureNotSaved)
                .place(PictureTray::Empty(Some(Message::PicturePlaceInCloud.into())))
                .notice(Tone::Danger, *why, *help)
                .actions(again.into_iter().collect())
                .details(vec![source])
        }
        PictureStanding::Refused { why, help, is_about_money, is_fault } => {
            let (sign, tone) =
                if *is_fault { (PictureSign::Failed, Tone::Danger) } else { (PictureSign::Warning, Tone::Warning) };
            let top_up = is_about_money
                .then(|| button(PicturePress::TopUp, "top-up", Message::PictureTopUp).look(ButtonLook::Primary).into());
            let card = card.state(sign, Message::PictureRefused).notice(tone, *why, *help);
            card.actions(top_up.into_iter().collect()).details(vec![source])
        }
        PictureStanding::Cancelled => card
            .state(PictureSign::Quiet, Message::PictureCancelled)
            .notice(Tone::Neutral, Message::PictureCancelledTitle, None::<Message>)
            .details(vec![source]),
        PictureStanding::Untold => return None,
    };
    Some(card.into())
}
