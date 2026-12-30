//! What becomes of a part of a package once the user gives its name to a connector they write themselves. Theirs has
//! the name from then on, and the part goes by the one an installation would give it now ([`host_names`]). So both
//! work, and the part needs one new sign-in where it had one. Nobody is asked for that, and nothing of the user's is
//! touched.
//!
//! The ledger, the list the engines read, the engine that runs and the pages all know the part by its name, and they
//! cannot all hear of another at once. So it goes in this order, and whatever ends it in between leaves nothing that is
//! not so:
//!
//! 1. The name is theirs at once ([`WrittenConnectors::has_name`]). What was started under it so far was the part's, an
//!    engine leaves to them what is there under it, and the part is on its way until it has another name: nobody starts
//!    it, signs in to it or says that it works.
//! 2. The ledger takes the names of all parts that give way, and what is void with them, in one change or not at all
//!    ([`give_way`]).
//! 3. The pages and the engine go by what the ledger says then: the part is one that was just installed under its new
//!    name. The list the engines read is written last. As long as it has the old name an engine goes by what the user
//!    wrote.
//! 4. The engine loads what they wrote.
//!
//! Where that ended is kept nowhere: who has yet to give way and what is not in the list is seen by the ledger. Whoever
//! looks next goes on from there, and to do it once more changes nothing.
//!
//! [`WrittenConnectors::has_name`]: crate::written::WrittenConnectors::has_name

use codepuppy_contracts::primitives::UtcTimestamp;

use crate::admission::LedgerEntryKind;
use crate::connection::{ConnectionRecordV1, Connections};
use crate::host_names::{Part, host_names};
use crate::key::PackageKey;

/// A package that is installed or about to be, by what its parts are called.
#[derive(Clone, Debug)]
pub struct Named<'a> {
    pub key: &'a PackageKey,
    /// It is of the catalogue. What that lists is made to go together.
    pub is_listed: bool,
    pub parts: Vec<Part<'a>>,
}

/// A part of an installed package that goes by another name from now on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Renamed {
    pub package: PackageKey,
    /// Its id in the definition of the package.
    pub part: String,
    pub name: String,
}

/// What the ledger takes in one change so that everything the user wrote has its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Room {
    pub renamed: Vec<Renamed>,
    /// The authorizations of those among them as they are from then on, each with its package: an engine keeps what the
    /// user signed in with under the name the connector had, where the one that has it now would find it.
    pub void: Vec<(PackageKey, ConnectionRecordV1)>,
}

/// What has a name beside the parts of `package`: those of the `installed` ones of its scope, as they are called with
/// `renamed`.
fn beside<'a>(
    package: &Named<'_>,
    installed: &'a [Named<'a>],
    renamed: &'a [Renamed],
) -> impl Iterator<Item = (LedgerEntryKind, &'a str)> {
    let is_beside = move |other: &&Named<'_>| {
        let is_here = other.key.scope == package.key.scope && other.key != package.key;
        is_here && !(package.is_listed && other.is_listed)
    };
    installed.iter().filter(is_beside).flat_map(move |other| {
        other.parts.iter().map(move |part| {
            let now = renamed.iter().find(|now| now.package == *other.key && now.part == part.id);
            (part.kind, now.map_or(part.called(), |now| now.name.as_str()))
        })
    })
}

/// What the parts of `package` go by as it is installed beside the `installed` ones, where the user has the names
/// `theirs`.
pub fn names_beside(package: &Named<'_>, installed: &[Named<'_>], theirs: &[(LedgerEntryKind, &str)]) -> Vec<String> {
    let others: Vec<_> = beside(package, installed, &[]).chain(theirs.iter().copied()).collect();
    host_names(&package.key.id, package.is_listed, &package.parts, &others)
}

/// Which parts of the `installed` packages have to give up their name because it is one of `theirs`, what each goes by
/// instead, and what of the user's `connected` accounts is void with that. Every other part keeps the name it has.
pub fn give_way(
    installed: &[Named<'_>],
    theirs: &[(LedgerEntryKind, &str)],
    connected: &Connections,
    at: UtcTimestamp,
) -> Room {
    let mut room = Room::default();
    for package in installed {
        let is_theirs = |part: &Part<'_>| theirs.contains(&(part.kind, part.called()));
        let (going, staying): (Vec<_>, Vec<_>) = package.parts.iter().copied().partition(is_theirs);
        if going.is_empty() {
            continue;
        }
        let names = {
            let staying = staying.iter().map(|part| (part.kind, part.called()));
            let others = beside(package, installed, &room.renamed).chain(staying).chain(theirs.iter().copied());
            host_names(&package.key.id, package.is_listed, &going, &others.collect::<Vec<_>>())
        };
        let parts: Vec<_> = going.iter().map(|part| part.id).collect();
        let void = connected.without(package.key, &parts, at).into_iter();
        room.void.extend(void.map(|record| (package.key.clone(), record)));
        let renamed = parts.into_iter().zip(names);
        let renamed = renamed.map(|(part, name)| Renamed { package: package.key.clone(), part: part.to_owned(), name });
        room.renamed.extend(renamed);
    }
    room
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use codepuppy_contracts::entities::{InstallScope, PackageId};

    use super::LedgerEntryKind::{Mcp, Skill};
    use super::*;
    use crate::connection::AuthorizedAccount;
    use crate::definition::LoginNeed;

    const NOON: UtcTimestamp = UtcTimestamp::from_epoch_millis(1_798_718_400_000);

    fn key(id: &str) -> PackageKey {
        PackageKey { id: PackageId::new(id).unwrap(), scope: InstallScope::Global }
    }

    const fn connector<'a>(id: &'a str, name: &'a str, held: &'a str) -> Part<'a> {
        Part { id, kind: Mcp, name, held: Some(held) }
    }

    const fn from_elsewhere<'a>(key: &'a PackageKey, parts: Vec<Part<'a>>) -> Named<'a> {
        Named { key, is_listed: false, parts }
    }

    fn rename(installed: &[Named<'_>], theirs: &[&str]) -> Vec<(String, String)> {
        let theirs: Vec<_> = theirs.iter().map(|name| (Mcp, *name)).collect();
        let room = give_way(installed, &theirs, &Connections::default(), NOON);
        assert_eq!(room.void, [], "nobody is signed in");
        room.renamed.into_iter().map(|it| (it.part, it.name)).collect()
    }

    /// What an installation of `package` calls its first part where the user has the names `theirs`.
    fn installed_anew(package: &Named<'_>, theirs: &[&str]) -> String {
        let new = package.parts.iter().map(|part| Part { held: None, ..*part });
        let new = Named { parts: new.collect(), ..package.clone() };
        let theirs: Vec<_> = theirs.iter().map(|name| (Mcp, *name)).collect();
        names_beside(&new, &[], &theirs).remove(0)
    }

    #[test]
    fn a_connector_gives_up_its_name_for_the_one_an_installation_would_give_it_and_nothing_else_does() {
        let (kit, other) = (key("git:kit"), key("git:other"));
        let docs = connector("mcp:docs", "docs", "docs");
        let beside = [connector("mcp:board", "board", "board"), Part { id: "skill:docs", kind: Skill, ..docs }];
        let kit = from_elsewhere(&kit, [&[docs][..], &beside].concat());
        let other = from_elsewhere(&other, vec![connector("mcp:notes", "notes", "notes")]);
        let installed = [kit.clone(), other];
        assert_eq!(rename(&installed, &[]), []);
        assert_eq!(rename(&installed, &["search"]), []);
        let anew = installed_anew(&kit, &["docs"]);
        assert_eq!(rename(&installed, &["docs"]), [(String::from("mcp:docs"), anew.clone())]);

        // It has that name from then on, whoever asks once more and whether theirs is still there.
        let [_, other] = installed;
        let kit = from_elsewhere(kit.key, [&[connector("mcp:docs", "docs", &anew)][..], &beside].concat());
        for theirs in [&["docs"][..], &[]] {
            assert_eq!(rename(&[kit.clone(), other.clone()], theirs), [], "{theirs:?}");
        }
    }

    /// The name with letters is no name of its author's: whoever puts further letters behind it makes one that the next
    /// version of the package does not keep, and then the user has to sign in again.
    #[test]
    fn one_that_gives_way_again_goes_by_a_name_an_installation_would_give_it_too() {
        let kit = key("git:kit");
        let first = installed_anew(&from_elsewhere(&kit, vec![connector("mcp:docs", "docs", "docs")]), &["docs"]);
        let kit = from_elsewhere(&kit, vec![connector("mcp:docs", "docs", &first)]);
        let theirs = ["docs", first.as_str()];
        let second = rename(std::slice::from_ref(&kit), &theirs);
        assert_eq!(second, [(String::from("mcp:docs"), installed_anew(&kit, &theirs))]);
        assert!(second[0].1.starts_with(&first) && second[0].1.len() == first.len() + 1, "{second:?}");
    }

    /// Two of the catalogue may bring one connector under one name. No two get one name in one change.
    #[test]
    fn those_of_several_packages_give_way_together_each_to_a_name_of_its_own() {
        let [first, second, third] = ["package:first", "package:second", "git:third"].map(key);
        let listed = |key| Named { key, is_listed: true, parts: vec![connector("mcp:docs", "docs", "docs")] };
        let two = [listed(&first), listed(&second)];
        let gets = rename(&two, &["docs"]).remove(0).1;
        // Its author calls it as the first one is called once that has given way.
        let third = from_elsewhere(&third, vec![connector("mcp:third", &gets, "board")]);
        let renamed = rename(&[&two[..], &[third]].concat(), &["docs", "board"]);
        let parts: Vec<_> = renamed.iter().map(|(part, _)| part.as_str()).collect();
        assert_eq!((parts, &renamed[0].1), (vec!["mcp:docs", "mcp:docs", "mcp:third"], &gets));
        let names: std::collections::BTreeSet<_> = renamed.iter().map(|(_, name)| name).collect();
        assert_eq!(names.len(), 3, "{renamed:?}");
    }

    #[test]
    fn who_gives_way_is_signed_out_and_whatever_else_uses_the_account_stays_in() {
        let (kit, other) = (key("git:kit"), key("git:other"));
        let login = |service: &str| LoginNeed { service_id: service.to_owned(), server_url: String::new() };
        let ready = |package: &PackageKey, service: &str, part: &str| {
            let account = AuthorizedAccount {
                handler_id: String::from("mcp-oauth"),
                service_id: service.to_owned(),
                account_label: String::from("someone"),
                reuse_key: service.to_owned(),
                expires_at: None,
            };
            ConnectionRecordV1::ready(account, (&package.id, &package.scope), part, NOON).unwrap()
        };
        let shared = ready(&kit, "shared", "mcp:board").renewing(&ready(&kit, "shared", "mcp:docs"));
        let records = [
            (&kit, shared),
            (&kit, ready(&kit, "own", "mcp:docs")),
            (&kit, ready(&kit, "board", "mcp:board")),
            (&other, ready(&other, "own", "mcp:docs")),
        ];
        let connected = Connections::read(records.map(|(of, record)| (Some(of.clone()), record.to_json())));
        let parts = vec![connector("mcp:docs", "docs", "docs"), connector("mcp:board", "board", "board")];
        let elsewhere = vec![connector("mcp:docs", "notes", "notes")];
        let installed = [from_elsewhere(&kit, parts), from_elsewhere(&other, elsewhere)];
        let void = give_way(&installed, &[(Mcp, "docs")], &connected, NOON).void;
        let left = void.iter().map(|(package, record)| {
            let service = record.account().service_id.as_str();
            let is_in = ["mcp:docs", "mcp:board"].map(|part| record.authorizes(part, &login(service), NOON));
            (package, service, is_in)
        });
        assert_eq!(left.collect::<Vec<_>>(), [(&kit, "shared", [false, true]), (&kit, "own", [false, false])]);
    }
}
