//! Native desktop entry point: `--headless-smoke` renders one frame without a window and
//! `--data-root <absolute path>` replaces this build's default data root.

use codepuppy_desktop::{LaunchError, launch, parse_arguments};
use codepuppy_platform::ExitCode;
use codepuppy_platform::system::app_update::run_update_helper;
use codepuppy_ui::host::announce_start;

fn main() -> ExitCode {
    // This program is also what puts a newer release of itself in place. Then it does that and nothing else.
    run_update_helper();
    // The helper that opened a new release puts the old one back unless that one says that it came up.
    announce_start();
    let options = parse_arguments(std::env::args().skip(1)).map_err(LaunchError::from);
    match options.and_then(|options| launch(&options)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error}");
            ExitCode::from(error.exit_code())
        }
    }
}
