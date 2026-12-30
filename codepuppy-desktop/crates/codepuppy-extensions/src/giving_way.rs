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
//!    it, signs in to it or says that it works. Only while an engine is being told something of the part it keeps the
//!    name until that is over ([`ConnectorRegistrations::leave_to_the_user`]), as the engine would do it to theirs.
//!    Nobody waits for that: what they wrote beside it is on, theirs is [due], and the engine hears of none of it.
//! 2. The ledger takes the names of all parts that give way ([`give_way`]) in one change or not at all. In every change
//!    that has a part go by another name or takes it away, whoever brought that about, it takes what is void with that as
//!    well ([`void`]).
//! 3. The pages and the engine go by what the ledger says then: the part is one that was just installed under its new
//!    name. The list the engines read is written last. As long as it has the old name an engine goes by what the user
//!    wrote.
//! 4. The engine loads what they wrote.
//!
//! Where that ended is kept nowhere: who has yet to give way and what is not in the list is seen by the ledger. Whoever
//! looks next goes on from there, and to do it once more changes nothing.
//!
//! [`WrittenConnectors::has_name`]: crate::written::WrittenConnectors::has_name
//! [`ConnectorRegistrations::leave_to_the_user`]: crate::change::ConnectorRegistrations::leave_to_the_user
//! [due]: crate::written::WrittenConnectors::due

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

/// Which parts of the `installed` packages have to give up their name because it is one of `theirs`, and what each goes by
/// instead. Every other part keeps the name it has.
pub fn give_way(installed: &[Named<'_>], theirs: &[(LedgerEntryKind, &str)]) -> Vec<Renamed> {
    let mut all = Vec::new();
    for package in installed {
        let is_theirs = |part: &Part<'_>| theirs.contains(&(part.kind, part.called()));
        let (going, staying): (Vec<_>, Vec<_>) = package.parts.iter().copied().partition(is_theirs);
        if going.is_empty() {
            continue;
        }
        let names = {
            let staying = staying.iter().map(|part| (part.kind, part.called()));
            let others = beside(package, installed, &all).chain(staying).chain(theirs.iter().copied());
            host_names(&package.key.id, package.is_listed, &going, &others.collect::<Vec<_>>())
        };
        let renamed = going.iter().zip(names);
        all.extend(renamed.map(|(part, name)| Renamed {
            package: package.key.clone(),
            part: part.id.to_owned(),
            name,
        }));
    }
    all
}

/// A part of a package by its id in the definition, with the name it goes by.
pub type PartName = (String, String);

/// What of the user's `connected` accounts is another once the parts of `package` that `were` called one thing are called
/// what they are `now`, or are not there any more. An engine keeps what the user signed in with under the name the
/// connector had: the one that has that name by now would find it, and this one does not, nor does it for certain where it
/// is installed again. So nobody is signed in with it any more. Whatever else uses such an account keeps it.
pub fn void(
    package: &PackageKey,
    (were, now): (&[PartName], &[PartName]),
    connected: &Connections,
    at: UtcTimestamp,
) -> Vec<ConnectionRecordV1> {
    let parts: Vec<_> = were.iter().filter(|was| !now.contains(was)).map(|(part, _)| part.as_str()).collect();
    connected.without(package, &parts, at)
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
        give_way(installed, &theirs).into_iter().map(|it| (it.part, it.name)).collect()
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

    /// Whether the user gave the name to one of theirs, its author calls it otherwise, or it went and may be installed
    /// once more.
    #[test]
    fn who_goes_by_another_name_is_signed_out_and_whatever_else_uses_the_account_stays_in() {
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
        let parts = |parts: &[(&str, &str)]| -> Vec<PartName> {
            parts.iter().map(|(part, name)| ((*part).to_owned(), (*name).to_owned())).collect()
        };
        let were = parts(&[("mcp:docs", "docs"), ("mcp:board", "board")]);
        let left = |now: &[(&str, &str)]| {
            let of = |record: &ConnectionRecordV1| {
                let service = record.account().service_id.clone();
                let is_in = ["mcp:docs", "mcp:board"].map(|part| record.authorizes(part, &login(&service), NOON));
                (service, is_in)
            };
            void(&kit, (&were, &parts(now)), &connected, NOON).iter().map(of).collect::<Vec<_>>()
        };
        let is = |service: &str, is_in| (service.to_owned(), is_in);
        let renamed = left(&[("mcp:board", "board"), ("mcp:docs", "docs-1")]);
        assert_eq!(renamed, [is("shared", [false, true]), is("own", [false, false])]);
        // Nobody was signed in to one that came.
        let went = left(&[("mcp:docs", "docs"), ("mcp:notes", "notes")]);
        assert_eq!(went, [is("shared", [true, false]), is("board", [false, false])]);
        assert_eq!(left(&[]), ["shared", "own", "board"].map(|service| is(service, [false, false])));
    }
}
