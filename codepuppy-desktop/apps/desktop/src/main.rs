//! Native desktop entry point. `--headless-smoke` renders one frame without a window.

use codepuppy_desktop::{LaunchError, LaunchMode, launch};

fn main() -> Result<(), LaunchError> {
    let headless = std::env::args().skip(1).any(|argument| argument == "--headless-smoke");
    launch(if headless { LaunchMode::HeadlessSmoke } else { LaunchMode::Window })
}
