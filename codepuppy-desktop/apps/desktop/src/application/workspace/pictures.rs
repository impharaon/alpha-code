//! What the user does with what a preview shows: makes a document larger or smaller, and copies a picture.

use codepuppy_contracts::system::SystemFailure;
use codepuppy_preview::{Command, PageZoom, PictureState, PreviewBody, PreviewStatus, ReadyPreview};
use codepuppy_ui::Message;
use codepuppy_ui::system::png_of;
use feature_workspace::ZoomStep;

use super::*;
use crate::application::use_cases::HostEffect;
use crate::shell::SystemAsk;

const NOT_COPIED: HostError = HostError::OperationRefused(Message::WorkspaceImageNotCopied);
const TOO_LARGE: HostError = HostError::OperationRefused(Message::WorkspaceImageTooLarge);

impl HostCore {
    pub(super) fn zoom_preview(&mut self, window: WindowId, step: ZoomStep) -> Result<(), HostError> {
        let Some(pane) = self.workspace.previews.service.pane(window) else { return Ok(()) };
        let zoom = match step {
            ZoomStep::FitWidth => Some(PageZoom::FitWidth),
            ZoomStep::ActualSize => Some(PageZoom::ACTUAL_SIZE),
            ZoomStep::Smaller => pane.zoom.smaller(),
            ZoomStep::Larger => pane.zoom.larger(),
        };
        zoom.map_or(Ok(()), |zoom| self.preview(Command::Zoom { window, zoom }).map(drop))
    }

    /// Puts the picture the preview of `window` shows on the clipboard, as a PNG whatever its file is.
    pub(super) fn copy_image(&mut self, window: WindowId) -> Result<(), HostError> {
        let pane = self.workspace.previews.service.pane(window);
        let Some(PreviewStatus::Ready(ReadyPreview {
            content,
            body: PreviewBody::Image { summary, picture: PictureState::Drawn(picture) },
            ..
        })) = pane.map(|pane| pane.status)
        else {
            return Ok(());
        };
        let own = content.filter(|_| summary.media_type == Some("image/png"));
        let own = own.and_then(|content| self.workspace.previews.service.document(&content.digest));
        let encode = move || -> Settle<WorkspaceScope> {
            let png = own.map(|bytes| bytes.to_vec());
            let png = png.or_else(|| png_of(picture.width, picture.height, &picture.rgba));
            Box::new(move |_, _, effects| {
                let Some(png) = png else { return Some(TOO_LARGE) };
                effects.raise(HostEffect::AskSystem { window, ask: SystemAsk::CopyPicture(png) });
                None
            })
        };
        Ok(self.submit(Job::on(LaneName::Files, encode).asked_in(window).within(&[]))?)
    }
}

impl DesktopHost {
    /// The clipboard took no picture `window` had for it.
    pub(crate) fn picture_not_copied(&self, window: WindowId, failure: SystemFailure) {
        let mut core = self.core.borrow_mut();
        core.windows.tell(window, if failure == SystemFailure::Unsupported { TOO_LARGE } else { NOT_COPIED });
        core.kernel.redraw();
    }
}
