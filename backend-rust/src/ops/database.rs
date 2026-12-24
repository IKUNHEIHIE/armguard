use super::*;
use rand_core::{OsRng, RngCore};
use sha2::{Digest, Sha256};
use std::{
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const BACKUP: Failure = (500, "备份失败，请检查可用空间和数据库状态");
const BROKEN: Failure = (409, "备份文件不完整，已取消恢复");
const RESTORE: Failure = (500, "导入失败，已清理未完成的新库");
const MYSQL: &str = "ag-engine-mysql";
const PG: &str = "ag-engine-postgres";
const CONFIG: &str = "--defaults-extra-file=/run/secrets/client.cnf";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Engine {
    Maria,
    Pg,
    DockerMySql,
    DockerPg,
}
impl Engine {
    fn resolve(id: &str) -> Result<Self> {
        let engine = match id {
            "mariadb" => Self::Maria,
            "pgsql" => Self::Pg,
            "mysql" => Self::DockerMySql,
            "postgres" => Self::DockerPg,
            _ => return Err(BAD),
        };
        if engine.native() {
            if !Path::new("/etc/armguard-native").join(id).is_file() {
                return Err((503, "请先在应用商店安装原生数据库"));
            }
        } else {
            let unavailable = (503, "请先启动原有数据库容器");
            let status = output(&[
                "container",
                "inspect",
                "--format",
                super::engine_status::FORMAT,
                if engine.mysql() { MYSQL } else { PG },
            ])
            .map_err(|_| unavailable)?;
            if !super::engine_status::matches(id, &status) {
                return Err(unavailable);
            }
        }
        Ok(engine)
    }
    fn native(self) -> bool {
        matches!(self, Self::Maria | Self::Pg)
    }
    fn mysql(self) -> bool {
        matches!(self, Self::Maria | Self::DockerMySql)
    }
    fn command(self, tool: &str) -> Command {
        let mut cmd = Command::new("/usr/bin/timeout");
        cmd.args(["-k", "5", "210"]).stdin(Stdio::null());
        if self.native() {
            cmd.arg(format!("/usr/bin/{tool}"));
            if self.mysql() {
                cmd.args([
                    "--no-defaults",
                    "--protocol=socket",
                    "--socket=/run/mysqld/mysqld.sock",
                    "--default-character-set=utf8mb4",
                ]);
            } else {
                cmd.env("PGHOST", "/var/run/postgresql")
                    .env("PGPORT", "5432")
                    .env("PGDATABASE", "postgres")
                    .env("PGUSER", "ag-ops");
            }
        } else {
            cmd.args(["/usr/bin/docker", "exec", "-i"]);
            if self.mysql() {
                cmd.args([MYSQL, tool, CONFIG]);
            } else {
                cmd.args(["-u", "postgres", PG, tool]);
            }
        }
        cmd
    }
    fn shell(self) -> Command {
        self.command(match self {
            Self::Maria => "mariadb",
            Self::DockerMySql => "mysql",
            _ => "psql",
        })
    }
}
fn query(backend: Engine, sql: &str) -> Result<String> {
    let mut cmd = backend.shell();
    if backend.mysql() {
        cmd.args(["-NBe", sql]);
    } else {
        cmd.args(["-XAt", "-v", "ON_ERROR_STOP=1", "-F", "\t", "-c", sql]);
    }
    let out = cmd.output().map_err(|_| ENGINE)?;
    if !out.status.success() {
        return Err((503, "数据库未响应或拒绝操作，请检查服务和本机账号"));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
pub(super) fn parameters(id: &str) -> Result<Value> {
    let sql=match id{
        "mariadb"=>"SELECT @@global.innodb_buffer_pool_size DIV 1048576,@@global.max_connections,@@global.max_allowed_packet DIV 1048576,@@global.wait_timeout",
        "pgsql"=>"SELECT pg_size_bytes(current_setting('shared_buffers'))/1048576,current_setting('max_connections'),pg_size_bytes(current_setting('work_mem'))/1048576,pg_size_bytes(current_setting('maintenance_work_mem'))/1048576",
        _=>return Err(BAD)
    };
    let values = query(Engine::resolve(id)?, sql)?;
    let fields: [u64; 4] = values
        .split_whitespace()
        .map(|n| n.parse().map_err(|_| ENGINE))
        .collect::<Result<Vec<_>>>()?
        .try_into()
        .map_err(|_| ENGINE)?;
    Ok(json!(fields))
}
fn databases(backend: Engine) -> Result<Vec<(String, u64)>> {
    let mysql = backend.mysql();
    let result = query(
        backend,
        if mysql {
            "SELECT s.schema_name,COALESCE(SUM(t.data_length+t.index_length),0) FROM information_schema.schemata s LEFT JOIN information_schema.tables t ON t.table_schema=s.schema_name WHERE LEFT(s.schema_name,3)='ag_' GROUP BY s.schema_name ORDER BY s.schema_name"
        } else {
            "SELECT datname,pg_database_size(datname) FROM pg_database WHERE left(datname,3)='ag_' AND (datdba=(SELECT oid FROM pg_roles WHERE rolname=current_user) OR current_user='postgres') ORDER BY datname"
        },
    )?;
    Ok(result
        .lines()
        .filter_map(|line| {
            let (physical, size) = line.split_once('\t')?;
            let name = physical.strip_prefix("ag_")?;
            protocol::name_valid(name).then(|| (name.to_string(), size.parse().unwrap_or(0)))
        })
        .collect())
}
fn create(backend: Engine, name: &str) -> Result<()> {
    let mysql = backend.mysql();
    if !protocol::name_valid(name) {
        return Err(BAD);
    }
    let sql = if mysql {
        format!("CREATE DATABASE ag_{name} CHARACTER SET utf8mb4")
    } else {
        format!("CREATE DATABASE ag_{name} TEMPLATE template0")
    };
    query(backend, &sql)?;
    if backend == Engine::Pg {
        if let Err(e) = query(
            backend,
            &format!("REVOKE ALL ON DATABASE ag_{name} FROM PUBLIC"),
        ) {
            let _ = query(backend, &format!("DROP DATABASE ag_{name}"));
            return Err(e);
        }
    }
    Ok(())
}
fn backup_dir(engine: &str, name: &str) -> PathBuf {
    Path::new("backups").join(engine).join(name)
}
fn copies(dir: &Path) -> Result<Vec<Value>> {
    let mut list = vec![];
    if !dir.exists() {
        return Ok(list);
    }
    for entry in fs::read_dir(dir).map_err(|_| IO)? {
        let entry = entry.map_err(|_| IO)?;
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "dump") {
            continue;
        }
        let meta = entry.metadata().map_err(|_| IO)?;
        let date = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|s| s.as_secs())
            .unwrap_or(0);
        list.push(json!({"id":path.file_stem().and_then(|s|s.to_str()),"size":meta.len(),"created_at":date}));
    }
    list.sort_by_key(|v| std::cmp::Reverse(v["created_at"].as_u64()));
    Ok(list)
}
fn checksum(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path).map_err(|_| MISSING)?;
    let mut hash = Sha256::new();
    if io::copy(&mut file, &mut hash).map_err(|_| IO)? == 0 {
        return Err(BROKEN);
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn backup(backend: Engine, dir: &Path, name: &str) -> Result<Value> {
    let mysql = backend.mysql();
    fs::create_dir_all(dir).map_err(|_| IO)?;
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let id = format!("{:x}", Sha256::digest(bytes));
    let temp = dir.join(format!("{id}.tmp"));
    let file = dir.join(format!("{id}.dump"));
    let digest = dir.join(format!("{id}.sha256"));
    let physical = format!("ag_{name}");
    let mut cmd = if mysql {
        let mut c = backend.command(if backend.native() {
            "mariadb-dump"
        } else {
            "mysqldump"
        });
        c.args([
            "--single-transaction",
            "--quick",
            "--hex-blob",
            "--routines",
            "--events",
        ]);
        if !backend.native() {
            c.args(["--no-tablespaces", "--set-gtid-purged=OFF"]);
        }
        c.arg(&physical);
        c
    } else {
        let mut c = backend.command("pg_dump");
        c.args(["-Fc", "-d", &physical]);
        c
    };
    let mut dump = || -> Result<()> {
        let f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|_| IO)?;
        if !cmd
            .stdout(f)
            .stderr(Stdio::null())
            .status()
            .map_err(|_| BACKUP)?
            .success()
        {
            return Err(BACKUP);
        }
        fs::File::open(&temp)
            .and_then(|f| f.sync_all())
            .map_err(|_| IO)?;
        fs::write(&digest, checksum(&temp)?).map_err(|_| IO)?;
        fs::File::open(&digest)
            .and_then(|f| f.sync_all())
            .map_err(|_| IO)?;
        fs::rename(&temp, &file).map_err(|_| IO)?;
        Ok(())
    };
    if let Err(e) = dump() {
        let _ = fs::remove_file(temp);
        let _ = fs::remove_file(digest);
        return Err(e);
    }
    Ok(json!({"id":id}))
}
fn restore(backend: Engine, dir: &Path, id: &str, target: &str) -> Result<Value> {
    let mysql = backend.mysql();
    let file = dir.join(format!("{id}.dump"));
    let digest = dir.join(format!("{id}.sha256"));
    if checksum(&file)? != fs::read_to_string(digest).map_err(|_| BROKEN)? {
        return Err(BROKEN);
    }
    let input = fs::File::open(&file).map_err(|_| IO)?;
    let physical = format!("ag_{target}");
    create(backend, target)?;
    let mut cmd = if mysql {
        let mut c = backend.shell();
        c.args(["--binary-mode", "--local-infile=0", &physical]);
        c
    } else {
        let mut c = backend.command("pg_restore");
        c.args([
            "--single-transaction",
            "--exit-on-error",
            "--no-owner",
            "--no-acl",
            "-d",
            &physical,
        ]);
        c
    };
    if !cmd
        .stdin(input)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
    {
        // The CREATE above succeeded without IF NOT EXISTS under the engine's lock.
        // Only clean up the new destination, never the source.
        query(backend, &format!("DROP DATABASE {physical}"))
            .map_err(|_| (500, "导入失败，请检查未完成的新库"))?;
        return Err(RESTORE);
    }
    Ok(json!({"name":target}))
}
fn identity(backend: Engine, name: &str) -> Result<(String, String, bool)> {
    let mysql = backend.mysql();
    let db = format!("ag_{name}");
    let login = format!("agu_{:.20}", format!("{:x}", Sha256::digest(db.as_bytes())));
    let info = if backend == Engine::Maria {
        query(backend,&format!("SELECT COALESCE(a.dbname,'external') FROM mysql.user u LEFT JOIN armguard_meta.accounts a ON a.login=u.User WHERE u.User='{login}' AND u.Host='127.0.0.1'"))?
    } else if mysql {
        query(backend,&format!("SELECT COALESCE(ATTRIBUTE->>'$.armguard','external') FROM information_schema.USER_ATTRIBUTES WHERE USER='{login}' AND HOST='%'"))?
    } else {
        query(backend,&format!("SELECT coalesce(shobj_description(oid,'pg_authid'),'external') FROM pg_roles WHERE rolname='{login}'"))?
    };
    let marker = if mysql {
        db.clone()
    } else {
        format!("armguard:{db}")
    };
    if !info.is_empty() && info != marker {
        return Err((409, "检测到同名外部账号，已取消变更"));
    }
    Ok((db, login, !info.is_empty()))
}
fn connection(backend: Engine, name: &str) -> Result<Value> {
    let mysql = backend.mysql();
    let (db, login, exists) = identity(backend, name)?;
    Ok(
        json!({"host":if backend.native(){"127.0.0.1"}else if mysql{MYSQL}else{PG},"port":if mysql{3306}else{5432},"network":if backend.native(){""}else{"ag-db-private"},"database":db,"login":login,"exists":exists,"password":null}),
    )
}
fn drop_database(backend: Engine, name: &str) -> Result<()> {
    let mysql = backend.mysql();
    let (db, login, exists) = identity(backend, name)?;
    query(backend, &format!("DROP DATABASE {db}"))
        .map_err(|_| (409, "未能删除数据库，请先断开应用连接"))?;
    if exists {
        let sql = if backend == Engine::Maria {
            format!("DROP USER '{login}'@'127.0.0.1'; DELETE FROM armguard_meta.accounts WHERE login='{login}'")
        } else if mysql {
            format!("DROP USER '{login}'@'%'")
        } else {
            format!("DROP ROLE {login}")
        };
        query(backend, &sql).map_err(|_| (500, "库已删除，应用账号清理失败"))?;
    }
    Ok(())
}
fn load_file(backend: Engine, info: &Value, input: &[u8]) -> Result<()> {
    let mysql = backend.mysql();
    use std::io::Write;
    let mut cmd = cli();
    let db = info["database"].as_str().ok_or(BAD)?;
    let login = info["login"].as_str().ok_or(BAD)?;
    let password = info["password"].as_str().ok_or(BAD)?;
    if backend.native() {
        cmd = Command::new("/usr/bin/timeout");
        cmd.args(["-k", "5", "210"]);
        if mysql {
            cmd.env("MYSQL_PWD", password).args([
                "/usr/bin/mariadb",
                "--no-defaults",
                "--binary-mode",
                "--local-infile=0",
                "--default-character-set=utf8mb4",
                "-h",
                "127.0.0.1",
                "-u",
                login,
                db,
            ]);
        } else {
            cmd.env("PGPASSWORD", password).args([
                "/usr/bin/pg_restore",
                "--no-owner",
                "--no-acl",
                "--single-transaction",
                "--exit-on-error",
                "-h",
                "127.0.0.1",
                "-U",
                login,
                "-d",
                db,
            ]);
        }
    } else if mysql {
        cmd.env("MYSQL_PWD", password).args([
            "exec",
            "-i",
            "-e",
            "MYSQL_PWD",
            MYSQL,
            "mysql",
            "--no-defaults",
            "--binary-mode",
            "--local-infile=0",
            "-h",
            "127.0.0.1",
            "-u",
            login,
            db,
        ]);
    } else {
        cmd.env("PGPASSWORD", password).args([
            "exec",
            "-i",
            "-e",
            "PGPASSWORD",
            PG,
            "pg_restore",
            "--no-owner",
            "--no-acl",
            "--single-transaction",
            "--exit-on-error",
            "-h",
            "127.0.0.1",
            "-U",
            login,
            "-d",
            db,
        ]);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ENGINE)?;
    let sent = child.stdin.take().ok_or(IO)?.write_all(input);
    if !child.wait().map_err(|_| ENGINE)?.success() || sent.is_err() {
        return Err(RESTORE);
    }
    Ok(())
}
pub fn execute(req: &Request, input: &[u8], raw: &mut Vec<u8>) -> Result<Value> {
    let backend = Engine::resolve(&req.engine)?;
    let mysql = backend.mysql();
    let records = databases(backend)?;
    if req.action == "list" {
        let mut list = vec![];
        let mut archived = vec![];
        let root = Path::new("backups").join(&req.engine);
        if root.is_dir() {
            for entry in fs::read_dir(&root).map_err(|_| IO)? {
                let entry = entry.map_err(|_| IO)?;
                if !entry.file_type().map_err(|_| IO)?.is_dir() {
                    continue;
                }
                let Some(name) = entry
                    .file_name()
                    .to_str()
                    .filter(|s| protocol::name_valid(s))
                    .map(str::to_owned)
                else {
                    continue;
                };
                if records.iter().any(|(n, _)| n == &name) {
                    continue;
                }
                let backups = copies(&entry.path())?;
                if !backups.is_empty() {
                    archived.push(json!({"name":name,"backups":backups}))
                }
            }
        }
        for (name, size) in records {
            let backups = copies(&backup_dir(&req.engine, &name))?;
            list.push(json!({"name":name,"size":size,"backups":backups}));
        }
        return Ok(
            json!({"list":list,"archived":archived,"version":query(backend,if mysql{"SELECT VERSION()"}else{"SHOW server_version"})?}),
        );
    }
    let name = req.name.as_deref().ok_or(BAD)?;
    let exists = |n: &str| records.iter().any(|(s, _)| s == n);
    if matches!(req.action.as_str(), "create" | "upload") {
        if exists(name) {
            return Err(EXISTS);
        }
        let upload = req.action == "upload";
        if upload && (input.is_empty() || (!mysql && !input.starts_with(b"PGDMP"))) {
            return Err((400, "请使用非空 SQL 或 PostgreSQL 自定义格式备份"));
        }
        if !upload && req.access.is_none() {
            create(backend, name)?;
            return Ok(Value::Null);
        }
        if identity(backend, name)?.2 {
            return Err((409, "目标账号已存在，请更换库名"));
        }
        let access = if upload {
            "schema"
        } else {
            req.access.as_deref().ok_or(BAD)?
        };
        if access == "disable" {
            return Err(BAD);
        }
        create(backend, name)?;
        let result = account(backend, name, access, false).and_then(|info| {
            if upload {
                load_file(backend, &info, input)?
            }
            Ok(info)
        });
        if result.is_err() {
            drop_database(backend, name).map_err(|_| (500, "创建失败，请检查未完成的新库和账号"))?
        }
        return result;
    }
    let dir = backup_dir(&req.engine, name);
    // The source may only exist on the old host. Only consume an archive from
    // the operator-configured encrypted vault, never a client-supplied SQL file.
    if matches!(req.action.as_str(), "migrate" | "clone") {
        let target = req.target.as_deref().ok_or(BAD)?;
        if exists(target) {
            return Err(EXISTS);
        }
        if req.action == "clone" && !exists(name) {
            return Err(MISSING);
        }
        if req.action == "migrate" && !crate::vault::ready() {
            return Err((409, "请先配置可信的加密异地存储"));
        }
        let mut nonce = [0u8; 32];
        OsRng.fill_bytes(&mut nonce);
        let scratch = PathBuf::from(format!("migration-{:x}", Sha256::digest(nonce)));
        fs::create_dir(&scratch).map_err(|_| IO)?;
        let result = (|| {
            if req.action == "clone" {
                let copy = backup(backend, &scratch, name)?;
                return restore(
                    backend,
                    &scratch,
                    copy["id"].as_str().ok_or(BROKEN)?,
                    target,
                );
            }
            let digest = req.id.as_deref().ok_or(BAD)?;
            let file = scratch.join("verified.dump");
            crate::vault::download(&file, &req.engine, name, digest).map_err(|e| (502, e))?;
            fs::write(scratch.join("verified.sha256"), digest).map_err(|_| IO)?;
            restore(backend, &scratch, "verified", target)
        })();
        if fs::remove_dir_all(&scratch).is_err() {
            eprintln!("migration temporary data cleanup failed")
        }
        return result;
    }
    if !exists(name)
        && !matches!(
            req.action.as_str(),
            "restore" | "ship" | "export" | "import" | "prune"
        )
    {
        return Err(MISSING);
    }
    match req.action.as_str() {
        "edit_cell" => cells::update(req.edit.as_ref().ok_or(BAD)?, backend, name),
        "tables" | "query" => browse(req, backend, name),
        "account" => account(
            backend,
            name,
            req.access.as_deref().ok_or(BAD)?,
            req.rotate.unwrap_or(false),
        ),
        "connection" => connection(backend, name),
        "delete" if req.target.as_deref() == Some(name) => {
            let saved = backup(backend, &dir, name)?;
            drop_database(backend, name)?;
            Ok(saved)
        }
        "download" => {
            let mut nonce = [0; 16];
            OsRng.fill_bytes(&mut nonce);
            let scratch = PathBuf::from(format!("download-{:x}", Sha256::digest(nonce)));
            fs::create_dir(&scratch).map_err(|_| IO)?;
            let result = (|| {
                let saved = backup(backend, &scratch, name)?;
                let id = saved["id"].as_str().ok_or(BROKEN)?;
                let path = scratch.join(format!("{id}.dump"));
                if fs::metadata(&path).map_err(|_| IO)?.len() > MAX_DATA as u64 {
                    return Err((413, "超过 16 MiB，请使用服务器备份"));
                }
                *raw = fs::read(path).map_err(|_| IO)?;
                Ok(json!({"size":raw.len()}))
            })();
            fs::remove_dir_all(&scratch).map_err(|_| IO)?;
            result
        }
        "export" | "ship" => {
            let id = req.id.as_deref().ok_or(BAD)?;
            let file = dir.join(format!("{id}.dump"));
            if checksum(&file)?
                != fs::read_to_string(file.with_extension("sha256")).map_err(|_| BROKEN)?
            {
                return Err(BROKEN);
            }
            crate::vault::upload(&file, &req.engine, name).map_err(|e| (502, e))?;
            Ok(Value::Null)
        }
        "import" => {
            let digest = req.id.as_deref().ok_or(BAD)?;
            fs::create_dir_all(&dir).map_err(|_| IO)?;
            let mut bytes = [0u8; 32];
            OsRng.fill_bytes(&mut bytes);
            let key = format!("{:x}", Sha256::digest(bytes));
            let temp = dir.join(format!("{key}.tmp"));
            crate::vault::download(&temp, &req.engine, name, digest).map_err(|e| (502, e))?;
            fs::write(temp.with_extension("sha256"), digest)
                .and_then(|_| fs::rename(&temp, temp.with_extension("dump")))
                .map_err(|_| IO)?;
            Ok(json!({"id":key}))
        }
        "prune" => {
            let id = req.id.as_deref().ok_or(BAD)?;
            for ext in ["dump", "sha256"] {
                match fs::remove_file(dir.join(format!("{id}.{ext}"))) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    _ => return Err(IO),
                }
            }
            Ok(Value::Null)
        }
        "backup" => backup(backend, &dir, name),
        "restore" => {
            let target = req.target.as_deref().ok_or(BAD)?;
            if exists(target) {
                return Err(EXISTS);
            }
            restore(backend, &dir, req.id.as_deref().ok_or(BAD)?, target)
        }
        _ => Err(BAD),
    }
}

fn client(backend: Engine, db: &str) -> Command {
    let mysql = backend.mysql();
    let mut cmd = backend.shell();
    if mysql {
        cmd.args([
            "--default-character-set=utf8mb4",
            "--batch",
            "--binary-mode",
            "--local-infile=0",
            db,
        ]);
    } else {
        cmd.args([
            "-XqA",
            "-v",
            "ON_ERROR_STOP=1",
            "-F",
            "\t",
            "-P",
            "footer=off",
            "-d",
            db,
        ]);
    }
    cmd
}
fn execute_sql(mut cmd: Command, sql: &str) -> Result<String> {
    use std::io::Write;
    let err = (400, "数据库拒绝操作，请检查表、字段和权限");
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ENGINE)?;
    let sent = child.stdin.take().ok_or(IO)?.write_all(sql.as_bytes());
    let mut out = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or(IO)?
        .take(65537)
        .read_to_end(&mut out);
    let status = child.wait().map_err(|_| ENGINE)?;
    if out.len() > 65536 {
        return Err((400, "结果超过 64 KiB，请减少字段或行数"));
    }
    if sent.is_err() || read.is_err() || !status.success() {
        return Err(err);
    }
    let text = String::from_utf8_lossy(&out);
    Ok(text.strip_suffix('\n').unwrap_or(&text).to_owned())
}
#[path = "cells.rs"]
mod cells;
fn browse(req: &Request, backend: Engine, name: &str) -> Result<Value> {
    let mysql = backend.mysql();
    let db = format!("ag_{name}");
    let sql = if mysql {
        "SELECT table_name FROM information_schema.tables WHERE table_schema=DATABASE() AND table_type='BASE TABLE' AND table_name REGEXP '^[a-zA-Z_][a-zA-Z0-9_]*$' ORDER BY 1 LIMIT 500;"
    } else {
        "SELECT table_name FROM information_schema.tables WHERE table_schema='public' AND table_type='BASE TABLE' AND table_name ~ '^[a-zA-Z_][a-zA-Z0-9_]*$' ORDER BY 1 LIMIT 500;"
    };
    let list = execute_sql(client(backend, &db), sql)?;
    let tables = list
        .lines()
        .skip(1)
        .filter(|s| select::identifier(s))
        .collect::<Vec<_>>();
    if req.action == "tables" {
        return Ok(json!({"tables":tables}));
    }
    let (table, stmt) = select::compile(req.sql.as_deref().ok_or(BAD)?, mysql, !mysql)
        .ok_or((400, "仅支持单表 SELECT，最多 100 行"))?;
    if !tables.contains(&table.as_str()) {
        return Err((400, "请选择当前库中的表"));
    }
    let prefix = if backend == Engine::Maria {
        "SET SESSION max_statement_time=5; START TRANSACTION READ ONLY;"
    } else if mysql {
        "SET SESSION max_execution_time=5000; START TRANSACTION READ ONLY;"
    } else {
        "BEGIN READ ONLY; SET LOCAL statement_timeout=5000; SET LOCAL search_path=pg_catalog;"
    };
    let mut command = client(backend, &db);
    if !mysql {
        command.arg("--csv");
    }
    let output = execute_sql(command, &format!("{prefix} {stmt}; ROLLBACK;\n"))?;
    let fields = if stmt.starts_with("SELECT * FROM ") {
        cells::metadata(backend, name, &table).ok()
    } else {
        None
    };
    Ok(json!({"output":output,"csv":!mysql,"table":table,"fields":fields}))
}
fn account(backend: Engine, name: &str, access: &str, rotate: bool) -> Result<Value> {
    let mysql = backend.mysql();
    let mut info = connection(backend, name)?;
    let db = info["database"].as_str().ok_or(BAD)?;
    let login = info["login"].as_str().ok_or(BAD)?;
    let fresh = info["exists"] != true;
    let disable = access == "disable";
    if disable && fresh {
        return Err(MISSING);
    }
    let change = (fresh || rotate) && !disable;
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    let password = format!("Ag!7{:x}", Sha256::digest(bytes));
    let rights = match access {
        "schema" if mysql => "ALL PRIVILEGES",
        "schema" | "write" => "SELECT,INSERT,UPDATE,DELETE",
        _ => "SELECT",
    };
    let sql = if mysql {
        let principal = if backend.native() {
            format!("'{login}'@'127.0.0.1'")
        } else {
            format!("'{login}'@'%'")
        };
        let create = if fresh && backend.native() {
            format!("CREATE USER {principal} ACCOUNT LOCK; REPLACE INTO armguard_meta.accounts VALUES ('{login}','{db}');")
        } else if fresh {
            format!("CREATE USER {principal} ACCOUNT LOCK ATTRIBUTE '{{\"armguard\":\"{db}\"}}';")
        } else {
            String::new()
        };
        let escaped = if backend.native() || query(backend, "SELECT @@partial_revokes")? == "0" {
            db.replace('_', "\\_")
        } else {
            db.to_string()
        };
        let enable = if disable {
            String::new()
        } else {
            let reset = if change {
                format!("IDENTIFIED BY '{password}'")
            } else {
                String::new()
            };
            format!("GRANT {rights} ON `{escaped}`.* TO {principal}; ALTER USER {principal} {reset} ACCOUNT UNLOCK;")
        };
        format!("{create} ALTER USER {principal} ACCOUNT LOCK; REVOKE ALL PRIVILEGES, GRANT OPTION FROM {principal}; {enable}")
    } else {
        let reset = if change {
            format!("PASSWORD '{password}'")
        } else {
            String::new()
        };
        let usage = if access == "schema" {
            "USAGE,CREATE"
        } else {
            "USAGE"
        };
        let reassign = if !fresh && access != "schema" && backend.native() {
            format!(r#"REASSIGN OWNED BY {login} TO "ag-ops";"#)
        } else if !fresh && access != "schema" {
            format!("REASSIGN OWNED BY {login} TO pg_database_owner;")
        } else {
            String::new()
        };
        let create = if fresh && backend.native() {
            format!(
                r#"CREATE ROLE {login} NOLOGIN; GRANT {login} TO "ag-ops" WITH INHERIT TRUE, SET TRUE; COMMENT ON ROLE {login} IS 'armguard:{db}';"#
            )
        } else if fresh {
            format!("CREATE ROLE {login} NOLOGIN; COMMENT ON ROLE {login} IS 'armguard:{db}';")
        } else {
            String::new()
        };
        let sequences = if matches!(access, "write" | "schema") {
            format!("GRANT USAGE ON ALL SEQUENCES IN SCHEMA public TO {login}; ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT USAGE ON SEQUENCES TO {login};")
        } else {
            String::new()
        };
        let enable = if disable {
            String::new()
        } else {
            format!("GRANT CONNECT ON DATABASE {db} TO {login}; GRANT {usage} ON SCHEMA public TO {login}; GRANT {rights} ON ALL TABLES IN SCHEMA public TO {login}; ALTER DEFAULT PRIVILEGES IN SCHEMA public GRANT {rights} ON TABLES TO {login}; {sequences} ALTER ROLE {login} LOGIN {reset};")
        };
        format!("BEGIN; {create} ALTER ROLE {login} NOLOGIN; {reassign} REVOKE CONNECT ON DATABASE {db} FROM {login}; REVOKE ALL ON SCHEMA public FROM {login}; REVOKE ALL ON ALL TABLES IN SCHEMA public FROM {login}; REVOKE ALL ON ALL SEQUENCES IN SCHEMA public FROM {login}; ALTER DEFAULT PRIVILEGES IN SCHEMA public REVOKE ALL ON TABLES FROM {login}; ALTER DEFAULT PRIVILEGES IN SCHEMA public REVOKE ALL ON SEQUENCES FROM {login}; {enable} COMMIT;")
    };
    execute_sql(client(backend, &db), &(sql + "\n"))?;
    info["password"] = json!(change.then_some(password));
    info["exists"] = json!(true);
    info["access"] = json!(access);
    Ok(info)
}
