//! Native desktop entry point: `--headless-smoke` renders one frame without a window and
//! `--data-root <absolute path>` replaces this build's default data root.

use codepuppy_desktop::{LaunchError, launch, parse_arguments};

fn main() -> Result<(), LaunchError> {
    let options = parse_arguments(std::env::args().skip(1))?;
    launch(&options)
}
