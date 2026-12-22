use super::*;
use rusqlite::types::Value;
#[derive(Deserialize)]
pub(super) struct Edit {
    table: String,
    column: String,
    key: String,
    id: String,
    kind: String,
    original: String,
    value: String,
}
pub(super) fn key(conn: &Connection, table: &str) -> Result<Option<String>> {
    if !crate::select::identifier(table) {
        return Ok(None);
    }
    let keys = conn
        .prepare("SELECT name,type FROM pragma_table_info(?) WHERE pk>0")?
        .query_map([table], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(match keys.as_slice() {
        [(k, t)] if t.eq_ignore_ascii_case("INTEGER") && crate::select::identifier(k) => {
            Some(k.clone())
        }
        _ => None,
    })
}
pub(super) fn apply(path: &FsPath, e: Edit) -> Result<serde_json::Value> {
    let invalid = Error::invalid("请选择带单列 INTEGER 主键的普通表，仅支持修改文本和整数");
    if !crate::select::identifier(&e.column)
        || e.column.eq_ignore_ascii_case(&e.key)
        || e.original.len() > 8192
        || e.value.len() > 8192
    {
        return Err(invalid);
    }
    let id =
        e.id.parse::<i64>()
            .map_err(|_| Error::invalid("主键无效"))?;
    let val = |s: String| match e.kind.as_str() {
        "text" => Ok(Value::Text(s)),
        "integer" => s
            .parse::<i64>()
            .map(Value::Integer)
            .map_err(|_| Error::invalid("请输入整数")),
        _ => Err(Error::invalid("字段类型不支持")),
    };
    let old = val(e.original)?;
    let new = val(e.value)?;
    let guard = fs::File::open(path)?;
    if !guard.metadata()?.is_file() {
        return Err(invalid);
    }
    rustix::fs::flock(&guard, rustix::fs::FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| Error(StatusCode::CONFLICT, "正在操作该库"))?;
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    conn.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;")?;
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if key(&tx,&e.table)?.as_ref()!=Some(&e.key)||!tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main' AND type='table' AND name=?1 AND name NOT LIKE 'sqlite_%') AND EXISTS(SELECT 1 FROM pragma_table_xinfo(?1) WHERE name=?2 AND pk=0 AND hidden=0)",
        [&e.table,&e.column],|r|r.get::<_,bool>(0))?{return Err(invalid)}
    let sql = format!(
        r#"UPDATE main."{}" SET "{}"=?1 WHERE "{}"=?2 AND typeof("{}")=?3 AND "{}" COLLATE BINARY IS ?4"#,
        e.table, e.column, e.key, e.column, e.column
    );
    let changes = tx
        .execute(&sql, rusqlite::params![new, id, e.kind, old])
        .map_err(|_| Error::invalid("更新失败，请检查字段约束"))?;
    if changes != 1 {
        return Err(Error(
            StatusCode::CONFLICT,
            "此值已被其他操作修改，请重新查询",
        ));
    }
    tx.commit()?;
    Ok(json!({"changed":1}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn guarded_edit() {
        let p = std::env::temp_dir().join(secret());
        let db = Connection::open(&p).unwrap();
        db.execute_batch("create table items(id integer primary key,label text collate nocase);insert into items values(1,'abc');").unwrap();
        let edit = |col: &str, old: &str| Edit {
            table: "items".into(),
            column: col.into(),
            key: "id".into(),
            id: "1".into(),
            kind: "text".into(),
            original: old.into(),
            value: "O'Reilly".into(),
        };
        assert!(apply(&p, edit("id", "1")).is_err());
        assert!(apply(&p, edit("label", "ABC")).is_err());
        apply(&p, edit("label", "abc")).unwrap();
        assert!(apply(&p, edit("label", "abc")).is_err());
        assert_eq!(
            db.query_row("select label from items", [], |r| r.get::<_, String>(0))
                .unwrap(),
            "O'Reilly"
        );
        fs::remove_file(p).unwrap();
    }
}
