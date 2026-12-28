//! What runs the installation an extension declares (`setup.addon.command`) once the user approved it. Such a command
//! may begin with `uvx` or `npx`: those are the programs of the application then, whatever the user has of them
//! (`addonLaunch` of `package-manager-execution.ts`).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The programs of the application that run the packages of a registry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddonRunners {
    pub uvx: PathBuf,
    pub node: PathBuf,
    /// The program of `npx`, which this Node runs.
    pub npx_cli: PathBuf,
    /// The Python `uvx` runs a package with.
    pub python: Option<String>,
    /// The folder both keep in what they load: the packages, and the Pythons `uvx` fetches for them. It is there, and no
    /// fence leaves it open. What the shells and the connectors keep is anybody's in one.
    pub own: PathBuf,
}

/// How a program is started.
#[derive(Clone, PartialEq, Eq)]
pub struct AddonLaunch {
    pub executable: PathBuf,
    pub args: Vec<OsString>,
    pub variables: BTreeMap<OsString, OsString>,
}

impl std::fmt::Debug for AddonLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Its arguments and variables may hold secrets.
        f.debug_struct("AddonLaunch").field("executable", &self.executable).finish_non_exhaustive()
    }
}

impl AddonRunners {
    /// How `program` is started with `argv` among `variables`; `None` for one these are not for.
    pub fn launch(
        &self,
        program: &str,
        argv: &[String],
        mut variables: BTreeMap<OsString, OsString>,
    ) -> Option<AddonLaunch> {
        let argv = argv.iter().map(OsString::from);
        let own = |name: &str| Some(self.own.join(name).into_os_string());
        let (executable, args, told) = match program {
            "uvx" => {
                let told = vec![
                    ("UV_PYTHON", self.python.as_ref().map(OsString::from)),
                    ("UV_PYTHON_PREFERENCE", Some("only-managed".into())),
                    ("UV_PYTHON_INSTALL_BIN", Some("false".into())),
                    ("UV_PYTHON_INSTALL_DIR", own("python")),
                    ("UV_CACHE_DIR", own("uv")),
                    ("UV_TOOL_DIR", own("tools")),
                ];
                (&self.uvx, argv.collect(), told)
            }
            "npx" => {
                // It would run what the project it starts in has by that name.
                let elsewhere = [self.npx_cli.as_os_str(), "--prefix".as_ref(), self.own.as_os_str()];
                let args = elsewhere.map(OsStr::to_owned).into_iter().chain(argv).collect();
                (&self.node, args, vec![("npm_config_cache", own("npm"))])
            }
            _ => return None,
        };
        variables.extend(told.into_iter().filter_map(|(name, value)| Some((name.into(), value?))));
        // What the package itself starts by name is found here first.
        let mut folders: Vec<_> = [&self.uvx, &self.node].iter().filter_map(|program| program.parent()).collect();
        folders.dedup();
        let known = variables.get(OsStr::new("PATH")).filter(|path| !path.is_empty()).cloned();
        let folders = folders.into_iter().map(Path::to_path_buf);
        let path = std::env::join_paths(folders.chain(known.iter().flat_map(std::env::split_paths))).ok()?;
        variables.insert("PATH".into(), path);
        Some(AddonLaunch { executable: executable.clone(), args, variables })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn runners() -> AddonRunners {
        AddonRunners {
            uvx: "/app/runners/uvx".into(),
            node: "/app/node/bin/node".into(),
            npx_cli: "/app/runners/npx-cli.js".into(),
            python: Some(String::from("3.12.11")),
            own: "/data/addons".into(),
        }
    }

    fn started(program: &str, argv: &[&str], variables: &[(&str, &str)]) -> Option<(String, String, Vec<String>)> {
        let argv: Vec<_> = argv.iter().map(ToString::to_string).collect();
        let variables = variables.iter().map(|(name, value)| (name.into(), value.into())).collect();
        let launch = runners().launch(program, &argv, variables)?;
        let text = |part: &OsStr| part.to_str().unwrap().to_owned();
        let args: Vec<_> = launch.args.iter().map(|part| text(part)).collect();
        let named = |(name, value): (&OsString, &OsString)| format!("{}={}", text(name), text(value));
        Some((
            text(launch.executable.as_os_str()),
            args.join("|"),
            launch.variables.iter().map(named).collect::<Vec<_>>(),
        ))
    }

    /// The commands and what they come to are those of `package-manager-execution.test.ts`.
    #[test]
    fn an_addon_that_names_uvx_or_npx_runs_on_the_programs_of_the_application() {
        let kept = [("UV_CACHE_DIR", "/shells/uv"), ("npm_config_cache", "/shells/npm")];
        let user = [("PATH", "/user/bin:/usr/bin:/bin"), ("UV_PYTHON", "3.9"), ("HOME", "/user"), kept[0], kept[1]];
        let uvx = started("uvx", &["sketchpad-mcp==1.0.0", "install-addon", "--target", "My Add-ons"], &user);
        let (executable, args, variables) = uvx.unwrap();
        assert_eq!(executable, "/app/runners/uvx");
        assert_eq!(args, "sketchpad-mcp==1.0.0|install-addon|--target|My Add-ons");
        let expected = [
            "HOME=/user",
            "PATH=/app/runners:/app/node/bin:/user/bin:/usr/bin:/bin",
            "UV_CACHE_DIR=/data/addons/uv",
            "UV_PYTHON=3.12.11",
            "UV_PYTHON_INSTALL_BIN=false",
            "UV_PYTHON_INSTALL_DIR=/data/addons/python",
            "UV_PYTHON_PREFERENCE=only-managed",
            "UV_TOOL_DIR=/data/addons/tools",
            "npm_config_cache=/shells/npm",
        ];
        assert_eq!(variables, expected);
        let (executable, args, variables) = started("npx", &["-y", "sketchpad-addon@1.0.0", "install"], &user).unwrap();
        assert_eq!(executable, "/app/node/bin/node");
        assert_eq!(args, "/app/runners/npx-cli.js|--prefix|/data/addons|-y|sketchpad-addon@1.0.0|install");
        let shells = "UV_CACHE_DIR=/shells/uv";
        let own = "npm_config_cache=/data/addons/npm";
        assert_eq!(variables, ["HOME=/user", expected[1], shells, "UV_PYTHON=3.9", own]);
        // One that has no path at all still finds the programs, and nothing of the folder it runs in.
        assert_eq!(started("npx", &[], &[]).unwrap().2, ["PATH=/app/runners:/app/node/bin", own]);
        assert_eq!(started("blender", &["--install"], &user), None);
    }
}
