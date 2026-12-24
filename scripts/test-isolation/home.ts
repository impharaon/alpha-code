// The one place where a harness says which home a program it starts has. It takes both variables: `HOME` is what programs and shells go
// by, and macOS itself answers with the library of whoever is logged in (`NSHomeDirectory`), whatever `HOME` says, until
// `CFFIXED_USER_HOME` names another home. With `HOME` alone an application of ours finds what the real one of this computer stored.
// The Rust tests have the same in `codepuppy-desktop/tests/support/home.rs`.

/** The variables of a program that lives in `home`. */
export const homeVariables = (home: string) => ({ HOME: home, CFFIXED_USER_HOME: home })

/** What `cargo test` is told so that the test programs it runs live in `home`, and cargo itself where it is. */
export const testsLiveIn = (home: string) =>
  ["--config", `target.'cfg(all())'.runner=${JSON.stringify(["/usr/bin/env", ...Object.entries(homeVariables(home)).map(([name, value]) => `${name}=${value}`)])}`]
