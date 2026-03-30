//! CLI binary discovery for the Podman runtime.
//!
//! Searches for the `podman` binary using environment variables and `PATH`,
//! then validates it by checking version output.

use std::env;
use std::path::{Path, PathBuf};

use tracing::{debug, warn};

use crate::sdk::PodmanCli;
use crate::sdk::run::run_cli;
use crate::sdk::types::VersionOutput;

/// Name of the environment variable that overrides binary lookup.
const ENV_BINARY_PATH: &str = "CELLA_PODMAN_PATH";

/// Default binary name to search for in `PATH`.
const BINARY_NAME: &str = "podman";

/// Discover the Podman CLI binary.
///
/// Strategy:
/// 1. Check `CELLA_PODMAN_PATH` environment variable
/// 2. Search for `podman` in `PATH`
/// 3. Run `podman version --format json` to validate it is Podman
///
/// Returns `None` if the binary is not found or validation fails.
pub fn discover() -> Option<PodmanCli> {
    let binary_path = find_binary()?;
    debug!(path = %binary_path.display(), "found podman binary");

    let rt = tokio::runtime::Handle::try_current();
    let version_result = if let Ok(handle) = rt {
        tokio::task::block_in_place(|| handle.block_on(validate_binary(&binary_path)))
    } else {
        let rt = tokio::runtime::Runtime::new().ok()?;
        rt.block_on(validate_binary(&binary_path))
    };

    match version_result {
        Ok(version) => {
            debug!(version, "validated Podman CLI");
            Some(PodmanCli::new(binary_path, version))
        }
        Err(e) => {
            debug!(error = %e, "binary at path is not a valid Podman CLI");
            None
        }
    }
}

/// Locate the binary on disk.
fn find_binary() -> Option<PathBuf> {
    if let Ok(path) = env::var(ENV_BINARY_PATH) {
        let p = PathBuf::from(&path);
        if p.is_file() {
            return Some(p);
        }
        warn!(
            path,
            "{ENV_BINARY_PATH} is set but does not point to an existing file"
        );
    }

    which_binary(BINARY_NAME)
}

/// Search `PATH` for an executable with the given name.
fn which_binary(name: &str) -> Option<PathBuf> {
    let path_var = env::var("PATH").ok()?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Run `podman version --format json` and extract the version string.
///
/// Returns `Err` if the binary cannot be executed or the output does not
/// look like Podman.
async fn validate_binary(binary: &Path) -> Result<String, String> {
    let output = run_cli(binary, &["version", "--format", "json"])
        .await
        .map_err(|e| format!("failed to run version command: {e}"))?;

    if output.exit_code != 0 {
        return Err(format!(
            "version command exited with code {}",
            output.exit_code
        ));
    }

    let version_output: VersionOutput = serde_json::from_str(&output.stdout)
        .map_err(|e| format!("failed to parse version JSON: {e}"))?;

    let version = version_output
        .client
        .as_ref()
        .and_then(|c| c.version.clone())
        .or_else(|| {
            version_output
                .server
                .as_ref()
                .and_then(|s| s.version.clone())
        })
        .unwrap_or_else(|| "unknown".to_string());

    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_binary_finds_sh() {
        let result = which_binary("sh");
        assert!(result.is_some(), "expected to find 'sh' in PATH");
    }

    #[test]
    fn which_binary_returns_none_for_nonexistent() {
        let result = which_binary("definitely_not_a_real_binary_xyz");
        assert!(result.is_none());
    }
}
