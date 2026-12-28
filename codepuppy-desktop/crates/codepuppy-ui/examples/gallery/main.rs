//! Pictures of every component of the design system in every state, drawn without a window:
//! `cargo run -p codepuppy-ui --example gallery --features rune/tooling -- --snap out.png --scene buttons
//! --settle --size 760x900 --scale 2 --theme dark`. Without that feature it says so and ends.

mod scenes;

use codepuppy_ui::components::overlay_layer;
use codepuppy_ui::{
    DesktopTheme, I18nCatalog, Locale, NativeSlots, RenderContext, ThemeChoice, WindowParts, dress_app, render_node_in,
};
use rune::{App, AppSpec, Cx, El, col};
use scenes::{Gallery, SCENES};

/// The scenes by the names of the pages.
macro_rules! scenes {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, |window: &mut Window| window.gallery = Gallery::new($name))),+]
    };
}

struct Window {
    gallery: Gallery,
    slots: NativeSlots,
}

fn view(window: &Window, cx: &mut Cx<Window>) -> El {
    let theme = DesktopTheme::for_env(ThemeChoice::System, cx.env(), 14);
    let catalog = I18nCatalog::new(Locale::ZhCn);
    let parts = WindowParts { selected: None, slots: Some(&window.slots) };
    let context = RenderContext { catalog: &catalog, theme: &theme };
    let page = window.gallery.page();
    let shown = render_node_in(&page, context, parts, |window: &mut Window, intent| window.gallery.take(intent));
    theme.dress(cx);
    col().w_full().h_full().fill(theme.palette.canvas.color()).child(shown).child(overlay_layer())
}

fn main() {
    let window = || Window { gallery: Gallery::new(SCENES[0]), slots: NativeSlots::default() };
    let spec = AppSpec {
        scenes: scenes![
            "buttons", "status", "choices", "fields", "popups", "ranges", "dialog", "alert", "consent", "sheet",
            "notices", "settings", "form", "catalog", "process", "approval", "page", "table", "answer", "edges",
            "written", "data", "charts", "pictures", "nodes", "changes", "split", "tree", "code", "excerpt", "cards",
            "picture", "empty", "composer", "large", "add", "tiers", "models", "offers", "first", "chat", "running",
            "waiting", "begins", "guide",
        ],
        ..AppSpec::new("Code Puppy", (760.0, 720.0), window, view)
    };
    // Without the feature rune does not look at the flags of the process and would open a window. Flags it is
    // given it refuses.

    dress_app(App::new(spec)).args(std::env::args().skip(1)).run();
}
