//! One request per invocation. Only the local broker supplies requests.
#![forbid(unsafe_code)]
#[allow(dead_code)]
#[path = "../firewall.rs"]
mod firewall;
#[allow(dead_code)]
#[path = "../hosting_protocol.rs"]
mod protocol;
#[allow(dead_code)]
#[path = "../static_site.rs"]
mod static_site;
#[path = "../xray/mod.rs"]
mod xray;
use protocol::{domain_valid, Admin, Reply};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs,
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
};

const ROOT: &str = "/var/lib/armguard-xray";
include!("../web_common.rs");

fn active(unit: &str) -> bool {
    run("/usr/bin/systemctl", &["is-active", "--quiet", unit])
}

fn request() -> Result<Value> {
    let mut bytes = Vec::new();
    io::stdin()
        .take(2 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(failure)?;
    let req: Admin = serde_json::from_slice(&bytes).map_err(|_| BAD)?;
    match req.op.as_str() {
        "xray" => xray::handle(req),
        "prepare_https" => xray::prepare(req),
        _ => Err(BAD),
    }
}
fn main() {
    let result = match std::env::args().nth(1).as_deref() {
        Some("--plugin-info") => {
            println!(
                "armguard-xray 1 {} {}",
                std::env::consts::ARCH,
                include_str!("../xray/VERSION").trim()
            );
            return;
        }
        Some("--plugin-ui") => xray::ui::bundle(),
        Some("--xray-check") => xray::diagnostic(),
        Some("--xray-renew") => xray::certs::renew().map(|_| Value::Null),
        Some("--request") => {
            let reply = match request() {
                Ok(data) => Reply {
                    code: 0,
                    message: "ok".into(),
                    data,
                },
                Err((code, reason)) => Reply {
                    code,
                    message: reason.into(),
                    data: Value::Null,
                },
            };
            if serde_json::to_writer(io::stdout().lock(), &reply).is_err() {
                std::process::exit(1)
            }
            return;
        }
        _ => Err(BAD),
    };
    match result {
        Ok(data) => println!("{data}"),
        Err((_, reason)) => {
            eprintln!("{reason}");
            std::process::exit(1)
        }
    }
}
