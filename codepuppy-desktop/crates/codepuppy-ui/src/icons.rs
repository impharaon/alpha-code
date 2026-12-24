//! The icons of the released client, by the names its design system gives them: the line icons
//! ([`IconName`], lucide on a grid of 24), the marks of other products ([`BrandName`]) and those of the
//! vendors of models ([`ProviderMark`]). A test holds the drawings to the released client's files.
//!
//! None of them is read out: a control says its own name. A picture that is the only one to say
//! something gets a role and a label from who draws it.

use rune::{El, Icon, el};

use crate::tokens::Swatch;

mod brands;
mod lucide;
mod providers;

pub use brands::BrandName;
pub use lucide::IconName;
pub use providers::ProviderMark;

/// The names of a set, each with its name in the design system.
macro_rules! named {
    ($(#[$doc:meta])* $set:ident $($name:ident = $id:literal)+) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $set {
            $($name),+
        }

        impl $set {
            pub const ALL: &'static [$set] = &[$($set::$name),+];

            /// The name in the design system.
            pub const fn id(self) -> &'static str {
                match self {
                    $(Self::$name => $id),+
                }
            }

            /// The one the design system calls `id`.
            pub fn from_id(id: &str) -> Option<$set> {
                Self::ALL.iter().copied().find(|known| known.id() == id)
            }
        }
    };
}
use named;

macro_rules! stroked {
    ($id:literal, $width:literal, $body:literal) => {
        rune::Icon {
            name: $id,
            view: 24.0,
            body: concat!(
                "<g fill=\"none\" stroke=\"currentColor\" stroke-linecap=\"round\" stroke-linejoin=\"round\" stroke-width=\"",
                $width,
                "\">",
                $body,
                "</g>"
            ),
        }
    };
}
pub(crate) use stroked;

macro_rules! icons {
    ($($name:ident = $id:literal $body:literal)+) => {
        super::named! {
            /// A line icon of the design system.
            IconName $($name = $id)+
        }

        impl IconName {
            /// The drawing for a box of `size` points: smaller ones have a stronger line.
            pub(crate) fn drawing(self, size: f32) -> &'static rune::Icon {
                match self {
                    $(Self::$name => {
                        static DRAWINGS: [rune::Icon; 5] = [
                            super::stroked!($id, "2.2", $body),
                            super::stroked!($id, "2", $body),
                            super::stroked!($id, "1.75", $body),
                            super::stroked!($id, "1.6", $body),
                            super::stroked!($id, "1.5", $body),
                        ];
                        &DRAWINGS[super::step(size)]
                    })+
                }
            }

            /// The icon as the released client has it, without the line around it.
            #[cfg(test)]
            pub(super) const fn body(self) -> &'static str {
                match self {
                    $(Self::$name => $body),+
                }
            }
        }
    };
}
use icons;

/// Which of the five strengths of line suits a box of `size` points.
fn step(size: f32) -> usize {
    [12.0, 14.0, 16.0, 18.0].iter().position(|largest| size <= *largest).unwrap_or(4)
}

macro_rules! ink {
    (current) => {
        super::Ink::Current
    };
    ($color:literal) => {
        super::Ink::Own(crate::tokens::Swatch::rgba($color))
    };
}
use ink;

macro_rules! marks {
    ($(#[$doc:meta])* $set:ident $($name:ident = $id:literal $view:literal [$($ink:tt $body:literal)+])+) => {
        super::named! {
            $(#[$doc])*
            $set $($name = $id)+
        }

        impl $set {
            pub(super) fn layers(self) -> &'static [super::Layer] {
                match self {
                    $(Self::$name => {
                        static LAYERS: &[super::Layer] = &[$(super::Layer {
                            ink: super::ink!($ink),
                            drawing: rune::Icon { name: $id, view: $view, body: $body },
                        }),+];
                        LAYERS
                    })+
                }
            }
        }
    };
}
use marks;

/// The colour of a part of a mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ink {
    /// That of the text beside the mark.
    Current,
    Own(Swatch),
}

/// A part of a mark that has one colour. Rune draws an icon in a single one, so a mark in several is
/// drawn part by part, one over the other.
struct Layer {
    ink: Ink,
    drawing: Icon,
}

impl ProviderMark {
    /// The mark of the vendor `id`; one without a mark of its own gets the general one.
    pub fn of(id: &str) -> ProviderMark {
        Self::from_id(id).unwrap_or(Self::Synthetic)
    }
}

/// The line icon `name` in a box of `size` points: 12, 14, 16, 18 or 20.
pub fn icon(name: IconName, size: f32, ink: Swatch) -> El {
    rune::icon(name.drawing(size), size).color(ink.color()).a11y_hidden()
}

/// The mark of another product, `size` points square; `ink` is for the parts without a colour of
/// their own.
pub fn brand_icon(name: BrandName, size: f32, ink: Swatch) -> El {
    layered(name.layers(), size, ink)
}

/// The mark of the vendor `id` of a model, `size` points square.
pub fn provider_mark(id: &str, size: f32, ink: Swatch) -> El {
    layered(ProviderMark::of(id).layers(), size, ink)
}

fn layered(layers: &'static [Layer], size: f32, ink: Swatch) -> El {
    el().size(size, size).a11y_hidden().children(layers.iter().map(|layer| {
        let color = match layer.ink {
            Ink::Current => ink,
            Ink::Own(own) => own,
        };
        rune::icon(&layer.drawing, size).color(color.color()).absolute(0.0, 0.0)
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
