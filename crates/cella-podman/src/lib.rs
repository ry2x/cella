//! Podman backend for cella.
//!
//! This crate implements `cella_backend::ContainerBackend` by driving
//! the `podman` CLI binary.

pub mod backend;
pub mod discovery;
pub mod sdk;

pub use backend::PodmanBackend;
