//! Which installed connector a step of a chat means that came to nothing, and whether it helps that the user signs in to it
//! (writer `mcp-governance`). The step knows a connector by what its engine calls it, and by nothing else.

use codepuppy_contracts::entities::CanonicalDirectory;

use crate::key::{PackageKey, counts_in};
use crate::standing::{ConnectorWait, Standing};

/// A connector of an installed package, or one the user wrote into the configuration themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KnownConnector<'a> {
    /// Its package, and its id in the definition of that. The user's own has neither.
    pub of: Option<(&'a PackageKey, &'a str)>,
    /// The project its package is installed for; `None` for one that is for everybody.
    pub project: Option<&'a CanonicalDirectory>,
    /// What the engine calls it.
    pub name: &'a str,
    pub standing: Standing,
}

/// The first connector a step in `folder` calls by one of `names` that waits for the user to sign in to it, of all that are
/// `known`. Of two of one name the user's own stands there, or else that of the folder, whatever the other waits for.
pub fn waits_for_sign_in<'a>(
    names: &[String],
    folder: &CanonicalDirectory,
    known: &[KnownConnector<'a>],
) -> Option<KnownConnector<'a>> {
    names.iter().find_map(|name| {
        let is_meant = |known: &&KnownConnector<'_>| {
            known.standing.may_run() && counts_in(known.project, folder) && in_a_script(known.name) == in_a_script(name)
        };
        let meant = known.iter().filter(is_meant).max_by_key(|known| (known.of.is_none(), known.project.is_some()))?;
        (meant.standing.needs() == Some(ConnectorWait::SignIn)).then_some(*meant)
    })
}

/// `name` as the engine has a script write it (`normalizedName` of `packages/core/src/tool/runtime.ts`, for which a sign is
/// a unit of UTF-16).
fn in_a_script(name: &str) -> String {
    let is_kept = |sign: &char| sign.is_ascii_alphanumeric() || matches!(sign, '_' | '-');
    name.encode_utf16().map(|unit| char::from_u32(unit.into()).filter(is_kept).unwrap_or('_')).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use codepuppy_contracts::entities::{InstallScope, PackageId, ProjectId};

    use super::*;
    use crate::standing::{Held, Unagreed, Works};

    const OK: Standing = Standing { is_on: true, allowed: Ok(()), waits: None, is_signed_in: true, works: Works::Yes };
    const WAITS: Standing = Standing { waits: Some(ConnectorWait::SignIn), is_signed_in: false, ..OK };

    #[test]
    fn a_step_leads_to_the_sign_in_of_the_connector_it_means_and_to_no_other() {
        let folder = |path: &str| CanonicalDirectory::new(path).unwrap();
        let (own, other) = (folder("/work/shop"), folder("/work/blog"));
        let of_all = PackageKey { id: PackageId::new("acme:notes").unwrap(), scope: InstallScope::Global };
        let project_id = ProjectId::new("shop").unwrap();
        let of_shop = PackageKey { scope: InstallScope::Project { project_id }, ..of_all.clone() };
        let everywhere =
            |standing| KnownConnector { of: Some((&of_all, "mcp:notes")), project: None, name: "acme:notes", standing };
        let in_shop = |standing| KnownConnector {
            of: Some((&of_shop, "mcp:notes")),
            project: Some(&own),
            ..everywhere(standing)
        };
        let asked = |names: &[&str], at: &CanonicalDirectory, known: &[KnownConnector<'_>]| {
            let names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
            waits_for_sign_in(&names, at, known).map(|meant| meant.of.unwrap().0.clone())
        };

        // A call of the model names it as it is called, one of its scripts in the signs a script can have.
        for name in ["acme:notes", "acme_notes"] {
            assert_eq!(asked(&[name], &other, &[everywhere(WAITS)]), Some(of_all.clone()), "{name}");
        }
        assert_eq!(asked(&["acme.notes2", "acme_notes"], &own, &[everywhere(WAITS)]), Some(of_all.clone()));
        assert_eq!(asked(&["notes"], &own, &[everywhere(WAITS)]), None);
        let drawn = KnownConnector { name: "\u{7b14}\u{8bb0} \u{1f4d2}", ..everywhere(WAITS) };
        assert_eq!(asked(&["_____"], &own, &[drawn]), Some(of_all.clone()), "the engine writes two for the last sign");

        // That of the project takes the place of the other in its folder and nowhere else.
        let both = |of_the_folder, of_everybody| [everywhere(of_everybody), in_shop(of_the_folder)];
        assert_eq!(asked(&["acme_notes"], &own, &both(WAITS, WAITS)), Some(of_shop.clone()));
        assert_eq!(asked(&["acme_notes"], &own, &both(OK, WAITS)), None, "that one works");
        assert_eq!(asked(&["acme_notes"], &other, &both(OK, WAITS)), Some(of_all.clone()));
        let off = Standing { is_on: false, ..WAITS };
        assert_eq!(
            asked(&["acme_notes"], &own, &both(off, WAITS)),
            Some(of_all.clone()),
            "the engine has the other then"
        );

        // The one the user wrote is the one the engine has.
        let written = |works| KnownConnector { of: None, ..everywhere(Standing::of_written(true, works)) };
        let known = |works| [in_shop(WAITS), everywhere(WAITS), written(works)];
        let meant = |works| {
            let names = [String::from("acme_notes")];
            waits_for_sign_in(&names, &own, &known(works)).map(|meant| meant.of.is_none())
        };
        assert_eq!([Works::NeedsSignIn, Works::Yes].map(meant), [Some(true), None]);

        // It says so itself, or its service did as it was asked.
        assert!(asked(&["acme_notes"], &own, &[everywhere(Standing { works: Works::NeedsSignIn, ..OK })]).is_some());
        for (standing, why) in [
            (OK, "nobody asks for that"),
            (Standing { waits: Some(ConnectorWait::Key), ..WAITS }, "a key comes first"),
            (Standing { allowed: Err(Held::Unagreed(Unagreed::Code)), ..WAITS }, "not allowed"),
            (Standing { works: Works::Failed(None), ..OK }, "it failed at something else"),
        ] {
            assert_eq!(asked(&["acme_notes"], &own, &[everywhere(standing)]), None, "{why}");
        }
    }
}
