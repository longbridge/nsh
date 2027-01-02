//! Command-line contracts, through the installed binary interface.
#[cfg(unix)]
mod check;
#[cfg(unix)]
mod check_json;
#[cfg(unix)]
mod git_hook;
mod next_steps;
#[cfg(unix)]
mod nshm;
#[cfg(unix)]
mod open_files;
#[cfg(unix)]
mod output_links;
mod platform;
#[cfg(unix)]
mod runtime;
#[cfg(unix)]
#[path = "../../src/test_program.rs"]
mod test_program;
#[cfg(unix)]
mod tui;
