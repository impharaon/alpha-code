//! The editors files can be opened with. They are looked for whenever the page that lists them is shown, off the
//! frame; until then the ones of the last look are there.

use codepuppy_platform::system::editors::InstalledEditor;
use codepuppy_preview::decode_icon;
use codepuppy_ui::components::Picture;

use super::*;

fn choice(editor: InstalledEditor) -> EditorChoice {
    let icon = editor.icon.and_then(|png| decode_icon(&png));
    let icon = icon.map(|icon| Picture { width: icon.width, height: icon.height, rgba: icon.rgba });
    EditorChoice { id: editor.id.to_owned(), name: editor.name.to_owned(), icon }
}

impl HostCore {
    pub(super) fn look_for_editors(&mut self) {
        let Some(system) = self.workspace.system_files() else { return };
        let look = move || -> Settle<SettingsScope> {
            let found: Vec<EditorChoice> = system.editors().into_iter().map(choice).collect();
            Box::new(move |own, _, _| {
                own.editors = found;
                None
            })
        };
        // A lane that is full leaves the ones that are listed, and showing the page again looks again.
        self.submit(Job::on(LaneName::Folder, look).within(&[]).lost_untold()).ok();
    }
}
