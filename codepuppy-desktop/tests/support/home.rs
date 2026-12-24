//! The home of a program that a test starts. It takes both variables: macOS itself answers with the library of
//! whoever is logged in, whatever `HOME` says, until `CFFIXED_USER_HOME` names another home. The other harness
//! has the same in `scripts/test-isolation/home.ts`.

use std::path::Path;
use std::process::Command;

/// Has `program` live in `home`.
pub fn live_in<'a>(program: &'a mut Command, home: &Path) -> &'a mut Command {
    program.env("HOME", home).env("CFFIXED_USER_HOME", home)
}
