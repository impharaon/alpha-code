//! The blocks of an answer that are open by themselves in the preview. The history of a pane names them; their
//! text is kept here, so that one is there again whatever became of the chat it is from.

use codepuppy_contracts::primitives::Sha256Digest;

use super::*;

/// The texts, by what the resources say of them.
#[derive(Default)]
pub(super) struct AnswerBlocks(BTreeMap<Sha256Digest, Arc<str>>);

impl AnswerBlocks {
    /// What tells the kind of the block `resource` names, and the text that is shown of it.
    pub(super) fn text_of(&self, resource: &PreviewResourceRef) -> Option<(codepuppy_preview::ContentFacts, String)> {
        let PreviewResourceRef::AnswerBlock { info, digest } = resource else { return None };
        let (facts, text) = codepuppy_preview::answer_block(info, self.0.get(digest)?);
        Some((facts, text.into_owned()))
    }
}

impl HostCore {
    /// Opens a block of an answer by itself in the preview of `window`: `source`, with the words `info` after its
    /// fence. One that is open stays where it is.
    pub(in crate::application) fn open_answer_block(
        &mut self,
        window: WindowId,
        info: String,
        source: &str,
    ) -> Result<(), HostError> {
        let digest = codepuppy_platform::crypto::sha256(source.as_bytes());
        self.workspace.answers.0.insert(digest, source.into());
        let opened = self.show_preview(window, PreviewResourceRef::AnswerBlock { info, digest });
        // Those no history leads to any more go.
        let panes = self.workspace.previews.service.snapshot().panes;
        let named: BTreeSet<Sha256Digest> = panes
            .iter()
            .flat_map(|pane| &pane.history)
            .filter_map(|entry| match &entry.resource {
                PreviewResourceRef::AnswerBlock { digest, .. } => Some(*digest),
                _ => None,
            })
            .collect();
        self.workspace.answers.0.retain(|digest, _| named.contains(digest));
        opened?;
        self.switch_surface(window, Surface::Workspace);
        Ok(())
    }
}
