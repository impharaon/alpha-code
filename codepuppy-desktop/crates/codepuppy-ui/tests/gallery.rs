//! Walks through every page of the gallery: its keys and words are right in every language, and nothing on
//! it leaves the window at any size of text.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../examples/gallery/scenes.rs"]
mod scenes;

use codepuppy_ui::components::overlay_layer;
use codepuppy_ui::host::{Cx, El, ElementInfo, Env, Runtime};
use codepuppy_ui::{
    DesktopTheme, I18nCatalog, Locale, NativeSlots, RenderContext, ThemeChoice, WindowParts, render_node_in,
};
use rune::col;
use scenes::{Gallery, SCENES};

const WINDOW: (f32, f32) = (760.0, 900.0);

struct Window {
    gallery: Gallery,
    locale: Locale,
    font_size: u32,
    slots: NativeSlots,
}

fn view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::Light, cx.env(), window.font_size);
    let catalog = I18nCatalog::new(window.locale);
    let parts = WindowParts { selected: None, slots: Some(&window.slots) };
    let context = RenderContext { catalog: &catalog, theme: &theme };
    let page = window.gallery.page();
    let shown = render_node_in(&page, context, parts, |window: &mut Window, intent| window.gallery.take(intent));
    theme.dress(cx);
    col().w_full().h_full().child(shown).child(overlay_layer())
}

fn drawn(scene: &'static str, locale: Locale, font_size: u32) -> Runtime<Window> {
    let window = Window { gallery: Gallery::new(scene), locale, font_size, slots: NativeSlots::default() };
    let mut rt = Runtime::new(window, view, WINDOW, Env::new(false, 2.0));
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(0.0);
    rt
}

#[test]
fn every_page_has_valid_keys_and_words_in_every_language() {
    for scene in SCENES {
        let page = Gallery::new(scene).page();
        assert_eq!(page.validate(), Ok(()), "{scene}");
        for locale in Locale::ALL {
            assert_eq!(I18nCatalog::new(locale).missing_keys(&page), Vec::<&str>::new(), "{scene} in {locale:?}");
        }
    }
}

#[test]
fn nothing_leaves_the_window_at_any_size_of_text() {
    let mut outside = Vec::new();
    for scene in SCENES {
        for locale in Locale::ALL {
            for font_size in [8, 14, 28, 72] {
                let rt = drawn(scene, locale, font_size);
                // What has neither a key nor words is paint, cut off at the edge of what it is on. The rows of
                // a table and the lines of code scroll sideways in their place.
                let all = rt.elements();
                let scrolls_sideways = |info: &ElementInfo| {
                    let above = std::iter::successors(info.parent, |at| all[*at].parent);
                    above
                        .filter_map(|at| all[at].key.as_deref())
                        .any(|key| key.ends_with(":rows") || key.ends_with(":lines"))
                };
                let is_shown = |info: &ElementInfo| info.key.is_some() || info.text.is_some();
                let shown = all.iter().filter(|info| is_shown(info) && !scrolls_sideways(info));
                outside.extend(
                    shown.filter(|info| info.rect[0] < -0.5 || info.rect[0] + info.rect[2] > WINDOW.0 + 0.5).map(
                        |info| {
                            format!("{scene} {locale:?} {font_size}: {:?} {:?} {:?}", info.key, info.text, info.rect)
                        },
                    ),
                );
            }
        }
    }
    assert!(outside.is_empty(), "{outside:#?}");
}

#[test]
fn every_control_is_named_and_reached_by_its_key() {
    let is_control = |role: &str| {
        let roles = "button switch checkbox radio tab textbox slider combobox option menuitem";
        roles.split(' ').any(|control| control == role)
    };
    for scene in SCENES {
        let rt = drawn(scene, Locale::ZhCn, 14);
        for info in rt.elements().into_iter().filter(|info| is_control(info.role)) {
            let name = info.label.clone().unwrap_or_default();
            assert!(info.key.is_some() && !name.is_empty(), "{scene}: {info:?}");
            assert!(info.focusable || info.disabled || info.role == "button", "{scene}: {info:?}");
        }
    }
}
