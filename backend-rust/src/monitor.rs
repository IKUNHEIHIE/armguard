use crate::{
    auth::User,
    db::{audit, Db},
    error::{ok, Api, Error, Result},
    Latest,
};
use axum::{
    extract::{Query, State},
    Extension, Json,
};
use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

fn capture(c: &mut Connection, v: Value) -> Result<()> {
    let tx = c.transaction()?;
    let now = v["timestamp"]
        .as_i64()
        .ok_or(Error::invalid("采样时间不可用"))?
        / 1000;
    let percent = |key: &str| v[key]["percent"].as_f64();
    if tx.execute(
        "INSERT OR IGNORE INTO samples VALUES(?,?,?,?,?,?)",
        params![
            now,
            percent("cpu"),
            percent("memory"),
            percent("disk"),
            v["network"]["rx_bytes_sec"].as_f64(),
            v["network"]["tx_bytes_sec"].as_f64()
        ],
    )? == 0
    {
        return Ok(());
    }
    tx.execute("DELETE FROM samples WHERE at<?", [now - 604800])?;
    for metric in ["cpu", "memory", "disk"] {
        let Some(value) = percent(metric) else {
            continue;
        };
        let (limit, active, hits, enabled): (i64, bool, i64, bool) = tx.query_row(
            "SELECT threshold,active,hits,enabled FROM limits WHERE metric=?",
            [metric],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?;
        if !enabled {
            continue;
        }
        let previous_hits = hits;
        let hits = if value >= limit as f64 {
            (hits + 1).min(2)
        } else {
            0
        };
        let next = if active {
            value > (limit - 3).max(0) as f64
        } else {
            hits >= 2
        };
        if active != next {
            tx.execute(
                "INSERT INTO notices(at,metric,value,threshold,active) VALUES(?,?,?,?,?)",
                params![now, metric, value, limit, next],
            )?;
            crate::notify::enqueue(
                &tx,
                if next { "alert" } else { "recovery" },
                json!({"metric":metric,"percent":value,"threshold":limit,"at":now}),
            )?;
        }
        if previous_hits == hits && active == next {
            continue;
        }
        tx.execute(
            "UPDATE limits SET hits=?,active=? WHERE metric=?",
            params![hits, next, metric],
        )?;
    }
    tx.execute(
        "DELETE FROM notices WHERE id<=(SELECT max(id)-500 FROM notices)",
        [],
    )?;
    tx.commit()?;
    Ok(())
}
fn certificate_notices(c: &mut Connection, now: i64) -> Result<()> {
    let Ok(raw) = std::fs::read("/var/lib/armguard-xray-status.json") else { return Ok(()) };
    let Ok(status) = serde_json::from_slice::<Value>(&raw) else {return Ok(())};
    let days = status["expiry"].as_i64().map(|epoch| (epoch-now).div_euclid(86400));
    for (metric,active,value) in [
        ("xray_expiry",days.is_some_and(|n| n<=14),days.unwrap_or(0)),
        ("xray_renew",status["failed"]==true,0)
    ]{
        c.execute("INSERT INTO notices(at,metric,value,threshold,active)
            SELECT ?1,?2,?3,14,?4 WHERE ?4 != COALESCE((SELECT active FROM notices WHERE metric=?2 ORDER BY id DESC LIMIT 1),0)",
            params![now,metric,value,active])?;
    }
    Ok(())
}
// Check the nearest website or panel certificate every six hours. Notify on
// threshold changes only. Broker downtime must never produce a recovery notice.
async fn web_certificate_notice(db:Db){
    let Some(expiry)=crate::hosting::earliest_expiry().await else{return};
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let days=(expiry-now).div_euclid(86400);
    let level=match days{..=0=>1,1..=7=>7,8..=30=>30,_=>0};
    let _=db.run(move |c|{
        c.execute("INSERT INTO notices(at,metric,value,threshold,active)
            SELECT ?1,'web_expiry',?2,?3,?4 WHERE ?3 != COALESCE((SELECT threshold FROM notices WHERE metric='web_expiry' ORDER BY id DESC LIMIT 1),0)",
            params![now,days,level,level>0])?;
        Ok(())
    }).await;
}

fn renewal_events(c: &mut Connection, dir: &std::path::Path) -> Result<()> {
    use crate::renewals::Outcome;
    let tx = c.transaction()?;
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(domain) = name.to_str().filter(|name| crate::hosting_protocol::domain_valid(name)) else { continue };
        let Some(record) = crate::renewals::read(&entry.path()) else { continue };
        let (Some(outcome), Some(at)) = (record.last, record.at) else { continue };
        let failed = outcome == Outcome::Failed;
        let metric = format!("web_renew:{domain}");
        let inserted = tx.execute(
            "INSERT INTO notices(at,metric,value,threshold,active)
             SELECT ?1,?2,0,0,?3 WHERE ?3 != COALESCE(
                 (SELECT active FROM notices WHERE metric=?2 ORDER BY id DESC LIMIT 1),0)",
            params![at, metric, failed],
        )?;
        if inserted > 0 {
            crate::notify::enqueue(
                &tx,
                if failed { "renewal_failed" } else { "renewal_recovered" },
                json!({"domain":domain,"at":at}),
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

pub async fn worker(db: Db, rx: Latest) {
    let mut renewal_stamp = None;
    let mut timer = tokio::time::interval(Duration::from_secs(15));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut ticks=0;
    loop {
        timer.tick().await;
        if ticks==0 {
            tokio::spawn(web_certificate_notice(db.clone()));
        }
        // Atomic result-file replacements change the directory timestamp.
        // The common path costs only one stat per minute, with no broker call.
        if ticks % 4 == 0 {
            let dir = std::path::Path::new(crate::renewals::DIR);
            if let Ok(stamp) = dir.metadata().and_then(|m| m.modified()) {
                if renewal_stamp != Some(stamp) && db.run(move |c| renewal_events(c, dir)).await.is_ok() {
                    renewal_stamp = Some(stamp);
                }
            }
        }
        if ticks%60==0 {
            let _=db.run(|c|certificate_notices(c,std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs() as i64)).await;
        }
        ticks=(ticks+1)%1440;
        let val = rx.borrow().realtime.clone();
        if let Err(e) = db.run(move |c| capture(c, val)).await {
            eprintln!("metric history: {e:?}")
        }
    }
}
#[derive(Deserialize)]
pub struct Range {
    hours: Option<i64>,
}
pub async fn read(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Query(q): Query<Range>,
) -> Api {
    user.admin()?;
    let hours = q.hours.unwrap_or(0);
    let bucket = match hours {
        0 => 0,
        1 => 15,
        24 => 300,
        168 => 1800,
        _ => return Err(Error::invalid("时间范围无效")),
    };
    let info=db.run(move|c|{
        let mut rows=Vec::<Value>::new();
        if bucket>0{
            let mut stmt=c.prepare("SELECT min(at),avg(cpu),avg(memory),avg(disk),avg(rx),avg(tx) FROM samples WHERE at>=unixepoch()-? GROUP BY at/? ORDER BY min(at)")?;
            rows=stmt.query_map([hours*3600,bucket],|r|{
                let val=|i:usize|r.get::<_,Option<f64>>(i);
                Ok(json!({"at":r.get::<_,i64>(0)?,"cpu":val(1)?,"memory":val(2)?,"disk":val(3)?,"rx":val(4)?,"tx":val(5)?}))
            })?.collect::<rusqlite::Result<_>>()?;
        }
        let mut stmt=c.prepare("SELECT metric,threshold,active,enabled FROM limits ORDER BY rowid")?;
        let rules=stmt.query_map([],|r|Ok(json!({"metric":r.get::<_,String>(0)?,"threshold":r.get::<_,i64>(1)?,"active":r.get::<_,bool>(2)?,"enabled":r.get::<_,bool>(3)?})))?.collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt=c.prepare("SELECT id,at,metric,value,threshold,active,seen,source_ip FROM notices ORDER BY id DESC LIMIT 50")?;
        let events=stmt.query_map([],|r|{
            let metric = r.get::<_,String>(2)?;
            let domain = metric.strip_prefix("web_renew:");
            Ok(json!({"id":r.get::<_,i64>(0)?,"at":r.get::<_,i64>(1)?,"metric":if domain.is_some() {"web_renew"} else {&metric},"domain":domain,"value":r.get::<_,f64>(3)?,"threshold":r.get::<_,i64>(4)?,"active":r.get::<_,bool>(5)?,"seen":r.get::<_,bool>(6)?,"source_ip":r.get::<_,Option<String>>(7)?}))})?.collect::<rusqlite::Result<Vec<_>>>()?;
        let pending=c.query_row("SELECT count(*) FROM deliveries",[],|r|r.get::<_,i64>(0))?;
        Ok(json!({"samples":rows,"rules":rules,"events":events,"channels":crate::notify::channels(),"pending":pending}))
    }).await?;
    ok(info)
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Change {
    Seen {
        through: i64,
    },
    Set {
        metric: String,
        threshold: i64,
        enabled: bool,
    },
}
pub async fn change(
    State(db): State<Db>,
    Extension(user): Extension<User>,
    Json(req): Json<Change>,
) -> Api {
    user.admin()?;
    db.run(move|c|{
        let tx=c.transaction()?;
        match req{
            Change::Seen{through}=>{tx.execute("UPDATE notices SET seen=1 WHERE id<=?",[through])?;}
            Change::Set{metric,threshold,enabled}=>{
                if !(1..=100).contains(&threshold)||tx.execute("UPDATE limits SET threshold=?,enabled=?,hits=0,active=CASE WHEN ? THEN active ELSE 0 END WHERE metric=?",params![threshold,enabled,enabled,metric])?!=1{return Err(Error::invalid("请检查指标与百分比阈值"))}
                audit(&tx,&user.name,"alert_rule",&format!("{metric} {threshold}% {enabled}"),"success")?;
            }
        }
        tx.commit()?;
        Ok(())
    }).await?;
    ok(Value::Null)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn renewal_failure_and_recovery_are_deduplicated() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../migrations/006_monitor.sql")).unwrap();
        db.execute_batch("CREATE TABLE deliveries(channel TEXT,event TEXT,payload TEXT)").unwrap();
        let dir = std::env::temp_dir().join(format!("mp-renewal-{}",std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("demo.example.org");
        for (at, outcome) in [(1,"failed"),(2,"failed"),(3,"renewed")] {
            let status = json!({"last":outcome,"at":at,"checked":at,"outcome":outcome,"automatic":true});
            std::fs::write(&path, status.to_string()).unwrap();
            renewal_events(&mut db, &dir).unwrap();
        }
        let row:(i64,i64,i64) = db.query_row(
            "SELECT count(*),sum(active),max(at) FROM notices WHERE metric='web_renew:demo.example.org'",
            [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(row, (2,1,3));
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn alert_only_on_edges() {
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("../migrations/006_monitor.sql"))
            .unwrap();
        db.execute_batch("CREATE TABLE deliveries(channel TEXT,event TEXT,payload TEXT)")
            .unwrap();
        for (i, p) in [95, 80, 94, 95, 98, 89, 85, 84].iter().enumerate() {
            capture(&mut db, json!({"timestamp":i*15000,"cpu":{"percent":p}})).unwrap();
        }
        let rows: (i64, i64) = db
            .query_row("SELECT count(*),sum(active) FROM notices", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(rows, (2, 1));
    }
}
