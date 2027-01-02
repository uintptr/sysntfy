//! Says from which version and commit the programs are built.

/// The version in `Cargo.toml` and the commit, such as "1.0.2 (da859f2)". The commit ends with
/// "-dirty" if there were changes that were not committed.
///
/// `env!` reads a variable while compiling. Cargo sets the first one, and `build.rs` the second.
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("GIT_COMMIT"), ")");
