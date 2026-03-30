//! Typed structs for JSON output from the `podman` CLI.
//!
//! All optional fields use `#[serde(default)]` so missing keys are silently
//! skipped rather than causing parse failures.

use std::collections::HashMap;

use serde::Deserialize;

// ---------------------------------------------------------------------------
// podman ps --all --format json
// ---------------------------------------------------------------------------

/// Entry returned by `podman ps --all --format json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerListEntry {
    #[serde(default, rename = "Id")]
    pub id: Option<String>,
    #[serde(default)]
    pub names: Option<Vec<String>>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i64>,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub labels: Option<HashMap<String, String>>,
    #[serde(default)]
    pub ports: Option<Vec<ListPortEntry>>,
    #[serde(default)]
    pub created_at: Option<String>,
}

/// A port mapping in `podman ps` output.
#[derive(Debug, Deserialize)]
pub struct ListPortEntry {
    pub host_ip: Option<String>,
    pub container_port: Option<u16>,
    pub host_port: Option<u16>,
    pub protocol: Option<String>,
}

// ---------------------------------------------------------------------------
// podman inspect <id> --format json
// ---------------------------------------------------------------------------

/// Entry returned by `podman inspect <id>` (returns an array of one).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ContainerInspect {
    #[serde(default, rename = "Id")]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub state: Option<InspectState>,
    #[serde(default)]
    pub config: Option<InspectConfig>,
    #[serde(default)]
    pub mounts: Option<Vec<InspectMount>>,
    #[serde(default)]
    pub network_settings: Option<InspectNetworkSettings>,
    #[serde(default)]
    pub image_name: Option<String>,
}

/// Container state from `podman inspect`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct InspectState {
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub exit_code: Option<i64>,
}

/// Container config from `podman inspect`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct InspectConfig {
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub env: Option<Vec<String>>,
    #[serde(default)]
    pub labels: Option<HashMap<String, String>>,
    #[serde(default)]
    pub image: Option<String>,
}

/// A mount entry from `podman inspect`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct InspectMount {
    #[serde(default, rename = "Type")]
    pub mount_type: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub destination: Option<String>,
}

/// Network settings from `podman inspect`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct InspectNetworkSettings {
    /// Port bindings: key is `"<port>/<proto>"`, value is host bindings.
    #[serde(default)]
    pub ports: Option<HashMap<String, Option<Vec<InspectPortBinding>>>>,
}

/// A host port binding from `podman inspect`.
#[derive(Debug, Deserialize)]
pub struct InspectPortBinding {
    #[serde(rename = "HostIp", default)]
    pub host_ip: Option<String>,
    #[serde(rename = "HostPort", default)]
    pub host_port: Option<String>,
}

// ---------------------------------------------------------------------------
// podman image inspect <image> --format json
// ---------------------------------------------------------------------------

/// Entry returned by `podman image inspect <image>`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ImageInspect {
    #[serde(default)]
    pub config: Option<ImageConfig>,
}

/// Image config from `podman image inspect`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ImageConfig {
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub env: Option<Vec<String>>,
    #[serde(default)]
    pub labels: Option<HashMap<String, String>>,
}

// ---------------------------------------------------------------------------
// podman version --format json
// ---------------------------------------------------------------------------

/// Output of `podman version --format json`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct VersionOutput {
    #[serde(default)]
    pub client: Option<VersionComponent>,
    #[serde(default)]
    pub server: Option<VersionComponent>,
}

/// A version component (Client or Server).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct VersionComponent {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(rename = "APIVersion", default)]
    pub api_version: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserialize_container_list_entry() {
        let json = r#"[{
            "Id": "abc123",
            "Names": ["container-name"],
            "State": "running",
            "ExitCode": 0,
            "Image": "ubuntu:latest",
            "Labels": {"dev.cella.tool": "cella"},
            "Ports": [{"host_ip": "", "container_port": 80, "host_port": 8080, "protocol": "tcp"}],
            "CreatedAt": "2024-01-01T00:00:00Z"
        }]"#;
        let entries: Vec<ContainerListEntry> = serde_json::from_str(json).unwrap();
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.id.as_deref(), Some("abc123"));
        assert_eq!(e.state.as_deref(), Some("running"));
        let ports = e.ports.as_ref().unwrap();
        assert_eq!(ports[0].container_port, Some(80));
        assert_eq!(ports[0].host_port, Some(8080));
    }

    #[test]
    fn deserialize_container_inspect() {
        let json = r#"[{
            "Id": "abc123",
            "Name": "container-name",
            "State": {"Status": "running", "ExitCode": 0},
            "Config": {
                "User": "1000",
                "Env": ["PATH=/usr/bin"],
                "Labels": {"dev.cella.tool": "cella"},
                "Image": "ubuntu:latest"
            },
            "Mounts": [{"Type": "bind", "Source": "/host", "Destination": "/container"}],
            "NetworkSettings": {
                "Ports": {"80/tcp": [{"HostIp": "0.0.0.0", "HostPort": "8080"}]}
            },
            "ImageName": "ubuntu:latest"
        }]"#;
        let entries: Vec<ContainerInspect> = serde_json::from_str(json).unwrap();
        let e = &entries[0];
        assert_eq!(e.id.as_deref(), Some("abc123"));
        let state = e.state.as_ref().unwrap();
        assert_eq!(state.status.as_deref(), Some("running"));
        let config = e.config.as_ref().unwrap();
        assert_eq!(config.user.as_deref(), Some("1000"));
    }

    #[test]
    fn deserialize_image_inspect() {
        let json = r#"[{
            "Config": {
                "User": "1000",
                "Env": ["PATH=/usr/bin"],
                "Labels": {"dev.cella.metadata": "{}"}
            }
        }]"#;
        let entries: Vec<ImageInspect> = serde_json::from_str(json).unwrap();
        let e = &entries[0];
        let config = e.config.as_ref().unwrap();
        assert_eq!(config.user.as_deref(), Some("1000"));
    }

    #[test]
    fn deserialize_version_output() {
        let json = r#"{"Client": {"Version": "5.3.2", "APIVersion": "5.3.2"}, "Server": {"Version": "5.3.2", "APIVersion": "5.3.2"}}"#;
        let v: VersionOutput = serde_json::from_str(json).unwrap();
        assert_eq!(
            v.client.as_ref().unwrap().version.as_deref(),
            Some("5.3.2")
        );
    }

    #[test]
    fn deserialize_minimal_list_entry() {
        let json = r"[{}]";
        let entries: Vec<ContainerListEntry> = serde_json::from_str(json).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].id.is_none());
    }
}
