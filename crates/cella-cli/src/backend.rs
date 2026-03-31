//! Container backend selection and connection.

use cella_backend::{BackendKind, ContainerBackend};
use cella_docker::DockerClient;

/// User-selected container backend.
#[derive(Clone, clap::ValueEnum)]
pub enum BackendChoice {
    Docker,
    #[value(name = "apple-container")]
    AppleContainer,
    Podman,
}

impl BackendChoice {
    pub const fn to_kind(&self) -> BackendKind {
        match self {
            Self::Docker => BackendKind::Docker,
            Self::AppleContainer => BackendKind::AppleContainer,
            Self::Podman => BackendKind::Podman,
        }
    }
}

/// Resolve the container backend from user choice, auto-detecting if needed.
///
/// When `choice` is `None`, auto-detection tries Docker first, then Podman,
/// and finally Apple Container as a macOS fallback.
///
/// # Errors
///
/// Returns error if no backend is available.
pub fn resolve_backend(
    choice: Option<&BackendChoice>,
    docker_host: Option<&str>,
) -> Result<Box<dyn ContainerBackend>, Box<dyn std::error::Error>> {
    match choice {
        Some(BackendChoice::Docker) => connect_docker_backend(docker_host),
        Some(BackendChoice::AppleContainer) => connect_apple_container_backend(),
        Some(BackendChoice::Podman) => connect_podman_backend(),
        None => auto_detect(docker_host),
    }
}

fn auto_detect(
    docker_host: Option<&str>,
) -> Result<Box<dyn ContainerBackend>, Box<dyn std::error::Error>> {
    // Docker is highest priority
    if let Ok(client) = connect_docker_backend(docker_host) {
        return Ok(client);
    }

    // Podman is second priority
    if let Ok(client) = connect_podman_backend() {
        return Ok(client);
    }

    // Apple Container is lowest priority fallback
    if let Ok(client) = connect_apple_container_backend() {
        return Ok(client);
    }

    Err(
        "No container backend available. Install Docker, Podman, or Apple Container (macOS 26+, Apple Silicon)."
            .into(),
    )
}

fn connect_docker_backend(
    docker_host: Option<&str>,
) -> Result<Box<dyn ContainerBackend>, Box<dyn std::error::Error>> {
    let client = docker_host.map_or_else(DockerClient::connect, |host| {
        DockerClient::connect_with_host(host)
    })?;
    Ok(Box::new(client))
}

fn connect_apple_container_backend() -> Result<Box<dyn ContainerBackend>, Box<dyn std::error::Error>>
{
    let cli = cella_container::discovery::discover()
        .ok_or("Apple Container CLI not found. Install from https://github.com/apple/container")?;

    eprintln!(
        "warning: Apple Container backend is experimental. \
         Report issues at https://github.com/eve0415/cella/issues"
    );

    Ok(Box::new(cella_container::AppleContainerBackend::new(cli)))
}

fn connect_podman_backend() -> Result<Box<dyn ContainerBackend>, Box<dyn std::error::Error>> {
    // Require DOCKER_HOST to be set so the Docker-compatible API layer works.
    // We do not mutate the environment; the user must configure it explicitly.
    cella_podman::discovery::validate_docker_host()
        .map_err(|msg| Box::<dyn std::error::Error>::from(msg))?;

    let cli = cella_podman::discovery::discover()
        .ok_or("Podman CLI not found. Install from https://podman.io")?;
    Ok(Box::new(cella_podman::PodmanBackend::new(cli)))
}
