//! Binding of what answers have to be drawn: the page of a window and whoever draws for it, each in its own words.

use std::sync::Arc;

use codepuppy_contracts::entities::WindowId;
use codepuppy_platform::DrawingDesk;
use codepuppy_preview::{Drawing, DrawingKind, DrawingState, Drawn, Film, Sight};
use codepuppy_ui::components::Picture;
use codepuppy_ui::components::drawings::{self as ui, Drawings};

/// The drawings as one window has them.
pub(crate) struct WindowDrawings {
    pub desk: Arc<DrawingDesk>,
    pub window: WindowId,
}

impl Drawings for WindowDrawings {
    fn find(&self, drawing: &ui::Drawing) -> ui::DrawingState {
        shown(self.desk.find(&wanted(drawing)))
    }

    fn see(&self, viewer: &str, drawings: &[ui::Drawing], sight: ui::Sight) {
        let sight = match sight {
            ui::Sight::Away => Sight::Away,
            ui::Sight::Near => Sight::Near,
            ui::Sight::OnScreen => Sight::OnScreen,
        };
        let drawings: Vec<_> = drawings.iter().map(wanted).collect();
        self.desk.see(self.window, viewer, &drawings, sight);
    }

    fn leave(&self, viewer: &str) {
        self.desk.leave(self.window, viewer);
    }

    fn news(&self, viewers: &str) -> u64 {
        self.desk.news(self.window, viewers)
    }
}

fn wanted(drawing: &ui::Drawing) -> Drawing {
    let ui::Drawing { kind, ref source, size, ink, is_dark, width, scale } = *drawing;
    let kind = match kind {
        ui::DrawingKind::Line => DrawingKind::Formula { is_apart: false },
        ui::DrawingKind::Apart => DrawingKind::Formula { is_apart: true },
        ui::DrawingKind::Diagram => DrawingKind::Diagram,
        ui::DrawingKind::Picture => DrawingKind::Picture,
    };
    Drawing { kind, source: Arc::clone(source), size, ink, is_dark, width, scale }
}

fn shown(state: DrawingState) -> ui::DrawingState {
    match state {
        DrawingState::Awaited => ui::DrawingState::Awaited,
        DrawingState::Drawn(Drawn { width, height, ascent, margin, picture, film }) => {
            let picture =
                picture.map(|codepuppy_preview::Picture { width, height, rgba }| Picture { width, height, rgba });
            let film = film.map(|Film { file, held }| ui::Film { file, held });
            ui::DrawingState::Drawn(ui::Drawn { width, height, ascent, margin, picture, film })
        }
        DrawingState::Refused(why) => ui::DrawingState::Refused(why),
        DrawingState::Lost => ui::DrawingState::Lost,
        DrawingState::Unloaded => ui::DrawingState::Unloaded,
    }
}
