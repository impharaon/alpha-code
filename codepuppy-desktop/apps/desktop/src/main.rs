//! Native desktop entry point: `--headless-smoke` renders one frame without a window and
//! `--data-root <absolute path>` replaces this build's default data root.

use codepuppy_desktop::{LaunchError, launch, parse_arguments};
use codepuppy_platform::ExitCode;

fn main() -> ExitCode {
    let options = parse_arguments(std::env::args().skip(1)).map_err(LaunchError::from);
    match options.and_then(|options| launch(&options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::from(error.exit_code())
        }
    }
}
