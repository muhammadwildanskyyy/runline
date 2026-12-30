pub mod cicd;
pub mod config;
pub mod database;
pub mod decoder;
pub mod docker;
pub mod error;
pub mod git;
pub mod ipc;
pub mod llm;
pub mod os_macos;

pub use cicd::{
    map_github_run_state, CachedSecretStore, GitHubActionsAdapter, KeyringSecretStore,
    GITHUB_KEYCHAIN_ACCOUNT, GITHUB_KEYCHAIN_SERVICE,
};
pub use config::FsConfigLoader;
pub use database::TcpWireDbProbeAdapter;
pub use decoder::PureClipboardDecoder;
pub use docker::{resolve_docker_socket_candidates, BollardDockerAdapter};
pub use error::AdapterError;
pub use git::{inspect_repo, Git2ScannerAdapter};
pub use ipc::{current_uid, default_socket_path, send_ipc_message, UnixSocketIpcServer};
pub use llm::HttpLocalLlmAdapter;
pub use os_macos::{
    escape_applescript_string, generate_launch_agent_plist, AppleScriptTerminalLauncher,
    MacOsLaunchAgentAdapter, MacOsPortScannerAdapter, MacOsTelemetryAdapter,
};

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use base64::Engine;
    use runline_domain::config::PortsConfig;
    use runline_domain::entities::{CiRunState, DecodedKind, IpcMessage, TunnelKind};
    use runline_domain::ports::{ClipboardDecoderPort, ConfigPort, LaunchAgentPort};
    use runline_domain::{AppConfig, DomainError, DomainResult};
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;

    use super::config::expand_tilde;
    use super::docker::resolve_docker_socket_candidates;
    use super::os_macos::{
        parse_lsof_cwd_output, parse_lsof_listen_output, parse_ps_tunnels_output,
    };
    use super::*;

    #[test]
    fn missing_config_file_returns_built_in_defaults() {
        let missing = std::env::temp_dir().join("runline-phase0-nonexistent-config.toml");
        let _ = std::fs::remove_file(&missing);

        let loader = FsConfigLoader::with_path(missing);
        let cfg = loader.load_config();
        assert_eq!(cfg, Ok(AppConfig::default()));
    }

    #[test]
    fn existing_config_file_parses_custom_values_and_presets() -> DomainResult<()> {
        let path =
            std::env::temp_dir().join(format!("runline-phase0-test-{}.toml", std::process::id()));
        let body = r#"
[general]
terminal = "warp"
command_timer_threshold_secs = 15

[presets]
api = ["postgres", "redis"]
"#;
        let write_res = std::fs::write(&path, body);
        assert!(write_res.is_ok());

        let loader = FsConfigLoader::with_path(path.clone());
        let loaded = loader.load_config();
        let _ = std::fs::remove_file(&path);

        let cfg = loaded?;
        assert_eq!(cfg.general.terminal, "warp");
        assert_eq!(cfg.general.command_timer_threshold_secs, 15);
        assert_eq!(
            cfg.presets.get("api"),
            Some(&vec!["postgres".to_string(), "redis".to_string()])
        );
        Ok(())
    }

    #[test]
    fn malformed_toml_returns_config_error() {
        let path =
            std::env::temp_dir().join(format!("runline-phase0-bad-{}.toml", std::process::id()));
        let write_res = std::fs::write(&path, "not valid toml = = =");
        assert!(write_res.is_ok());

        let loader = FsConfigLoader::with_path(path.clone());
        let loaded = loader.load_config();
        let _ = std::fs::remove_file(&path);

        assert!(matches!(loaded, Err(DomainError::Config(_))));
    }

    #[test]
    fn expand_tilde_resolves_home_prefix() {
        let home = Path::new("/Users/tester");
        assert_eq!(
            expand_tilde("~/projects", Some(home)),
            PathBuf::from("/Users/tester/projects")
        );
        assert_eq!(
            expand_tilde("~", Some(home)),
            PathBuf::from("/Users/tester")
        );
        assert_eq!(
            expand_tilde("/var/run/docker.sock", Some(home)),
            PathBuf::from("/var/run/docker.sock")
        );
    }

    #[test]
    fn docker_socket_candidates_follow_priority_order() {
        let home = Path::new("/Users/dev");
        let list =
            resolve_docker_socket_candidates(Some("unix:///tmp/custom-docker.sock"), Some(home));
        assert_eq!(
            list,
            vec![
                "/tmp/custom-docker.sock",
                "/Users/dev/.docker/run/docker.sock",
                "/var/run/docker.sock",
                "/Users/dev/.orbstack/run/docker.sock",
                "/Users/dev/.colima/default/docker.sock",
                "/Users/dev/.config/colima/default/docker.sock",
                "/Users/dev/.rd/docker.sock",
            ]
        );
    }

    #[test]
    fn docker_stats_extraction_computes_cpu_ram_net_blkio_and_pids(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let raw_json = r#"{
            "cpu_stats": {
                "cpu_usage": { "total_usage": 300000000 },
                "system_cpu_usage": 2000000000,
                "online_cpus": 2
            },
            "precpu_stats": {
                "cpu_usage": { "total_usage": 100000000 },
                "system_cpu_usage": 1000000000
            },
            "memory_stats": {
                "usage": 52428800,
                "limit": 1073741824,
                "stats": { "inactive_file": 10485760 }
            },
            "networks": {
                "eth0": { "rx_bytes": 1500, "tx_bytes": 2500 }
            },
            "blkio_stats": {
                "io_service_bytes_recursive": [
                    { "op": "read", "value": 4096 },
                    { "op": "write", "value": 8192 }
                ]
            },
            "pids_stats": { "current": 14 }
        }"#;
        let parsed: bollard::models::ContainerStatsResponse = serde_json::from_str(raw_json)?;
        let computed = super::docker::compute_container_stats(&parsed);
        assert!((computed.cpu_percent - 40.0).abs() < 0.01);
        assert_eq!(computed.memory_bytes, 41_943_040);
        assert_eq!(computed.memory_limit_bytes, 1_073_741_824);
        assert_eq!(computed.net_rx_bytes, 1500);
        assert_eq!(computed.net_tx_bytes, 2500);
        assert_eq!(computed.block_read_bytes, 4096);
        assert_eq!(computed.block_write_bytes, 8192);
        assert_eq!(computed.pids, 14);
        Ok(())
    }

    #[test]
    fn docker_context_socket_resolves_active_context_meta() -> Result<(), Box<dyn std::error::Error>>
    {
        let root = std::env::temp_dir().join(format!("runline-docker-ctx-{}", std::process::id()));
        let meta_dir = root.join(".docker/contexts/meta/abc123");
        std::fs::create_dir_all(&meta_dir)?;
        std::fs::write(
            root.join(".docker/config.json"),
            r#"{"currentContext":"orbstack"}"#,
        )?;
        std::fs::write(
            meta_dir.join("meta.json"),
            r#"{"Name":"orbstack","Endpoints":{"docker":{"Host":"unix:///Users/test/.orbstack/run/docker.sock"}}}"#,
        )?;

        let resolved = super::docker::resolve_docker_context_socket(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            resolved.as_deref(),
            Some("/Users/test/.orbstack/run/docker.sock")
        );
        Ok(())
    }

    #[test]
    fn lsof_listen_and_cwd_parsers_attribute_ports_and_projects() {
        let lsof_listen = "\
p1234
cnode
n*:3000
n127.0.0.1:80
p5678
cpostgres
n127.0.0.1:5432
";
        let entries = parse_lsof_listen_output(lsof_listen, &PortsConfig::default());
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].port, 3000);
        assert_eq!(entries[0].pid, 1234);
        assert_eq!(entries[0].process_name, "node");
        assert_eq!(entries[1].port, 5432);
        assert_eq!(entries[1].pid, 5678);

        let lsof_cwd = "\
p1234
n/Users/dev/projects/my-api
p5678
n/opt/homebrew/var/postgresql
";
        let cwds = parse_lsof_cwd_output(lsof_cwd);
        assert_eq!(cwds.get(&1234).map(String::as_str), Some("my-api"));
        assert_eq!(cwds.get(&5678).map(String::as_str), Some("postgresql"));
    }

    #[test]
    fn tunnel_parser_detects_ssh_kubectl_ngrok_and_cloudflared() {
        let ps = "\
  101 /usr/bin/ssh ssh -N -L 5433:127.0.0.1:5432 bastion
  202 /opt/homebrew/bin/kubectl kubectl port-forward svc/api 8080:80
  303 /usr/local/bin/ngrok ngrok http 3000
  404 /opt/homebrew/bin/cloudflared cloudflared tunnel --url http://localhost:4000
";
        let tunnels = parse_ps_tunnels_output(ps);
        assert_eq!(tunnels.len(), 4);
        assert_eq!(tunnels[0].kind, TunnelKind::SshLocalForward);
        assert_eq!(tunnels[0].local_port, Some(5433));
        assert_eq!(tunnels[1].kind, TunnelKind::KubectlPortForward);
        assert_eq!(tunnels[1].local_port, Some(8080));
        assert_eq!(tunnels[2].kind, TunnelKind::Ngrok);
        assert_eq!(tunnels[2].local_port, Some(3000));
        assert_eq!(tunnels[3].kind, TunnelKind::Cloudflared);
        assert_eq!(tunnels[3].local_port, Some(4000));
    }

    #[test]
    fn decoders_handle_jwt_timestamp_json_url_and_base64() {
        let decoder = PureClipboardDecoder;

        // JWT with exp in the past
        let header = URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
        let payload = URL_SAFE_NO_PAD.encode(r#"{"sub":"42","exp":1700000000}"#);
        let jwt = format!("{header}.{payload}.signature");
        let jwt_clip = decoder.decode_text(&jwt);
        assert_eq!(jwt_clip.as_ref().map(|c| c.kind), Some(DecodedKind::Jwt));
        assert_eq!(
            jwt_clip.as_ref().and_then(|c| c.expires_at_epoch_secs),
            Some(1_700_000_000)
        );

        // Unix timestamp seconds & ms
        let ts_sec = decoder.decode_text("1700000000");
        assert_eq!(
            ts_sec.as_ref().map(|c| c.kind),
            Some(DecodedKind::UnixTimestamp)
        );
        assert!(ts_sec
            .as_ref()
            .is_some_and(|c| c.formatted_output.contains("2023-11-14T22:13:20Z")));

        let ts_ms = decoder.decode_text("1700000000123");
        assert_eq!(
            ts_ms.as_ref().map(|c| c.kind),
            Some(DecodedKind::UnixTimestamp)
        );
        assert!(ts_ms
            .as_ref()
            .is_some_and(|c| c.formatted_output.contains("+123ms")));

        // Minified JSON
        let json_clip = decoder.decode_text(r#"{"a":1,"b":[2,3]}"#);
        assert_eq!(json_clip.as_ref().map(|c| c.kind), Some(DecodedKind::Json));
        assert!(json_clip
            .as_ref()
            .is_some_and(|c| c.formatted_output.contains('\n')));

        // URL-encoded
        let url_clip = decoder.decode_text("hello%20runline%21");
        assert_eq!(
            url_clip.as_ref().map(|c| c.kind),
            Some(DecodedKind::UrlEncoded)
        );
        assert_eq!(
            url_clip.as_ref().map(|c| c.formatted_output.as_str()),
            Some("hello runline!")
        );

        // Base64
        let b64_clip = decoder.decode_text("cnVubGluZS1vaw==");
        assert_eq!(b64_clip.as_ref().map(|c| c.kind), Some(DecodedKind::Base64));
        assert_eq!(
            b64_clip.as_ref().map(|c| c.formatted_output.as_str()),
            Some("runline-ok")
        );
    }

    #[tokio::test]
    async fn unix_ipc_server_enforces_0600_and_delivers_ndjson(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use tokio::io::AsyncWriteExt;
        use tokio::net::UnixStream;

        let sock = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(format!("runline-ipc-test-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&sock);

        let cancel = CancellationToken::new();
        let (tx, mut rx) = mpsc::channel(8);
        let server_sock = sock.clone();
        let server_cancel = cancel.clone();
        let handle = tokio::spawn(async move {
            let _ = UnixSocketIpcServer::bind_and_serve(server_sock, server_cancel, tx).await;
        });

        for _ in 0..30 {
            if sock.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(sock.exists());
        let mode = std::fs::metadata(&sock)?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        // Verify NDJSON protocol framing over connected UnixStream pair.
        let (server_end, mut client_end) = UnixStream::pair()?;
        let pair_cancel = cancel.clone();
        let pair_tx = mpsc::channel(4);
        let pair_handle = tokio::spawn(async move {
            super::ipc::handle_client(server_end, pair_cancel, pair_tx.0).await;
        });
        let mut pair_rx = pair_tx.1;

        let msg = IpcMessage::CustomPing {
            message: "Build OK".to_string(),
            level: "ok".to_string(),
        };
        let line = format!("{}\n", serde_json::to_string(&msg)?);
        client_end.write_all(line.as_bytes()).await?;
        client_end.flush().await?;

        let received =
            tokio::time::timeout(std::time::Duration::from_secs(2), pair_rx.recv()).await?;
        assert_eq!(received, Some(msg));
        let _ = rx.try_recv();

        cancel.cancel();
        let _ = handle.await;
        let _ = pair_handle.await;
        Ok(())
    }

    #[test]
    fn launch_agent_install_and_remove_works_in_temp_dir() -> DomainResult<()> {
        let dir = std::env::temp_dir().join(format!("runline-plist-{}", std::process::id()));
        let plist = dir.join("com.runline.agent.plist");
        let exe = PathBuf::from("/Applications/Runline.app/Contents/MacOS/RunlineApp");

        let adapter = MacOsLaunchAgentAdapter::with_paths(plist.clone(), exe);
        assert!(!adapter.is_enabled());
        adapter.set_enabled(true)?;
        assert!(adapter.is_enabled());
        let contents =
            std::fs::read_to_string(&plist).map_err(|e| DomainError::Telemetry(e.to_string()))?;
        assert!(contents.contains("com.runline.agent"));
        adapter.set_enabled(false)?;
        assert!(!adapter.is_enabled());
        let _ = std::fs::remove_dir_all(&dir);
        Ok(())
    }

    #[test]
    fn github_run_state_maps_correctly() {
        assert_eq!(
            map_github_run_state(Some("in_progress"), None),
            CiRunState::Running
        );
        assert_eq!(
            map_github_run_state(Some("completed"), Some("success")),
            CiRunState::Success
        );
        assert_eq!(
            map_github_run_state(Some("completed"), Some("failure")),
            CiRunState::Failure
        );
        assert_eq!(
            crate::cicd::map_github_deployment_state(Some("pending")),
            CiRunState::Running
        );
        assert_eq!(
            crate::cicd::map_github_deployment_state(Some("success")),
            CiRunState::Success
        );
        assert_eq!(
            crate::cicd::map_github_deployment_state(Some("error")),
            CiRunState::Failure
        );
    }

    #[test]
    fn docker_desktop_settings_parse_and_merge_preserve_unrelated_keys() -> DomainResult<()> {
        use crate::docker::settings::{
            merge_docker_desktop_settings_json, parse_docker_desktop_settings_json,
        };
        use runline_domain::entities::{DockerDaemonSettings, DockerResourceUpdate};

        let store_raw = r#"{
            "CpuCount": 4,
            "MemoryMiB": 4096,
            "SwapMiB": 1024,
            "DiskSizeMiB": 65536,
            "DataFolder": "/Users/test/DockerData",
            "UseResourceSaver": true,
            "ResourceSaverTimeoutSeconds": 300,
            "Theme": "dark"
        }"#;
        let parsed = parse_docker_desktop_settings_json(store_raw, 2, 2048)
            .ok_or_else(|| DomainError::Docker("expected settings parse".into()))?;
        assert_eq!(parsed.cpus, 4);
        assert_eq!(parsed.memory_mb, 4096);
        assert_eq!(parsed.swap_mb, 1024);
        assert_eq!(parsed.disk_size_mb, 65536);
        assert_eq!(parsed.data_folder, "/Users/test/DockerData");
        assert!(parsed.use_resource_saver);
        assert_eq!(parsed.resource_saver_timeout_minutes, 5);

        let update = DockerResourceUpdate {
            cpus: 6,
            memory_mb: 6144,
            swap_mb: 2048,
            disk_size_mb: 81920,
            colima_home: String::new(),
            data_folder: "/Volumes/ssd mini/Docker".to_string(),
            move_disk_image: true,
            use_resource_saver: false,
            resource_saver_timeout_minutes: 15,
            daemon: DockerDaemonSettings::default(),
            update_vm_settings: true,
            update_daemon_settings: false,
            restart_after_save: false,
        };
        let merged = merge_docker_desktop_settings_json(store_raw, &update)?;
        assert!(merged.contains("\"Theme\": \"dark\""));
        assert!(merged.contains("\"CpuCount\": 6"));
        assert!(merged.contains("\"MemoryMiB\": 6144"));
        assert!(merged.contains("\"DataFolder\": \"/Volumes/ssd mini/Docker\""));
        assert!(merged.contains("\"UseResourceSaver\": false"));
        assert!(merged.contains("\"ResourceSaverTimeoutSeconds\": 900"));

        assert_eq!(
            crate::docker::settings::parse_disk_arg_to_data_folder(
                "/Applications/Docker.app/Contents/MacOS/com.docker.virtualization --boot foo --disk /Volumes/ssd mini/Docker/DockerDesktop/Docker.raw --networkType gvisor"
            ).as_deref(),
            Some("/Volumes/ssd mini/Docker")
        );

        let camel_raw = r#"{"cpus": 2, "memoryMiB": 2048}"#;
        let camel_parsed = parse_docker_desktop_settings_json(camel_raw, 4, 4096)
            .ok_or_else(|| DomainError::Docker("expected camel parse".into()))?;
        assert_eq!(camel_parsed.cpus, 2);
        assert_eq!(camel_parsed.memory_mb, 2048);
        Ok(())
    }

    #[test]
    fn daemon_json_parse_and_merge_preserves_existing_keys() -> DomainResult<()> {
        use crate::docker::settings::{merge_daemon_json, parse_daemon_json};
        use runline_domain::entities::DockerDaemonSettings;

        let raw = r#"{
            "builder": {
                "gc": {
                    "defaultKeepStorage": "20GB",
                    "enabled": true
                }
            },
            "experimental": false,
            "registry-mirrors": ["https://mirror.example.com"]
        }"#;
        let parsed = parse_daemon_json(raw);
        assert!(!parsed.experimental);
        assert!(parsed.builder_gc_enabled);
        assert_eq!(parsed.builder_gc_keep_storage, "20GB");

        let updated = DockerDaemonSettings {
            experimental: true,
            builder_gc_enabled: false,
            builder_gc_keep_storage: "40GB".to_string(),
            default_shm_size: "512m".to_string(),
        };
        let merged = merge_daemon_json(raw, &updated)?;
        assert!(merged.contains("https://mirror.example.com"));
        assert!(merged.contains("\"defaultKeepStorage\": \"40GB\""));
        assert!(merged.contains("\"default-shm-size\": \"512m\""));
        assert!(merged.contains("\"experimental\": true"));
        Ok(())
    }

    #[test]
    fn colima_yaml_parse_and_merge_preserve_comments_and_reject_disk_shrink() -> DomainResult<()> {
        use crate::docker::colima::{merge_colima_yaml, parse_colima_yaml};
        use runline_domain::entities::{DockerDaemonSettings, DockerResourceUpdate};

        let sample = r#"# Number of CPUs
cpu: 2

# Size of disk in GiB
disk: 100

# Size of memory in GiB
memory: 2

# Docker daemon config
docker: {}

vmType: vz
rosetta: false
"#;
        let (vm, daemon) = parse_colima_yaml(sample, 4, 4096);
        assert_eq!(vm.cpus, 2);
        assert_eq!(vm.memory_mb, 2048);
        assert_eq!(vm.disk_size_mb, 100 * 1024);
        assert!(!daemon.experimental);

        let valid_update = DockerResourceUpdate {
            cpus: 4,
            memory_mb: 4096,
            swap_mb: 0,
            disk_size_mb: 120 * 1024,
            colima_home: String::new(),
            data_folder: String::new(),
            move_disk_image: false,
            use_resource_saver: false,
            resource_saver_timeout_minutes: 0,
            daemon: DockerDaemonSettings {
                experimental: true,
                builder_gc_enabled: true,
                builder_gc_keep_storage: "40GB".to_string(),
                default_shm_size: "256m".to_string(),
            },
            update_vm_settings: true,
            update_daemon_settings: true,
            restart_after_save: false,
        };
        let merged = merge_colima_yaml(sample, &valid_update)?;
        assert!(merged.contains("# Number of CPUs\ncpu: 4"));
        assert!(merged.contains("disk: 120"));
        assert!(merged.contains("memory: 4"));
        assert!(merged.contains("vmType: vz"));
        assert!(merged.contains("experimental: true"));
        assert!(merged.contains("defaultKeepStorage: \"40GB\""));

        let (reparsed_vm, reparsed_daemon) = parse_colima_yaml(&merged, 1, 1024);
        assert_eq!(reparsed_vm.cpus, 4);
        assert_eq!(reparsed_vm.memory_mb, 4096);
        assert_eq!(reparsed_vm.disk_size_mb, 120 * 1024);
        assert!(reparsed_daemon.experimental);
        assert_eq!(reparsed_daemon.builder_gc_keep_storage, "40GB");
        assert_eq!(reparsed_daemon.default_shm_size, "256m");

        // Shrinking Colima disk must return an explicit validation error.
        let shrink_update = DockerResourceUpdate {
            disk_size_mb: 50 * 1024,
            ..valid_update.clone()
        };
        assert!(merge_colima_yaml(sample, &shrink_update).is_err());

        // Fresh empty colima.yaml allows initializing any valid disk size (e.g. 40 GB).
        let fresh_update = DockerResourceUpdate {
            disk_size_mb: 40 * 1024,
            ..valid_update
        };
        let fresh = merge_colima_yaml("", &fresh_update)?;
        assert!(fresh.contains("disk: 40"));
        Ok(())
    }

    #[test]
    fn colima_home_detection_persistence_and_relocation_work() -> DomainResult<()> {
        use crate::docker::colima::{
            infer_colima_home_from_socket_path, load_saved_colima_home,
            parse_colima_home_from_limactl_cmd, relocate_colima_home, save_colima_home_preference,
        };

        assert_eq!(
            infer_colima_home_from_socket_path(
                "/Volumes/ssd_mini/colima_home/default/docker.sock",
                "default"
            ),
            Some(PathBuf::from("/Volumes/ssd_mini/colima_home"))
        );
        assert_eq!(
            infer_colima_home_from_socket_path(
                "/Volumes/ssd_mini/colima_home/work/docker.sock",
                "work"
            ),
            Some(PathBuf::from("/Volumes/ssd_mini/colima_home"))
        );
        assert_eq!(
            parse_colima_home_from_limactl_cmd(
                "/opt/homebrew/bin/limactl hostagent --pidfile /Volumes/ssd mini/colima_home/_lima/colima/ha.pid --socket /Volumes/ssd mini/colima_home/_lima/colima/ha.sock colima"
            ),
            Some(PathBuf::from("/Volumes/ssd mini/colima_home"))
        );

        let root = std::env::temp_dir().join(format!("runline-colima-home-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let fake_home = root.join("home");
        let old_colima = root.join("old_colima");
        let new_colima = root.join("new_colima");
        std::fs::create_dir_all(old_colima.join("default"))
            .map_err(|e| DomainError::Docker(e.to_string()))?;
        std::fs::create_dir_all(old_colima.join("_lima").join("_disks").join("colima"))
            .map_err(|e| DomainError::Docker(e.to_string()))?;
        std::fs::write(old_colima.join("default").join("colima.yaml"), "cpu: 4\n")
            .map_err(|e| DomainError::Docker(e.to_string()))?;
        std::fs::write(
            old_colima
                .join("_lima")
                .join("_disks")
                .join("colima")
                .join("datadisk"),
            b"DATA",
        )
        .map_err(|e| DomainError::Docker(e.to_string()))?;
        // Ephemeral runtime file should be skipped during relocation.
        std::fs::write(
            old_colima
                .join("_lima")
                .join("_disks")
                .join("colima")
                .join("in_use_by"),
            b"stale",
        )
        .map_err(|e| DomainError::Docker(e.to_string()))?;

        // Overlapping destination must be rejected.
        assert!(relocate_colima_home(&old_colima, &old_colima.join("nested")).is_err());

        relocate_colima_home(&old_colima, &new_colima)?;
        assert!(new_colima.join("default").join("colima.yaml").exists());
        assert!(new_colima
            .join("_lima")
            .join("_disks")
            .join("colima")
            .join("datadisk")
            .exists());
        assert!(!new_colima
            .join("_lima")
            .join("_disks")
            .join("colima")
            .join("in_use_by")
            .exists());

        save_colima_home_preference(&fake_home, &new_colima)?;
        assert_eq!(load_saved_colima_home(&fake_home), Some(new_colima));

        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn sparse_copy_preserves_size_and_non_zero_extents() -> DomainResult<()> {
        use std::io::{Read, Seek, SeekFrom, Write};

        let root = std::env::temp_dir().join(format!("runline-sparse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).map_err(|e| DomainError::Docker(e.to_string()))?;

        let src = root.join("src.raw");
        let dst = root.join("dst.raw");
        let total_len: u64 = 16 * 1024 * 1024;

        {
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&src)
                .map_err(|e| DomainError::Docker(e.to_string()))?;
            f.set_len(total_len)
                .map_err(|e| DomainError::Docker(e.to_string()))?;
            f.write_all(b"HEADER-EXTENT")
                .map_err(|e| DomainError::Docker(e.to_string()))?;
            f.seek(SeekFrom::Start(8 * 1024 * 1024 + 37))
                .map_err(|e| DomainError::Docker(e.to_string()))?;
            f.write_all(b"MIDDLE-EXTENT")
                .map_err(|e| DomainError::Docker(e.to_string()))?;
            f.seek(SeekFrom::Start(total_len - 11))
                .map_err(|e| DomainError::Docker(e.to_string()))?;
            f.write_all(b"TAIL-EXTENT")
                .map_err(|e| DomainError::Docker(e.to_string()))?;
        }

        // Directly test SEEK_DATA/SEEK_HOLE sparse copy path (used for cross-volume moves),
        // then test full move_sparse_file_safely.
        crate::docker::settings::copy_sparse_file_fast(&src, &dst, total_len)?;
        assert_eq!(
            std::fs::metadata(&dst)
                .map_err(|e| DomainError::Docker(e.to_string()))?
                .len(),
            total_len
        );

        let mut verify =
            std::fs::File::open(&dst).map_err(|e| DomainError::Docker(e.to_string()))?;
        let mut head = [0u8; 13];
        verify
            .read_exact(&mut head)
            .map_err(|e| DomainError::Docker(e.to_string()))?;
        assert_eq!(&head, b"HEADER-EXTENT");

        verify
            .seek(SeekFrom::Start(8 * 1024 * 1024 + 37))
            .map_err(|e| DomainError::Docker(e.to_string()))?;
        let mut mid = [0u8; 13];
        verify
            .read_exact(&mut mid)
            .map_err(|e| DomainError::Docker(e.to_string()))?;
        assert_eq!(&mid, b"MIDDLE-EXTENT");

        verify
            .seek(SeekFrom::Start(total_len - 11))
            .map_err(|e| DomainError::Docker(e.to_string()))?;
        let mut tail = [0u8; 11];
        verify
            .read_exact(&mut tail)
            .map_err(|e| DomainError::Docker(e.to_string()))?;
        assert_eq!(&tail, b"TAIL-EXTENT");

        let moved = root.join("moved.raw");
        crate::docker::settings::move_sparse_file_safely(&src, &moved)?;
        assert!(!src.exists());
        assert!(moved.exists());

        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }

    #[test]
    fn lms_ps_json_parses_when_both_identifier_and_model_key_exist() {
        let raw = br#"[{"type":"llm","modelKey":"qwen/qwen3-4b-thinking-2507","sizeBytes":2279153047,"identifier":"qwen/qwen3-4b-thinking-2507","status":"idle"}]"#;
        let models = crate::llm::parse_lms_ps_json(raw);
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].name, "qwen/qwen3-4b-thinking-2507");
        assert_eq!(models[0].size_vram_bytes, Some(2279153047));
    }

    #[tokio::test]
    async fn kill_process_rejects_self_pid_and_protected_pids() {
        use runline_domain::entities::KillSignal;
        use runline_domain::ports::PortScannerPort;

        let scanner = MacOsPortScannerAdapter;
        assert!(scanner
            .kill_process(std::process::id(), KillSignal::Terminate)
            .await
            .is_err());
        assert!(scanner
            .kill_process(1, KillSignal::Terminate)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn llm_unload_rejects_leading_hyphen_model_name() {
        use runline_domain::config::LlmConfig;
        use runline_domain::entities::LlmProvider;
        use runline_domain::ports::LlmPort;

        let llm = HttpLocalLlmAdapter::default();
        let cfg = LlmConfig::default();
        assert!(llm
            .unload_model(&cfg, LlmProvider::LmStudio, "--help")
            .await
            .is_err());
        assert!(llm
            .unload_model(&cfg, LlmProvider::Ollama, "  ")
            .await
            .is_err());
    }

    #[tokio::test]
    async fn ipc_server_rejects_oversized_line_without_oom(
    ) -> Result<(), Box<dyn std::error::Error>> {
        use tokio::io::AsyncWriteExt;
        use tokio::net::UnixStream;

        let (server_end, mut client_end) = UnixStream::pair()?;
        let cancel = CancellationToken::new();
        let (tx, mut rx) = mpsc::channel(4);
        let handle = tokio::spawn(async move {
            super::ipc::handle_client(server_end, cancel, tx).await;
        });

        let oversized = vec![b'a'; super::ipc::MAX_IPC_LINE_BYTES + 1024];
        let _ = client_end.write_all(&oversized).await;
        let _ = client_end.write_all(b"\n").await;
        let _ = client_end.flush().await;

        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), handle).await?;
        assert!(rx.try_recv().is_err());
        Ok(())
    }

    #[test]
    fn colima_yaml_merge_rejects_injection_and_accepts_valid_sizes() {
        use runline_domain::entities::{DockerDaemonSettings, DockerResourceUpdate};

        let valid = DockerResourceUpdate {
            cpus: 4,
            memory_mb: 8192,
            swap_mb: 1024,
            disk_size_mb: 65536,
            colima_home: String::new(),
            data_folder: String::new(),
            move_disk_image: false,
            use_resource_saver: true,
            resource_saver_timeout_minutes: 5,
            daemon: DockerDaemonSettings {
                experimental: true,
                builder_gc_enabled: true,
                builder_gc_keep_storage: "20GB".to_string(),
                default_shm_size: "1.5GiB".to_string(),
            },
            update_vm_settings: false,
            update_daemon_settings: true,
            restart_after_save: false,
        };
        let merged = crate::docker::colima::merge_colima_yaml("cpu: 4\n", &valid);
        assert!(merged.is_ok());

        for bad_val in [
            "20GB\"\n  evil: true\n  #\"",
            "64m\\nfoo",
            "64mb; rm -rf /",
            "not-a-size",
        ] {
            let mut bad = valid.clone();
            bad.daemon.builder_gc_keep_storage = bad_val.to_string();
            assert!(
                crate::docker::colima::merge_colima_yaml("cpu: 4\n", &bad).is_err(),
                "expected rejection for {bad_val}"
            );

            let mut bad_shm = valid.clone();
            bad_shm.daemon.default_shm_size = bad_val.to_string();
            assert!(
                crate::docker::colima::merge_colima_yaml("cpu: 4\n", &bad_shm).is_err(),
                "expected rejection for shm {bad_val}"
            );
        }
    }

    #[test]
    fn copy_sparse_file_fast_refuses_existing_destination() -> DomainResult<()> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "runline-sparse-excl-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).map_err(|e| DomainError::Docker(e.to_string()))?;

        let src = root.join("src.raw");
        let dst = root.join("existing.raw");
        std::fs::write(&src, b"abc").map_err(|e| DomainError::Docker(e.to_string()))?;
        std::fs::write(&dst, b"do-not-clobber").map_err(|e| DomainError::Docker(e.to_string()))?;

        let err = crate::docker::settings::copy_sparse_file_fast(&src, &dst, 3);
        assert!(err.is_err());
        assert_eq!(
            std::fs::read(&dst).map_err(|e| DomainError::Docker(e.to_string()))?,
            b"do-not-clobber"
        );

        let _ = std::fs::remove_dir_all(&root);
        Ok(())
    }
}
