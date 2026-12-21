//! Native desktop entry point. The window and event loop arrive with T02.

fn main() {
    if let Err(error) = codepuppy_desktop::run() {
        eprintln!("codepuppy-desktop: {error}");
    }
}
