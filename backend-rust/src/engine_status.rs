//! Both brokers recognize only the running database provisioned by install-data.sh.
// Check the managed mount source without reading any password or container environment.
pub const FORMAT: &str = r#"{{.State.Running}} {{index .Config.Labels "org.armguard.owner"}} {{range .Mounts}}{{if eq .Destination "/run/secrets/db-key"}}{{.Source}}{{end}}{{end}}"#;

pub fn matches(name: &str, status: &str) -> bool {
    matches!(name, "mysql" | "postgres")
        && status == format!("true engine-{name} /etc/armguard-v1/engines/{name}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_running_managed_engine_matches() {
        let status = "true engine-mysql /etc/armguard-v1/engines/mysql";
        assert!(super::matches("mysql", status));
        assert!(!super::matches("postgres", status));
        assert!(!super::matches("mysql", &status.replace("true", "false")));
        assert!(!super::matches("mysql", "true engine-mysql"));
    }
}
