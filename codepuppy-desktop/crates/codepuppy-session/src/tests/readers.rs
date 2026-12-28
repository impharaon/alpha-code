//! Whom the pages ask where the readers of files stand, and how long that counts.

use codepuppy_contracts::entities::{CanonicalDirectory, EngineGeneration};

use crate::readers::{FileReaders, ReaderStates};
use crate::timeline::ReaderState;

const ONE: EngineGeneration = EngineGeneration::new(1);
const TWO: EngineGeneration = EngineGeneration::new(2);

fn folder(name: &str) -> CanonicalDirectory {
    CanonicalDirectory::new(format!("/Users/a/{name}")).unwrap()
}

fn stands(state: ReaderState) -> ReaderStates {
    ReaderStates::from([("codepuppy-pdf", state)])
}

#[test]
fn each_folder_is_asked_about_once_and_again_when_a_connector_changed() {
    let (mut readers, a, b) = (FileReaders::default(), folder("a"), folder("b"));
    readers.go_by(ONE);
    let shown = [&a, &a, &b];
    assert_eq!(readers.next(shown), Some(a.clone()));
    assert_eq!(readers.next(shown), Some(b.clone()), "nobody waits for the first answer with it");
    assert_eq!(readers.next(shown), None);
    readers.forget(&b);
    assert_eq!(readers.next(shown), Some(b.clone()), "it was not asked after all");
    readers.told(a.clone(), stands(ReaderState::Starts));
    assert_eq!(readers.next(shown), None);

    readers.changed();
    assert_eq!(readers.stand_in(&a, Some(ONE)), Some(&stands(ReaderState::Starts)), "it stands there until it is said");
    assert_eq!(readers.next(shown), Some(a.clone()));
    readers.told(a.clone(), stands(ReaderState::Runs));
    assert_eq!(readers.stand_in(&a, Some(ONE)), Some(&stands(ReaderState::Runs)));
}

#[test]
fn only_the_engine_that_runs_says_where_they_stand() {
    let (mut readers, a) = (FileReaders::default(), folder("a"));
    assert!(readers.go_by(ONE), "there was none before");
    readers.next([&a]);
    assert_eq!(readers.stand_in(&a, Some(ONE)), None, "it has not said it yet");
    readers.told(a.clone(), stands(ReaderState::Runs));
    assert!(!readers.go_by(ONE));
    assert_eq!(readers.stand_in(&a, Some(ONE)), Some(&stands(ReaderState::Runs)));
    assert_eq!(readers.stand_in(&a, None), None, "none runs");
    assert_eq!(readers.stand_in(&a, Some(TWO)), None, "another one runs");
    assert_eq!(readers.stand_in(&folder("b"), Some(ONE)), None, "that is of another folder");

    assert!(readers.go_by(TWO));
    assert_eq!(readers.stand_in(&a, Some(TWO)), None, "what the last one said counts no more");
    assert_eq!(readers.next([&a]), Some(a), "and this one is asked itself");
}
