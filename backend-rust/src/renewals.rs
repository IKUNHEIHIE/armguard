//! Certbot renewal results shared by the privileged broker and the panel.
//! Never persist the ACME response, authorization material or raw logs.
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

pub const DIR: &str = "/var/lib/armguard-renewals";

#[derive(Clone, Copy, Deserialize, Serialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Renewed,
    Failed,
    Unchanged,
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Record {
    pub checked: i64,
    pub outcome: Outcome,
    pub automatic: bool,
    pub last: Option<Outcome>,
    pub at: Option<i64>,
}

pub fn read(path: &Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn check_is_not_a_new_certificate() {
        let check = r#"{"checked":10,"outcome":"unchanged","automatic":false,"last":"failed","at":5}"#;
        let r: Record = serde_json::from_str(check).unwrap();
        assert_eq!(r.last, Some(Outcome::Failed));
        assert_eq!(r.outcome, Outcome::Unchanged);
    }
}
