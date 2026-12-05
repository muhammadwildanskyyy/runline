pub mod config;
pub mod entities;
pub mod error;
pub mod ports;

pub use config::{validate_github_repo_slug, AppConfig};
pub use entities::{
    evaluate_idle_battery_containers, group_containers_by_compose, redact_sensitive_command,
    sanitize_database_uri, AlertEvent, AlertKind, AppSnapshot, ExitClassification, StatusLevel,
};
pub use error::{DomainError, DomainResult};

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::entities::{Container, ContainerHealth, ContainerState, ContainerStats};

    fn make_container(id: &str, name: &str, compose_project: Option<&str>, cpu: f64) -> Container {
        Container {
            id: id.to_string(),
            short_id: id.chars().take(12).collect(),
            name: name.to_string(),
            image: "alpine:latest".to_string(),
            state: ContainerState::Running,
            health: ContainerHealth::Healthy,
            compose_project: compose_project.map(str::to_string),
            ports: Vec::new(),
            stats: Some(ContainerStats {
                cpu_percent: cpu,
                memory_bytes: 1024,
                memory_limit_bytes: 4096,
                net_rx_bytes: 0,
                net_tx_bytes: 0,
                block_read_bytes: 0,
                block_write_bytes: 0,
                pids: 1,
            }),
        }
    }

    #[test]
    fn app_config_defaults_match_architecture_spec() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.general.terminal, "iterm2");
        assert_eq!(cfg.general.global_hotkey, "Cmd+Shift+D");
        assert_eq!(cfg.general.command_timer_threshold_secs, 10);
        assert_eq!(cfg.general.idle_container_battery_hours, 2);

        assert_eq!(cfg.ports.ranges, vec![[3000, 9000]]);
        assert_eq!(cfg.ports.include, vec![5432, 6379, 27017]);
        assert!(cfg.ports.exclude.is_empty());

        assert!(cfg.databases.postgres.enabled);
        assert_eq!(cfg.databases.postgres.port, 5432);
        assert!(cfg.databases.redis.enabled);
        assert_eq!(cfg.databases.redis.port, 6379);
        assert!(cfg.databases.mongodb.enabled);
        assert_eq!(cfg.databases.mongodb.port, 27017);

        assert_eq!(cfg.llm.ollama_url, "http://127.0.0.1:11434");
        assert_eq!(cfg.llm.lm_studio_url, "http://127.0.0.1:1234");
        assert_eq!(cfg.git.scan_dirs, vec!["~/projects".to_string()]);
        assert!(!cfg.cicd.github.enabled);
        assert!(cfg.cicd.github.repos.is_empty());
        assert!(cfg.presets.is_empty());
    }

    #[test]
    fn partial_toml_override_keeps_built_in_defaults() -> DomainResult<()> {
        let raw = r#"
[general]
command_timer_threshold_secs = 25

[presets]
backend-stack = ["postgres-dev", "redis-dev"]
"#;
        let cfg = AppConfig::from_toml_str(raw)?;
        assert_eq!(cfg.general.terminal, "iterm2");
        assert_eq!(cfg.general.command_timer_threshold_secs, 25);
        assert_eq!(
            cfg.presets.get("backend-stack"),
            Some(&vec!["postgres-dev".to_string(), "redis-dev".to_string()])
        );
        assert_eq!(cfg.ports.ranges, vec![[3000, 9000]]);
        Ok(())
    }

    #[test]
    fn invalid_port_range_is_rejected() {
        let raw = r#"
[ports]
ranges = [[9000, 3000]]
"#;
        let err = AppConfig::from_toml_str(raw);
        assert!(matches!(err, Err(DomainError::Config(_))));
    }

    #[test]
    fn ports_filter_respects_exclude_include_and_ranges() {
        let ports = config::PortsConfig {
            exclude: vec![3001, 5432],
            ..Default::default()
        };

        assert!(ports.matches_port(3000));
        assert!(!ports.matches_port(3001));
        assert!(!ports.matches_port(5432));
        assert!(ports.matches_port(6379));
        assert!(ports.matches_port(27017));
        assert!(!ports.matches_port(80));
    }

    #[test]
    fn exit_classification_identifies_oom_and_crash() {
        assert_eq!(
            ExitClassification::from_exit_code(0),
            ExitClassification::CleanExit
        );
        assert_eq!(
            ExitClassification::from_exit_code(137),
            ExitClassification::OomKilled
        );
        assert_eq!(
            ExitClassification::from_exit_code(1),
            ExitClassification::Crashed { exit_code: 1 }
        );
    }

    #[test]
    fn compose_grouping_splits_stacks_and_standalone_deterministically() {
        let containers = vec![
            make_container("3", "redis", Some("backend"), 0.2),
            make_container("1", "scratch", None, 0.1),
            make_container("2", "api", Some("backend"), 1.4),
            make_container("4", "worker", Some("alpha"), 0.0),
        ];

        let (stacks, standalone) = group_containers_by_compose(&containers);
        assert_eq!(stacks.len(), 2);
        assert_eq!(stacks[0].project, "alpha");
        assert_eq!(stacks[1].project, "backend");
        assert_eq!(stacks[1].containers[0].name, "api");
        assert_eq!(stacks[1].containers[1].name, "redis");
        assert_eq!(standalone.len(), 1);
        assert_eq!(standalone[0].name, "scratch");
    }

    #[test]
    fn idle_battery_evaluator_flags_only_containers_exceeding_threshold() {
        let containers = vec![
            make_container("c1", "idle-db", None, 0.1),
            make_container("c2", "busy-api", None, 12.5),
            make_container("c3", "fresh-db", None, 0.0),
        ];
        let mut idle_since = BTreeMap::new();
        idle_since.insert("c1".to_string(), 1_000);
        idle_since.insert("c2".to_string(), 1_000);
        idle_since.insert("c3".to_string(), 8_000);

        let flagged = evaluate_idle_battery_containers(&containers, &idle_since, 10_000, 2);
        assert_eq!(flagged, vec![("idle-db".to_string(), 2)]);
    }

    #[test]
    fn database_uri_sanitization_strips_userinfo_and_query_params() {
        assert_eq!(
            sanitize_database_uri(
                "postgresql://admin:s3cr3t@db.local:5432/app?sslmode=require",
                crate::entities::DatabaseKind::Postgres,
                "127.0.0.1",
                5432,
            ),
            "postgresql://db.local:5432/app"
        );
        assert_eq!(
            sanitize_database_uri(
                "redis://:my_redis_pw@127.0.0.1:6379",
                crate::entities::DatabaseKind::Redis,
                "127.0.0.1",
                6379,
            ),
            "redis://127.0.0.1:6379"
        );
        assert_eq!(
            sanitize_database_uri(
                "not a valid uri",
                crate::entities::DatabaseKind::MongoDb,
                "127.0.0.1",
                27017,
            ),
            "mongodb://127.0.0.1:27017"
        );
    }

    #[test]
    fn github_slug_validator_accepts_valid_and_rejects_injection() {
        assert_eq!(
            validate_github_repo_slug("vercel/next.js").as_deref(),
            Ok("vercel/next.js")
        );
        assert!(validate_github_repo_slug("owner/repo?per_page=1").is_err());
        assert!(validate_github_repo_slug("owner/repo#frag").is_err());
        assert!(validate_github_repo_slug("owner/repo/extra").is_err());
        assert!(validate_github_repo_slug("../evil").is_err());
        assert!(validate_github_repo_slug("owner/..").is_err());

        let bad_toml = r#"
[cicd.github]
enabled = true
repos = ["owner/repo?x=1"]
"#;
        assert!(matches!(
            AppConfig::from_toml_str(bad_toml),
            Err(DomainError::Config(_))
        ));
    }

    #[test]
    fn command_redaction_masks_tokens_passwords_and_uri_credentials() {
        assert_eq!(
            redact_sensitive_command("export GITHUB_TOKEN=ghp_abc123 && cargo test"),
            "export GITHUB_TOKEN=[REDACTED] && cargo test"
        );
        assert_eq!(
            redact_sensitive_command("curl -H Authorization: Bearer secret123 https://example.com"),
            "curl -H Authorization:[REDACTED] Bearer [REDACTED] https://example.com"
        );
        assert_eq!(
            redact_sensitive_command("psql postgresql://alice:hunter2@127.0.0.1:5432/db"),
            "psql postgresql://[REDACTED]@127.0.0.1:5432/db"
        );
        assert_eq!(
            redact_sensitive_command("runline secret set-github-pat"),
            "runline secret [REDACTED]"
        );
        assert_eq!(
            redact_sensitive_command("cargo build --release"),
            "cargo build --release"
        );
    }
}
