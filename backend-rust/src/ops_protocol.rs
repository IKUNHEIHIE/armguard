use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PortSpec {
    pub ip: String,
    pub host: u16,
    pub container: u16,
    pub proto: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MountSpec {
    pub kind: String,
    pub source: String,
    pub destination: String,
    pub readonly: bool,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub engine: String,
    pub action: String,
    pub name: Option<String>,
    pub id: Option<String>,
    pub image: Option<String>,
    pub secondary: Option<String>,
    pub container_port: Option<u16>,
    pub publish_all: Option<bool>,
    pub restart: Option<String>,
    pub cpu: Option<u16>,
    pub mount: Option<String>,
    pub destination: Option<String>,
    pub readonly: Option<bool>,
    pub database_network: Option<bool>,
    pub compose: Option<serde_json::Value>,
    pub port: Option<u16>,
    pub sql: Option<String>,
    pub edit: Option<CellEdit>,
    pub access: Option<String>,
    pub rotate: Option<bool>,
    pub force: Option<bool>,
    pub start: Option<bool>,
    pub ports: Option<Vec<PortSpec>>,
    pub mounts: Option<Vec<MountSpec>>,
    pub volume: Option<String>,
    pub network: Option<String>,
    pub env: Option<String>,
    pub memory: Option<u16>,
    pub target: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CellEdit {
    pub table: String,
    pub column: String,
    pub key: String,
    pub id: String,
    pub kind: String,
    pub original: String,
    pub value: String,
}
impl Request {
    pub fn valid(&self) -> bool {
        let action = self.action.as_str();
        let supported = match self.engine.as_str() {
            "docker" => matches!(
                action,
                "list"
                    | "create"
                    | "start"
                    | "stop"
                    | "restart"
                    | "remove"
                    | "logs"
                    | "stats"
                    | "settings"
                    | "recreate"
                    | "revert"
            ),
            "network" => self.name.is_some() && matches!(action, "create" | "remove"),
            "volume" => matches!(action, "create" | "remove"),
            "image" => matches!(action, "pull" | "remove"),
            "compose" => matches!(
                action,
                "create" | "start" | "stop" | "remove" | "read" | "update"
            ),
            "mariadb" | "pgsql" | "mysql" | "postgres" => matches!(
                action,
                "list"
                    | "create"
                    | "backup"
                    | "restore"
                    | "tables"
                    | "query"
                    | "edit_cell"
                    | "account"
                    | "connection"
                    | "delete"
                    | "download"
                    | "upload"
                    | "migrate"
                    | "clone"
                    | "ship"
                    | "prune"
                    | "export"
                    | "import"
            ),
            _ => false,
        };
        let docker_edit = self.engine == "docker" && action == "recreate";
        supported
            && (self.edit.is_some() == (action == "edit_cell"))
            && match action {
                "migrate" => self.name.is_some() && self.target.is_some() && self.id.is_some(),
                "clone" => self.name.is_some() && self.target.is_some() && self.id.is_none(),
                "ship" => self.name.is_some() && self.id.is_some() && self.target.is_none(),
                _ => true,
            }
            && self.sql.as_ref().is_none_or(|s| s.len() <= 1024)
            && self
                .access
                .as_deref()
                .is_none_or(|s| matches!(s, "read" | "write" | "schema" | "disable"))
            && self.env.as_ref().is_none_or(|s| s.len() <= 32768)
            && (self.compose.is_none()
                || self.engine == "compose" && matches!(action, "create" | "update"))
            && (self.network.is_none()
                || (self.engine == "docker" && action == "create" && self.port.is_none()))
            && self
                .force
                .is_none_or(|_| self.engine == "docker" && action == "remove")
            && self.start.is_none_or(|_| docker_edit)
            && self.ports.as_ref().is_none_or(|list| {
                docker_edit
                    && list.len() <= 32
                    && list.iter().all(|p| {
                        matches!(p.ip.as_str(), "127.0.0.1" | "0.0.0.0")
                            && matches!(p.proto.as_str(), "tcp" | "udp")
                            && p.host >= 1
                            && !(18089..=18091).contains(&p.host)
                            && p.container >= 1
                    })
            })
            && self.mounts.as_ref().is_none_or(|list| {
                docker_edit
                    && list.len() <= 32
                    && list
                        .iter()
                        .all(|m| matches!(m.kind.as_str(), "bind" | "volume"))
            })
            && self
                .name
                .as_ref()
                .is_none_or(|s| if docker_edit { container_name_valid(s) } else { name_valid(s) })
            && [&self.target, &self.volume, &self.network]
                .into_iter()
                .flatten()
                .all(|s| name_valid(s))
            && self
                .id
                .as_ref()
                .is_none_or(|id| id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()))
            && [&self.image, &self.secondary]
                .into_iter()
                .flatten()
                .all(|s| image_valid(s))
    }
}

pub fn image_valid(image: &str) -> bool {
    !image.is_empty()
        && image.len() <= 200
        && image.as_bytes()[0].is_ascii_alphanumeric()
        && image
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-/:@".contains(&c))
}
pub fn name_valid(s: &str) -> bool {
    (1..=32).contains(&s.len())
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}
pub fn container_name_valid(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub code: u16,
    pub message: String,
    pub data: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_structured_operations() {
        let parse = |s: &str| serde_json::from_str::<Request>(s).is_ok_and(|r| r.valid());
        assert!(parse(
            r#"{"engine":"postgres","action":"create","name":"orders_2"}"#
        ));
        for s in [
            r#"{"engine":"app","action":"install","name":"cache","image":"redis:7-alpine"}"#,
            r#"{"engine":"stack","action":"install","target":"php","name":"web","port":8080}"#,
            r#"{"engine":"docker","action":"create","command":"sh"}"#,
            r#"{"engine":"mysql","action":"create","name":"bad;sql"}"#,
            r#"{"engine":"docker","action":"exec"}"#,
            r#"{"engine":"image","action":"pull","image":"--all"}"#,
            r#"{"engine":"compose","action":"create","name":"../file"}"#,
        ] {
            assert!(!parse(s))
        }
    }
}
