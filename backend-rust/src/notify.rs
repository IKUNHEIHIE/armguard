//! Only host-configured destinations. No credentials or outbound URLs in the API or queue.
use crate::{
    db::{audit, Db},
    error::Result,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;
use std::{process::Stdio, time::Duration};

fn config() -> Option<std::path::PathBuf> {
    std::env::var_os("ARMGUARD_NOTIFY_CONFIG").map(Into::into)
}
pub fn channels() -> Vec<&'static str> {
    let Some(data) = config()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return vec![];
    };
    ["smtp", "webhook", "telegram"]
        .into_iter()
        .filter(|&k| data[k].is_object())
        .collect()
}
pub fn enqueue(c: &Connection, event: &str, payload: Value) -> Result<()> {
    for channel in channels() {
        c.execute("INSERT INTO deliveries(channel,event,payload) SELECT ?,?,? WHERE (SELECT count(*) FROM deliveries)<500",
            params![channel,event,payload.to_string()])?;
    }
    Ok(())
}

async fn deliver(db: &Db) -> Result<bool> {
    let Some(file) = config().filter(|p| p.is_file()) else {
        return Ok(false);
    };
    let row=db.run(|c|Ok(c.query_row("SELECT id,channel,event,payload,attempt FROM deliveries WHERE due<=unixepoch() ORDER BY id LIMIT 1",[],|r|
        Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?,r.get::<_,i64>(4)?))).optional()?)).await?;
    let Some((id, channel, event, payload, attempt)) = row else {
        return Ok(false);
    };
    let mut cmd = tokio::process::Command::new("/usr/bin/python3");
    cmd.args(["-I", "-c", include_str!("notify.py")])
        .arg(file)
        .args([&channel, &event, &payload])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let sent = matches!(tokio::time::timeout(Duration::from_secs(20),cmd.status()).await,Ok(Ok(s)) if s.success());
    db.run(move |c| {
        let tx = c.transaction()?;
        if sent || attempt >= 2 {
            tx.execute("DELETE FROM deliveries WHERE id=?", [id])?;
            audit(
                &tx,
                "system",
                "notify",
                &format!("{channel} · {event}"),
                if sent { "success" } else { "failed" },
            )?;
        } else {
            tx.execute(
                "UPDATE deliveries SET attempt=attempt+1,due=unixepoch()+? WHERE id=?",
                params![if attempt == 0 { 30 } else { 120 }, id],
            )?;
        }
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(true)
}
pub async fn worker(db: Db) {
    if config().is_none() {
        return;
    }
    loop {
        match deliver(&db).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => eprintln!("notification queue: {e:?}"),
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
    }
}
