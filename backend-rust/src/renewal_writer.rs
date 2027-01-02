use crate::{domain_valid, renewals::{self, Outcome, Record}};
use std::{fs, io, os::unix::fs::PermissionsExt, path::Path, time::{SystemTime, UNIX_EPOCH}};

pub fn status(domain: &str) -> Option<Record> {
    renewals::read(&Path::new(renewals::DIR).join(domain))
}

pub fn record(domain: &str, outcome: Outcome, automatic: bool) {
    if let Err(err) = save(domain, outcome, automatic) {
        eprintln!("Could not record certificate renewal for {domain}: {err}");
    }
}

fn save(domain: &str, outcome: Outcome, automatic: bool) -> io::Result<()> {
    if !domain_valid(domain) {
        return Err(io::Error::other("invalid certificate name"));
    }
    let dir = Path::new(renewals::DIR);
    if !dir.exists() {
        fs::create_dir(dir)?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let previous = status(domain);
    let (last, at) = match outcome {
        Outcome::Unchanged => (previous.as_ref().and_then(|r| r.last), previous.and_then(|r| r.at)),
        _ => (Some(outcome), Some(now)),
    };
    let row = Record {checked: now, outcome, automatic, last, at};
    let temp = dir.join(format!(".{}.tmp", std::process::id()));
    fs::write(&temp, serde_json::to_vec(&row)?)?;
    fs::set_permissions(&temp, fs::Permissions::from_mode(0o644))?;
    fs::rename(temp, dir.join(domain))
}

// Certbot supplies the full set of SANs. Only the primary names with
// their own renewal profiles are certificate identifiers in MintPanel.
pub fn post_hook() {
    for (var, outcome) in [
        ("RENEWED_DOMAINS", Outcome::Renewed),
        ("FAILED_DOMAINS", Outcome::Failed),
    ] {
        let names = std::env::var(var).unwrap_or_default();
        for domain in names.split_ascii_whitespace() {
            if domain_valid(domain)
                && Path::new(&format!("/etc/letsencrypt/renewal/{domain}.conf")).is_file() {
                record(domain, outcome, true);
            }
        }
    }
}
