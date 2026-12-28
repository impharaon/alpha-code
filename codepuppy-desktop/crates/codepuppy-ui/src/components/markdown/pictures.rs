//! The pictures of an answer. The released client shows them as a browser does: in the line, a point for each
//! pixel, their lower edge where the letters stand.

use std::rc::Rc;
use std::sync::Arc;

use rune::text::measure_inline;
use rune::{
    El, ImageCache, InlineAlign, InlineBox, PointerHandler, PopupItem, PopupMenu, SurfaceFit, TextDecoration,
    TextStyle, Tx, el, rich,
};

use super::blocks::Page;
use super::parse::{Block, Image, Length, Look, Words, each_words};
use crate::components::draw::Picture;
use crate::i18n::Message;
use crate::icons::{IconName, icon};
use crate::render::{UiIntent, raster_pixels};

/// The mark before the words of a picture that cannot be shown.
const BROKEN: f32 = 16.0;

/// The pictures that came, by their addresses, and `None` for one that cannot be shown.
pub(super) type Known = Vec<(String, Option<Picture>)>;

/// The pictures a page has for an answer.
pub(super) struct Pictures<'a> {
    /// The list that a press on one is sent with.
    pub list: &'static str,
    pub known: &'a Known,
    /// The addresses of all that are loaded, in their order.
    pub addresses: Vec<&'a str>,
}

/// A picture in a line, or the words in its place.
pub(super) struct Drawn {
    pub size: [f32; 2],
    pub align: InlineAlign,
    pub el: El,
}

/// The addresses of the pictures in `blocks` that are loaded, each once: of the web only what is read in
/// secret, and what is written into the text itself.
pub(super) fn addresses(blocks: &[Block]) -> Vec<&str> {
    let mut addresses = Vec::new();
    each_words(blocks, &mut |words| {
        for Image { address, .. } in &words.images {
            let scheme = address.split_once(':').map_or("", |(scheme, _)| scheme);
            let is_loaded = ["https", "data"].iter().any(|loaded| scheme.eq_ignore_ascii_case(loaded));
            if is_loaded && !addresses.contains(&&**address) {
                addresses.push(address);
            }
        }
    });
    addresses
}

/// How large `picture` is shown: as it is or as it was written to be, and no wider than `room`.
fn size(image: &Image, picture: &Picture, room: Option<f32>) -> [f32; 2] {
    let [width, height] = [picture.width, picture.height].map(|side| side.max(1) as f32);
    let shape = width / height;
    let points = |length: Option<Length>, whole: Option<f32>| match length? {
        Length::Points(points) => Some(f32::from(points)),
        Length::Percent(share) => Some(whole? * f32::from(share) / 100.0),
    };
    let [width, height] = match (points(image.width, room), points(image.height, None)) {
        (Some(width), Some(height)) => [width, height],
        (Some(width), None) => [width, width / shape],
        (None, Some(height)) => [height * shape, height],
        (None, None) => [width, height],
    };
    let share = room.map_or(1.0, |room| (room / width.max(1.0)).min(1.0));
    [width * share, height * share]
}

/// Copies `picture` itself. It is made ready for that when somebody asks.
fn copy(picture: &Picture, tx: &mut Tx) {
    let ready = ImageCache::new(Arc::new(|| {})).rgba(picture.width, picture.height, Arc::clone(&picture.rgba));
    if ready.wait().is_ok() {
        tx.copy_image(&ready);
    }
}

impl Page<'_> {
    /// `image` as it stands in a line of `style`, at most `room` wide. There is nothing yet of one on its way,
    /// and nothing to say of one that cannot be shown and has no words.
    pub(super) fn picture(&self, image: &Image, style: TextStyle, room: Option<f32>) -> Option<Drawn> {
        let number = |pictures: &Pictures<'_>| pictures.addresses.iter().position(|other| *other == image.address);
        let loaded = self.pictures.as_ref().and_then(|pictures| Some((pictures, number(pictures)?)));
        let picture = match &loaded {
            Some((pictures, _)) => pictures.known.iter().find(|(address, _)| *address == image.address)?.1.as_ref(),
            None => None,
        };
        let mut drawn = match picture {
            Some(picture) => {
                let shown = raster_pixels(picture.width, picture.height, &picture.rgba);
                let el = el().pixels_fit(&shown, SurfaceFit::Stretch);
                Drawn { size: size(image, picture, room), align: InlineAlign::Baseline, el }
            }
            None if image.words.is_empty() => return None,
            None => self.words_of(image, style, room),
        };
        if let Some((pictures, index)) = loaded {
            let save = UiIntent::Choose { listbox: pictures.list, index: self.first + index };
            drawn.el = self.with_menu(drawn.el, picture, save);
        }
        drawn.el = drawn.el.key(format!("{}:image{}", self.key, image.number));
        if !image.title.is_empty() {
            drawn.el = drawn.el.help(&*image.title);
        }
        Some(drawn)
    }

    /// What `image` shows, in words, after the mark that it cannot be shown. They are not selected with the
    /// words around, as a picture is not.
    fn words_of(&self, image: &Image, style: TextStyle, room: Option<f32>) -> Drawn {
        let palette = self.draw.palette();
        let all = 0..image.words.len();
        let looks = image.looks.iter().map(|look| (all.clone(), *look)).collect();
        let (spans, _) = self.looks(&Words { looks, ..Words::default() }, style.size);
        let mark = InlineBox::new(BROKEN, BROKEN).align(InlineAlign::TextCenter);
        let (width, height) = measure_inline(&image.words, &spans, &[(0, mark)], style, room);
        let words = rich(&*image.words, spans).font(style).wrap_anywhere().a11y_hidden();
        let words = words.inline(0, mark, icon(IconName::Image, BROKEN, palette.text_muted));
        let words = words.strikes(image.looks.contains(&Look::Struck).then_some((all.start, all.end, None)));
        let words = if image.link.is_some() {
            let accent = palette.accent.color();
            words.color(accent).text_decoration(TextDecoration::underline(all).color(accent))
        } else {
            words.color(palette.text_primary.color())
        };
        Drawn { size: [width.ceil(), height], align: InlineAlign::TextCenter, el: el().child(words.w_full()) }
    }

    /// `shown` with the menu of a right click: `save` is sent for the file, and the picture itself is copied.
    /// The file can also be saved when it cannot be shown.
    fn with_menu(&self, shown: El, picture: Option<&Picture>, save: UiIntent) -> El {
        let [file, copied] = [Message::AnswerPictureSave, Message::AnswerPictureCopy].map(|name| self.draw.word(name));
        let (picture, send) = (picture.cloned(), Rc::clone(&self.draw.send));
        shown.on_secondary_press_local_handler(PointerHandler::any(move |event, tx| {
            let (picture, send) = (picture.clone(), Rc::clone(&send));
            let entries =
                [Some(PopupItem::new("save", file)), picture.is_some().then(|| PopupItem::new("copy", copied))];
            let menu = PopupMenu::new().items(entries.into_iter().flatten());
            tx.popup_menu_erased(menu, (event.window_x, event.window_y), move |state, picked, tx| {
                match (picked, &picture) {
                    (Some("save"), _) => send(state, save),
                    (Some("copy"), Some(picture)) => copy(picture, tx),
                    _ => {}
                }
            });
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_as_large_as_it_is_or_was_written_to_be_and_no_wider_than_its_place() {
        let picture = Picture { width: 240, height: 150, rgba: vec![0; 240 * 150 * 4].into() };
        let of = |width, height, room| size(&Image { width, height, ..Image::default() }, &picture, room);
        let [points, percent] = [Length::Points, Length::Percent];
        assert_eq!(of(None, None, Some(680.0)), [240.0, 150.0]);
        assert_eq!(of(Some(points(120)), None, Some(680.0)), [120.0, 75.0]);
        assert_eq!(of(None, Some(points(75)), None), [120.0, 75.0]);
        assert_eq!(of(Some(percent(50)), Some(points(40)), Some(680.0)), [340.0, 40.0]);
        // Of what a height is a share of nobody knows, and in a cell nor of a width.
        assert_eq!(of(None, Some(percent(50)), Some(680.0)), [240.0, 150.0]);
        assert_eq!(of(Some(percent(50)), None, None), [240.0, 150.0]);
        // It gives way as a whole.
        assert_eq!(of(None, None, Some(120.0)), [120.0, 75.0]);
        assert_eq!(of(Some(points(960)), Some(points(100)), Some(480.0)), [480.0, 50.0]);
    }
}
