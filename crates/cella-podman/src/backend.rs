//! `ContainerBackend` implementation for the Podman runtime.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use cella_backend::{
    BackendError, BackendKind, BoxFuture, BuildOptions, ContainerBackend, ContainerInfo,
    ContainerState, CreateContainerOptions, ExecOptions, ExecResult, FileToUpload, GpuRequest,
    ImageDetails, InteractiveExecOptions, MountInfo, PortBinding, RunArgsOverrides,
};
use tracing::{debug, warn};

use crate::sdk::PodmanCli;
use crate::sdk::types::{ContainerInspect, ContainerListEntry, InspectNetworkSettings};

/// Podman backend — drives the `podman` CLI binary.
pub struct PodmanBackend {
    cli: PodmanCli,
}

impl PodmanBackend {
    /// Create a new backend wrapping the given CLI handle.
    pub fn new(cli: PodmanCli) -> Self {
        Self { cli }
    }
}

// ---------------------------------------------------------------------------
// Trait implementation
// ---------------------------------------------------------------------------

impl ContainerBackend for PodmanBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Podman
    }

    // -- Container operations --

    fn find_container<'a>(
        &'a self,
        workspace_root: &'a Path,
    ) -> BoxFuture<'a, Result<Option<ContainerInfo>, BackendError>> {
        Box::pin(async move {
            let canonical = workspace_root
                .canonicalize()
                .unwrap_or_else(|_| workspace_root.to_path_buf());
            let canonical_str = canonical.to_string_lossy();

            let entries = self.cli.list(None).await?;

            for entry in entries {
                if let Some(info) = list_entry_to_container_info(&entry)
                    && info
                        .labels
                        .get("dev.cella.workspace_path")
                        .is_some_and(|wp| wp == canonical_str.as_ref())
                {
                    return Ok(Some(info));
                }
            }
            Ok(None)
        })
    }

    fn create_container<'a>(
        &'a self,
        opts: &'a CreateContainerOptions,
    ) -> BoxFuture<'a, Result<String, BackendError>> {
        Box::pin(async move {
            let args = build_create_args(opts);
            debug!(?args, "podman create arguments");
            self.cli.create(&args).await
        })
    }

    fn start_container<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), BackendError>> {
        Box::pin(async move { self.cli.start(id).await })
    }

    fn stop_container<'a>(&'a self, id: &'a str) -> BoxFuture<'a, Result<(), BackendError>> {
        Box::pin(async move { self.cli.stop(id).await })
    }

    fn remove_container<'a>(
        &'a self,
        id: &'a str,
        _remove_volumes: bool,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        Box::pin(async move { self.cli.rm(id).await })
    }

    fn inspect_container<'a>(
        &'a self,
        id: &'a str,
    ) -> BoxFuture<'a, Result<ContainerInfo, BackendError>> {
        Box::pin(async move {
            let entry = self.cli.inspect(id).await?;
            inspect_entry_to_container_info(&entry).ok_or_else(|| BackendError::ContainerNotFound {
                identifier: id.to_string(),
            })
        })
    }

    fn list_cella_containers(
        &self,
        running_only: bool,
    ) -> BoxFuture<'_, Result<Vec<ContainerInfo>, BackendError>> {
        Box::pin(async move {
            let entries = self.cli.list(None).await?;
            let mut results = Vec::new();
            for entry in &entries {
                if let Some(info) = list_entry_to_container_info(entry) {
                    if info.labels.contains_key("dev.cella.tool") {
                        if running_only && info.state != ContainerState::Running {
                            continue;
                        }
                        results.push(info);
                    }
                }
            }
            Ok(results)
        })
    }

    fn container_logs<'a>(
        &'a self,
        id: &'a str,
        tail: u32,
    ) -> BoxFuture<'a, Result<String, BackendError>> {
        Box::pin(async move { self.cli.logs(id, tail).await })
    }

    // -- Exec operations --

    fn exec_command<'a>(
        &'a self,
        container_id: &'a str,
        opts: &'a ExecOptions,
    ) -> BoxFuture<'a, Result<ExecResult, BackendError>> {
        Box::pin(async move {
            let (exit_code, stdout, stderr) = self
                .cli
                .exec_capture(
                    container_id,
                    &opts.cmd,
                    opts.user.as_deref(),
                    opts.env.as_deref(),
                    opts.working_dir.as_deref(),
                )
                .await?;
            Ok(ExecResult {
                exit_code,
                stdout,
                stderr,
            })
        })
    }

    fn exec_stream<'a>(
        &'a self,
        container_id: &'a str,
        opts: &'a ExecOptions,
        mut stdout_writer: Box<dyn Write + Send + 'a>,
        mut stderr_writer: Box<dyn Write + Send + 'a>,
    ) -> BoxFuture<'a, Result<ExecResult, BackendError>> {
        Box::pin(async move {
            let (exit_code, stdout, stderr) = self
                .cli
                .exec_capture(
                    container_id,
                    &opts.cmd,
                    opts.user.as_deref(),
                    opts.env.as_deref(),
                    opts.working_dir.as_deref(),
                )
                .await?;

            let _ = stdout_writer.write_all(stdout.as_bytes());
            let _ = stderr_writer.write_all(stderr.as_bytes());

            Ok(ExecResult {
                exit_code,
                stdout,
                stderr,
            })
        })
    }

    fn exec_interactive<'a>(
        &'a self,
        container_id: &'a str,
        opts: &'a InteractiveExecOptions,
    ) -> BoxFuture<'a, Result<i64, BackendError>> {
        Box::pin(async move {
            let mut args = vec!["exec".to_string()];

            if opts.tty {
                args.push("-it".to_string());
            }
            if let Some(ref u) = opts.user {
                args.push("--user".to_string());
                args.push(u.clone());
            }
            if let Some(ref vars) = opts.env {
                for var in vars {
                    args.push("-e".to_string());
                    args.push(var.clone());
                }
            }
            if let Some(ref wd) = opts.working_dir {
                args.push("-w".to_string());
                args.push(wd.clone());
            }

            args.push(container_id.to_string());
            for c in &opts.cmd {
                args.push(c.clone());
            }

            let status = std::process::Command::new(self.cli.binary_path())
                .args(&args)
                .stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .status()
                .map_err(|e| BackendError::HostCommandFailed {
                    command: format!("{} {}", self.cli.binary_path().display(), args.join(" ")),
                    source: e,
                })?;

            Ok(i64::from(status.code().unwrap_or(-1)))
        })
    }

    fn exec_detached<'a>(
        &'a self,
        container_id: &'a str,
        opts: &'a ExecOptions,
    ) -> BoxFuture<'a, Result<String, BackendError>> {
        Box::pin(async move {
            let mut args = vec!["exec".to_string(), "-d".to_string()];

            if let Some(ref u) = opts.user {
                args.push("--user".to_string());
                args.push(u.clone());
            }
            if let Some(ref vars) = opts.env {
                for var in vars {
                    args.push("-e".to_string());
                    args.push(var.clone());
                }
            }
            if let Some(ref wd) = opts.working_dir {
                args.push("-w".to_string());
                args.push(wd.clone());
            }

            args.push(container_id.to_string());
            for c in &opts.cmd {
                args.push(c.clone());
            }

            let output =
                crate::sdk::run::run_cli_owned(self.cli.binary_path(), &args).await?;
            if output.exit_code != 0 {
                return Err(BackendError::Runtime(output.stderr.into()));
            }
            Ok(output.stdout.trim().to_string())
        })
    }

    // -- Image operations --

    fn pull_image<'a>(&'a self, image: &'a str) -> BoxFuture<'a, Result<(), BackendError>> {
        Box::pin(async move { self.cli.pull(image).await })
    }

    fn build_image<'a>(
        &'a self,
        opts: &'a BuildOptions,
    ) -> BoxFuture<'a, Result<String, BackendError>> {
        Box::pin(async move {
            let build_args: Vec<(String, String)> = opts
                .args
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            self.cli
                .build(
                    &opts.context_path,
                    &opts.dockerfile,
                    &opts.image_name,
                    &build_args,
                    opts.target.as_deref(),
                    &opts.cache_from,
                )
                .await
        })
    }

    fn image_exists<'a>(&'a self, image: &'a str) -> BoxFuture<'a, Result<bool, BackendError>> {
        Box::pin(async move { self.cli.image_exists(image).await })
    }

    fn inspect_image_details<'a>(
        &'a self,
        image: &'a str,
    ) -> BoxFuture<'a, Result<ImageDetails, BackendError>> {
        Box::pin(async move {
            let inspect = self.cli.image_inspect(image).await?;
            let config = inspect.config.as_ref();

            let user = config
                .and_then(|c| c.user.as_deref())
                .map(parse_image_user)
                .unwrap_or_else(|| "root".to_string());

            let env = config
                .and_then(|c| c.env.clone())
                .unwrap_or_default();

            let metadata = config
                .and_then(|c| c.labels.as_ref())
                .and_then(|l| l.get("devcontainer.metadata").cloned())
                .or_else(|| {
                    config
                        .and_then(|c| c.labels.as_ref())
                        .and_then(|l| l.get("dev.containers.metadata").cloned())
                });

            Ok(ImageDetails {
                user,
                env,
                metadata,
            })
        })
    }

    // -- File injection --

    fn upload_files<'a>(
        &'a self,
        container_id: &'a str,
        files: &'a [FileToUpload],
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        Box::pin(async move {
            let staging_dir = temp_staging_dir(container_id);
            tokio::fs::create_dir_all(&staging_dir).await?;

            for file in files {
                let filename = file
                    .path
                    .trim_start_matches('/')
                    .replace('/', "_");
                let host_path = staging_dir.join(&filename);

                tokio::fs::write(&host_path, &file.content).await?;

                // Ensure parent directory exists inside the container.
                if let Some(parent) = Path::new(&file.path).parent()
                    && parent != Path::new("/")
                    && !parent.as_os_str().is_empty()
                {
                    let mkdir_cmd = vec![
                        "mkdir".to_string(),
                        "-p".to_string(),
                        parent.to_string_lossy().to_string(),
                    ];
                    let _ = self
                        .cli
                        .exec_capture(container_id, &mkdir_cmd, Some("root"), None, None)
                        .await;
                }

                // Copy file into container using `podman cp`.
                self.cli
                    .cp_into(&host_path, container_id, &file.path)
                    .await?;

                // Set permissions.
                let chmod_cmd = vec![
                    "chmod".to_string(),
                    format!("{:o}", file.mode),
                    file.path.clone(),
                ];
                let (exit_code, _, stderr) = self
                    .cli
                    .exec_capture(container_id, &chmod_cmd, Some("root"), None, None)
                    .await?;
                if exit_code != 0 {
                    return Err(BackendError::Runtime(
                        format!("chmod failed for {}: {stderr}", file.path).into(),
                    ));
                }
            }

            // Clean up host staging directory.
            let _ = tokio::fs::remove_dir_all(&staging_dir).await;

            Ok(())
        })
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Return a temporary host-side staging directory for `podman cp` uploads.
fn temp_staging_dir(container_id: &str) -> PathBuf {
    std::env::var("HOME").map_or_else(
        |_| PathBuf::from(format!("/tmp/cella-podman/{container_id}")),
        |h| {
            PathBuf::from(h)
                .join(".cache")
                .join("cella")
                .join("podman")
                .join(container_id)
        },
    )
}

/// Build CLI arguments for `podman create` from `CreateContainerOptions`.
fn build_create_args(opts: &CreateContainerOptions) -> Vec<String> {
    let mut args = Vec::new();

    // Name
    args.push("--name".to_string());
    args.push(opts.name.clone());

    // Labels
    for (key, value) in &opts.labels {
        args.push("--label".to_string());
        args.push(format!("{key}={value}"));
    }

    // Environment variables
    for var in &opts.env {
        args.push("-e".to_string());
        args.push(var.clone());
    }
    for var in &opts.remote_env {
        args.push("-e".to_string());
        args.push(var.clone());
    }

    // User
    if let Some(ref user) = opts.user {
        args.push("-u".to_string());
        args.push(user.clone());
    }

    // Working directory
    args.push("-w".to_string());
    args.push(opts.workspace_folder.clone());

    // Workspace mount
    if let Some(ref wm) = opts.workspace_mount {
        args.push("--volume".to_string());
        args.push(format!("{}:{}", wm.source, wm.target));
    }

    // Additional mounts
    for mount in &opts.mounts {
        args.push("--volume".to_string());
        args.push(format!("{}:{}", mount.source, mount.target));
    }

    // Port bindings
    for (container_port, forwards) in &opts.port_bindings {
        for fwd in forwards {
            let host_part = match (&fwd.host_ip, &fwd.host_port) {
                (Some(ip), Some(port)) => format!("{ip}:{port}"),
                (None, Some(port)) => port.clone(),
                (Some(ip), None) => format!("{ip}:"),
                (None, None) => String::new(),
            };
            args.push("-p".to_string());
            if host_part.is_empty() {
                args.push(container_port.clone());
            } else {
                args.push(format!("{host_part}:{container_port}"));
            }
        }
    }

    // Entrypoint
    if let Some(ref ep) = opts.entrypoint
        && !ep.is_empty()
    {
        args.push("--entrypoint".to_string());
        args.push(ep.join(" "));
    }

    // Privileged
    if opts.privileged {
        args.push("--privileged".to_string());
    }

    // Capabilities
    for cap in &opts.cap_add {
        args.push("--cap-add".to_string());
        args.push(cap.clone());
    }

    // Security options
    for opt in &opts.security_opt {
        args.push("--security-opt".to_string());
        args.push(opt.clone());
    }

    // RunArgs overrides
    if let Some(ref overrides) = opts.run_args_overrides {
        apply_run_args_overrides(&mut args, overrides);
    }

    // GPU support (Podman uses --device nvidia.com/gpu=all or --gpus)
    if let Some(ref gpu) = opts.gpu_request {
        apply_gpu_request(&mut args, gpu);
    }

    // Image goes last.
    args.push(opts.image.clone());

    // Command after image.
    if let Some(ref cmd) = opts.cmd {
        for c in cmd {
            args.push(c.clone());
        }
    }

    args
}

/// Apply `RunArgsOverrides` fields to the argument list.
fn apply_run_args_overrides(
    args: &mut Vec<String>,
    overrides: &RunArgsOverrides,
) {
    if let Some(ref net) = overrides.network_mode {
        args.push("--network".to_string());
        args.push(net.clone());
    }
    if let Some(ref hostname) = overrides.hostname {
        args.push("--hostname".to_string());
        args.push(hostname.clone());
    }
    for dns in &overrides.dns {
        args.push("--dns".to_string());
        args.push(dns.clone());
    }
    for search in &overrides.dns_search {
        args.push("--dns-search".to_string());
        args.push(search.clone());
    }
    for host in &overrides.extra_hosts {
        args.push("--add-host".to_string());
        args.push(host.clone());
    }
    if let Some(ref mac) = overrides.mac_address {
        args.push("--mac-address".to_string());
        args.push(mac.clone());
    }
    if let Some(mem) = overrides.memory {
        args.push("--memory".to_string());
        args.push(mem.to_string());
    }
    if let Some(shm) = overrides.shm_size {
        args.push("--shm-size".to_string());
        args.push(shm.to_string());
    }
    for opt in &overrides.security_opt {
        args.push("--security-opt".to_string());
        args.push(opt.clone());
    }
    if let Some(ref userns) = overrides.userns_mode {
        args.push("--userns".to_string());
        args.push(userns.clone());
    }
    for device in &overrides.devices {
        args.push("--device".to_string());
        args.push(format!(
            "{}:{}:{}",
            device.path_on_host, device.path_in_container, device.cgroup_permissions
        ));
    }
    for ulimit in &overrides.ulimits {
        args.push("--ulimit".to_string());
        args.push(format!("{}={}:{}", ulimit.name, ulimit.soft, ulimit.hard));
    }
    for (key, value) in &overrides.sysctls {
        args.push("--sysctl".to_string());
        args.push(format!("{key}={value}"));
    }
    if let Some(ref ipc) = overrides.ipc_mode {
        args.push("--ipc".to_string());
        args.push(ipc.clone());
    }
    if let Some(ref pid) = overrides.pid_mode {
        args.push("--pid".to_string());
        args.push(pid.clone());
    }
    if let Some(privileged) = overrides.privileged {
        if privileged {
            args.push("--privileged".to_string());
        }
    }
    if let Some(init) = overrides.init {
        if init {
            args.push("--init".to_string());
        }
    }
    if let Some(ref restart) = overrides.restart_policy {
        args.push("--restart".to_string());
        args.push(restart.clone());
    }
    if !overrides.unrecognized.is_empty() {
        warn!(
            args = ?overrides.unrecognized,
            "unrecognized runArgs passed to Podman backend; ignoring"
        );
    }
}

/// Apply GPU request to the argument list.
fn apply_gpu_request(args: &mut Vec<String>, gpu: &GpuRequest) {
    match gpu {
        GpuRequest::All => {
            args.push("--gpus".to_string());
            args.push("all".to_string());
        }
        GpuRequest::Count(n) => {
            args.push("--gpus".to_string());
            args.push(n.to_string());
        }
        GpuRequest::DeviceIds(ids) => {
            args.push("--gpus".to_string());
            args.push(format!("device={}", ids.join(",")));
        }
    }
}

/// Extract the user portion from an image user spec (strip group if present).
fn parse_image_user(user: &str) -> String {
    user.split(':').next().unwrap_or(user).to_string()
}

/// Convert a `ContainerListEntry` (from `podman ps`) into a `ContainerInfo`.
fn list_entry_to_container_info(entry: &ContainerListEntry) -> Option<ContainerInfo> {
    let id = entry.id.clone()?;
    let name = entry
        .names
        .as_ref()
        .and_then(|n| n.first())
        .cloned()
        .unwrap_or_default();

    let state = entry
        .state
        .as_deref()
        .map_or_else(|| ContainerState::Other("unknown".to_string()), ContainerState::parse);

    let labels = entry.labels.clone().unwrap_or_default();
    let config_hash = labels.get("dev.cella.config_hash").cloned();

    let ports = entry
        .ports
        .as_ref()
        .map(|ps| {
            ps.iter()
                .filter_map(|p| {
                    Some(PortBinding {
                        container_port: p.container_port?,
                        host_port: p.host_port,
                        protocol: p
                            .protocol
                            .clone()
                            .unwrap_or_else(|| "tcp".to_string()),
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    Some(ContainerInfo {
        id,
        name,
        state,
        exit_code: entry.exit_code,
        labels,
        config_hash,
        ports,
        created_at: entry.created_at.clone(),
        container_user: None,
        image: entry.image.clone(),
        mounts: Vec::new(),
        backend: BackendKind::Podman,
    })
}

/// Convert a `ContainerInspect` (from `podman inspect`) into a `ContainerInfo`.
fn inspect_entry_to_container_info(entry: &ContainerInspect) -> Option<ContainerInfo> {
    let id = entry.id.clone()?;
    let name = entry.name.clone().unwrap_or_default();

    let state = entry
        .state
        .as_ref()
        .and_then(|s| s.status.as_deref())
        .map_or_else(
            || ContainerState::Other("unknown".to_string()),
            ContainerState::parse,
        );

    let exit_code = entry.state.as_ref().and_then(|s| s.exit_code);

    let labels = entry
        .config
        .as_ref()
        .and_then(|c| c.labels.clone())
        .unwrap_or_default();

    let config_hash = labels.get("dev.cella.config_hash").cloned();
    let container_user = entry.config.as_ref().and_then(|c| c.user.clone());
    let image = entry
        .image_name
        .clone()
        .or_else(|| entry.config.as_ref().and_then(|c| c.image.clone()));

    let mounts = entry
        .mounts
        .as_ref()
        .map(|ms| {
            ms.iter()
                .map(|m| MountInfo {
                    mount_type: m
                        .mount_type
                        .clone()
                        .unwrap_or_else(|| "bind".to_string()),
                    source: m.source.clone().unwrap_or_default(),
                    destination: m.destination.clone().unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();

    let ports = parse_inspect_ports(entry.network_settings.as_ref());

    Some(ContainerInfo {
        id,
        name,
        state,
        exit_code,
        labels,
        config_hash,
        ports,
        created_at: None,
        container_user,
        image,
        mounts,
        backend: BackendKind::Podman,
    })
}

/// Parse port bindings from `podman inspect` network settings.
fn parse_inspect_ports(settings: Option<&InspectNetworkSettings>) -> Vec<PortBinding> {
    let ports_map = match settings.and_then(|s| s.ports.as_ref()) {
        Some(p) => p,
        None => return Vec::new(),
    };

    let mut result = Vec::new();
    for (key, bindings) in ports_map {
        // key format: "<port>/<protocol>"
        let (port_str, proto) = key
            .rsplit_once('/')
            .unwrap_or((key.as_str(), "tcp"));
        let container_port: u16 = match port_str.parse() {
            Ok(p) => p,
            Err(_) => continue,
        };

        let host_bindings = match bindings {
            Some(b) => b,
            None => {
                result.push(PortBinding {
                    container_port,
                    host_port: None,
                    protocol: proto.to_string(),
                });
                continue;
            }
        };

        for binding in host_bindings {
            let host_port = binding
                .host_port
                .as_deref()
                .and_then(|p| p.parse::<u16>().ok());
            result.push(PortBinding {
                container_port,
                host_port,
                protocol: proto.to_string(),
            });
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_image_user_strips_group() {
        assert_eq!(parse_image_user("1000:1000"), "1000");
        assert_eq!(parse_image_user("user"), "user");
        assert_eq!(parse_image_user(""), "");
    }

    #[test]
    fn list_entry_to_info_running() {
        let entry = ContainerListEntry {
            id: Some("abc123".to_string()),
            names: Some(vec!["my-container".to_string()]),
            state: Some("running".to_string()),
            exit_code: Some(0),
            image: Some("ubuntu:latest".to_string()),
            labels: Some({
                let mut m = HashMap::new();
                m.insert("dev.cella.tool".to_string(), "cella".to_string());
                m
            }),
            ports: None,
            created_at: None,
        };

        let info = list_entry_to_container_info(&entry).unwrap();
        assert_eq!(info.id, "abc123");
        assert_eq!(info.name, "my-container");
        assert_eq!(info.state, ContainerState::Running);
        assert!(info.labels.contains_key("dev.cella.tool"));
    }

    #[test]
    fn list_entry_missing_id_returns_none() {
        let entry = ContainerListEntry {
            id: None,
            names: None,
            state: None,
            exit_code: None,
            image: None,
            labels: None,
            ports: None,
            created_at: None,
        };
        assert!(list_entry_to_container_info(&entry).is_none());
    }

    #[test]
    fn parse_inspect_ports_parses_correctly() {
        use crate::sdk::types::{InspectNetworkSettings, InspectPortBinding};
        let mut ports_map = HashMap::new();
        ports_map.insert(
            "80/tcp".to_string(),
            Some(vec![InspectPortBinding {
                host_ip: Some("0.0.0.0".to_string()),
                host_port: Some("8080".to_string()),
            }]),
        );
        let settings = InspectNetworkSettings {
            ports: Some(ports_map),
        };
        let bindings = parse_inspect_ports(Some(&settings));
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].container_port, 80);
        assert_eq!(bindings[0].host_port, Some(8080));
        assert_eq!(bindings[0].protocol, "tcp");
    }
}
