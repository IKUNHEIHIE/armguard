//! One field per request. Recheck the catalog and original value before writing.
use super::*;
use crate::protocol::CellEdit;
const READ_ONLY: Failure = (
    409,
    "请选择有单列整数主键的普通表，并确认字段和账号可以写入",
);
pub(super) fn metadata(backend: Engine, name: &str, table: &str) -> Result<Value> {
    let mysql = backend.mysql();
    if !select::identifier(table) {
        return Err(BAD);
    }
    let db = format!("ag_{name}");
    let sql = if mysql {
        format!("SELECT c.column_name,c.data_type,IF(k.column_name IS NULL,0,1),IF(c.extra LIKE '%GENERATED%' OR c.extra LIKE '%auto_increment%',0,1)
        FROM information_schema.columns c JOIN information_schema.tables t USING(table_schema,table_name)
        LEFT JOIN information_schema.key_column_usage k ON k.table_schema=c.table_schema AND k.table_name=c.table_name AND k.column_name=c.column_name AND k.constraint_name='PRIMARY'
        WHERE c.table_schema=DATABASE() AND BINARY c.table_name=BINARY '{table}' AND t.table_type='BASE TABLE' AND t.engine='InnoDB' ORDER BY c.ordinal_position")
    } else {
        format!("SELECT a.attname,t.typname,
        CASE WHEN i.indnkeyatts=1 AND a.attnum=i.indkey[0] THEN 1 ELSE 0 END,
        CASE WHEN a.attgenerated='' AND a.attidentity='' THEN 1 ELSE 0 END
        FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid=a.attrelid
        JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace
        JOIN pg_catalog.pg_index i ON i.indrelid=c.oid AND i.indisprimary
        JOIN pg_catalog.pg_type t ON t.oid=a.atttypid
        WHERE n.nspname='public' AND c.relname='{table}' AND c.relkind='r' AND NOT c.relhassubclass AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum")
    };
    let out = execute_sql(client(backend, &db), &(sql + ";\n"))?;
    let mut key = None;
    let mut types = serde_json::Map::new();
    for row in out.lines().skip(1) {
        let parts = row.split('\t').collect::<Vec<_>>();
        let [column, ty, primary, writable] = parts.as_slice() else {
            return Err(READ_ONLY);
        };
        if !select::identifier(column) {
            return Err(READ_ONLY);
        }
        let kind = match *ty {
            "int2" | "int4" | "int8" | "int" | "tinyint" | "smallint" | "mediumint" | "bigint" => {
                "integer"
            }
            "text" | "varchar" | "tinytext" | "mediumtext" | "longtext" => "text",
            _ => "readonly",
        };
        if *primary == "1" {
            if key.is_some() || kind != "integer" {
                return Err(READ_ONLY);
            }
            key = Some(*column);
        }
        types.insert(
            column.to_string(),
            json!(if *writable == "1" || *primary == "1" {
                kind
            } else {
                "readonly"
            }),
        );
    }
    Ok(json!({"key":key.ok_or(READ_ONLY)?,"types":types}))
}
fn literal(mysql: bool, kind: &str, value: &str) -> Result<String> {
    if value.len() > 8192 || value.contains('\0') {
        return Err((400, "单个字段最多 8192 字节，不能包含空字符"));
    }
    match kind {
        "integer" => Ok(value
            .parse::<i64>()
            .map_err(|_| (400, "请输入有效整数"))?
            .to_string()),
        "text" => {
            use std::fmt::Write;
            let mut hex = String::with_capacity(2 * value.len());
            for b in value.bytes() {
                write!(hex, "{b:02x}").map_err(|_| BAD)?
            }
            Ok(if mysql {
                format!("CONVERT(X'{hex}' USING utf8mb4)")
            } else {
                format!("convert_from(decode('{hex}','hex'),'UTF8')")
            })
        }
        _ => Err(READ_ONLY),
    }
}
pub(super) fn update(e: &CellEdit, backend: Engine, name: &str) -> Result<Value> {
    let mysql = backend.mysql();
    if !select::identifier(&e.column)
        || !select::identifier(&e.key)
        || e.key.eq_ignore_ascii_case(&e.column)
    {
        return Err(BAD);
    }
    let table = &e.table;
    let fields = metadata(backend, name, table)?;
    if fields["key"] != e.key || fields["types"][&e.column] != e.kind {
        return Err(READ_ONLY);
    }
    let id = literal(mysql, "integer", &e.id)?;
    let old = literal(mysql, &e.kind, &e.original)?;
    let new = literal(mysql, &e.kind, &e.value)?;
    if old == new {
        return Err((400, "字段值没有变化"));
    }
    let (key, col) = (&e.key, &e.column);
    let db = format!("ag_{name}");
    let sql = if mysql {
        format!("SET SESSION innodb_lock_wait_timeout=4; SET SESSION sql_mode='STRICT_ALL_TABLES'; UPDATE `{table}` SET `{col}`={new} WHERE `{key}`={id} AND BINARY `{col}`=BINARY {old} LIMIT 1; SELECT ROW_COUNT();")
    } else {
        let (_, role, exists) = identity(backend, name)?;
        if !exists {
            return Err((409, "请先为该 PostgreSQL 数据库配置可写应用账号"));
        }
        format!(
            r#"BEGIN; SET LOCAL statement_timeout=5000; SET LOCAL search_path=pg_catalog; SET LOCAL ROLE "{role}";
        WITH changed AS (UPDATE ONLY public."{table}" SET "{col}"={new} WHERE "{key}"={id} AND "{col}"::text COLLATE "C"=({old})::text RETURNING 1) SELECT count(*) FROM changed; COMMIT;"#
        )
    };
    let result = execute_sql(client(backend, &db), &(sql + "\n")).map_err(|err| match err {
        (400, _) if mysql => (
            400,
            "MariaDB / MySQL 未能保存，请检查字段长度、取值范围、唯一约束及锁等待",
        ),
        (400, _) => (
            400,
            "PostgreSQL 未能保存，请检查应用账号写权限、字段约束及锁等待",
        ),
        other => other,
    })?;
    if result.lines().last() != Some("1") {
        return Err((409, "原值已变更或记录不存在，请重新查询"));
    }
    Ok(json!({"changed":1}))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_values() {
        assert_eq!(
            literal(true, "text", "a'b").unwrap(),
            "CONVERT(X'612762' USING utf8mb4)"
        );
        assert!(literal(false, "integer", "123.5").is_err());
        assert!(literal(true, "text", "\0").is_err());
    }
}
