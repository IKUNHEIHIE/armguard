use super::*;
const SYS: &str = "/etc/systemd/system";
const SERVICE: Failure = (502, "systemd 操作失败，请检查服务状态和日志");
fn ctl(args: &[&str]) -> Result<()> {
    command("/usr/bin/systemctl", args, &[], "16")
        .map(|_| ())
        .map_err(|_| SERVICE)
}
fn property(unit: &str, name: &str) -> String {
    output("/usr/bin/systemctl", &["show", unit, "-p", name, "--value"])
}
fn valid_unit(u: &str) -> bool {
    (u == "xray.service"
        || u == UNIT
        || u.starts_with("xray@") && u.ends_with(".service") && u != "xray@.service")
        && u.len() < 100
        && u.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"@._-".contains(&b))
}
fn safe_arg(v: &str) -> bool {
    !v.is_empty()
        && !v.contains("..")
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_@./-".contains(&b))
}
fn units() -> Result<std::collections::BTreeSet<String>> {
    let mut units = std::collections::BTreeSet::new();
    // With name filters systemctl list-unit-files exits 1 on a clean host.
    // Filter locally so a genuine systemd failure still fails discovery.
    for kind in ["list-unit-files", "list-units"] {
        let lines = command(
            "/usr/bin/systemctl",
            &[
                kind,
                "--plain",
                "--no-legend",
                "--all",
                "--no-pager",
                "--type=service",
            ],
            &[],
            "6",
        )
        .map_err(|_| SERVICE)?;
        for l in String::from_utf8_lossy(&lines).lines() {
            if let Some(u) = l.split_whitespace().next().filter(|u| valid_unit(u)) {
                units.insert(u.to_owned());
            }
        }
    }
    Ok(units)
}
pub fn inventory() -> Result<Value> {
    let units = units()?;
    let mut list = vec![];
    for u in units.iter().take(32) {
        let path = Path::new(ROOT).join(u);
        let active = property(u, "ActiveState");
        let managed = path.join("managed").is_file();
        let detected = Instance::load(u);
        let reason = detected.as_ref().err().map(|e| e.1);
        let details = detected.ok();
        list.push(json!({"unit":u,"active":active=="active","managed":managed,
 "reason":reason,"supported":details.is_some(),"version":details.as_ref().map(|i|i.version.as_str()),
 "count":details.as_ref().map(|i|nodes::all(&i.plan).len())}));
    }
    let external = [
        "/usr/local/bin/xray",
        "/usr/bin/xray",
        "/usr/local/x-ui/bin/xray-linux-amd64",
        "/usr/local/x-ui/bin/xray-linux-arm64",
    ]
    .iter()
    .any(|p| Path::new(p).is_file());
    let known_pids: Vec<_> = units.iter().map(|u| property(u, "MainPID")).collect();
    let other = fs::read_dir("/proc")
        .map_err(err)?
        .flatten()
        .filter(|e| !known_pids.iter().any(|pid| e.file_name() == pid.as_str()))
        .filter_map(|e| fs::read_link(e.path().join("exe")).ok())
        .any(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("xray"))
        });
    Ok(
        json!({"enabled":true,"instances":list,"external":other||list.is_empty()&&external,"arch":std::env::consts::ARCH,"more":units.len()>32}),
    )
}
#[derive(Clone, Deserialize, Serialize)]
pub struct Plan {
    pub files: BTreeMap<String, String>,
    pub meta: Value,
    pub bin: String,
}
impl Plan {
    pub fn json(&self, path: &str) -> Result<Value> {
        serde_json::from_str(self.files.get(path).ok_or(STALE)?).map_err(|_| UNSAFE)
    }
    pub fn put(&mut self, path: &str, v: &Value) -> Result<()> {
        let b = serde_json::to_string_pretty(v).map_err(|_| INVALID)?;
        if b.len() > LIMIT as usize {
            return Err(INVALID);
        }
        *self.files.get_mut(path).ok_or(STALE)? = b;
        Ok(())
    }
}
pub struct Instance {
    pub unit: String,
    pub user: String,
    pub group: String,
    pub gid: u32,
    pub version: String,
    pub home: PathBuf,
    pub active: bool,
    pub boot: bool,
    pub plan: Plan,
    args: Vec<String>,
    working: String,
    original: String,
    identity: String,
}
fn parsed(unit: &str, exec: &str) -> Result<(String, Vec<String>, Vec<String>)> {
    let line = exec
        .split_once("argv[]=")
        .and_then(|(_, v)| v.split_once(" ;"))
        .ok_or(UNSAFE)?
        .0;
    let mut it = line.split_whitespace();
    let bin = it.next().ok_or(UNSAFE)?;
    if !safe_arg(bin)
        || !matches!(bin, "/usr/local/bin/xray" | "/usr/bin/xray")
            && !bin.starts_with(&format!("{OPT}/{unit}/xray-"))
        || !trusted(Path::new(bin))
    {
        return Err(UNSAFE);
    }
    let mut args: Vec<String> = it
        .flat_map(|arg| arg.splitn(2, '='))
        .map(str::to_owned)
        .collect();
    if args.first().is_some_and(|v| v == "run") {
        args.remove(0);
    }
    if args.len() % 2 != 0 || args.is_empty() || args.len() > 32 {
        return Err(UNSAFE);
    }
    let mut paths = vec![];
    for pair in args.chunks(2) {
        let p = Path::new(&pair[1]);
        if !safe_arg(&pair[1])
            || !(p.starts_with("/usr/local/etc/xray")
                || p.starts_with("/etc/xray")
                || p.starts_with(ETC))
            || !trusted(p)
        {
            return Err(UNSAFE);
        }
        match pair[0].as_str() {
            "-config" | "-c" if p.extension().is_some_and(|v| v == "json") => {
                paths.push(pair[1].clone())
            }
            "-confdir" => {
                let mut group = vec![];
                for file in fs::read_dir(p).map_err(err)? {
                    let f = file.map_err(err)?.path();
                    if f.extension().is_some_and(|v| v == "json") {
                        group.push(strpath(&f)?.to_owned());
                    } else if f.extension().is_some_and(|v| {
                        matches!(v.to_str(), Some("toml" | "yaml" | "yml" | "jsonc"))
                    }) {
                        return Err(UNSAFE);
                    }
                }
                group.sort();
                paths.extend(group);
            }
            _ => return Err(UNSAFE),
        }
    }
    if paths.is_empty() || paths.len() > 64 {
        return Err(UNSAFE);
    }
    Ok((bin.into(), args, paths))
}
fn credentials(user: &str, group: &str) -> Result<u32> {
    if !safe_arg(user) || !safe_arg(group) || user.starts_with('-') || group.starts_with('-') {
        return Err(UNSAFE);
    }
    let g = output("/usr/bin/getent", &["group", group]);
    g.split(':')
        .nth(2)
        .and_then(|v| v.parse().ok())
        .ok_or(UNSAFE)
}
fn process_matches(pid: &str, bin: &str) -> bool {
    if pid == "0" || pid.is_empty() || !pid.bytes().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let Ok(exe) = fs::read_link(format!("/proc/{pid}/exe")) else {
        return false;
    };
    if exe == Path::new(bin) {
        return true;
    }
    // With Linux binfmt_misc, /proc/exe is the registered interpreter. Require
    // the actual guest binary as argv[1] and a live mapping of its exact inode.
    if std::env::consts::ARCH != "aarch64"
        || exe != Path::new("/usr/bin/qemu-aarch64-static")
        || !trusted(&exe)
    {
        return false;
    }
    let Ok(args) = fs::read(format!("/proc/{pid}/cmdline")) else {
        return false;
    };
    if args.split(|b| *b == 0).nth(1) != Some(bin.as_bytes()) {
        return false;
    }
    let Ok(meta) = fs::metadata(bin) else {
        return false;
    };
    fs::read_to_string(format!("/proc/{pid}/maps")).is_ok_and(|maps| {
        maps.lines().any(|line| {
            line.ends_with(&format!(" {bin}"))
                && line.split_whitespace().nth(4).and_then(|v| v.parse().ok()) == Some(meta.ino())
        })
    })
}
impl Instance {
    pub fn load(unit: &str) -> Result<Self> {
        if !valid_unit(unit) {
            return Err(INVALID);
        }
        let dump=output("/usr/bin/systemctl",&["show",unit,"--property=ExecStart,ExecStartPre,User,Group,WorkingDirectory,ActiveState,UnitFileState,MainPID,FragmentPath"]);
        let m: BTreeMap<_, _> = dump.lines().filter_map(|l| l.split_once('=')).collect();
        let prop = |n: &str| m.get(n).copied().unwrap_or_default();
        if !prop("ExecStartPre").is_empty() || !trusted(Path::new(prop("FragmentPath"))) {
            return Err(UNSAFE);
        }
        let (bin, args, paths) = parsed(unit, prop("ExecStart")).map_err(|_| {
            (
                409,
                "无法确认 Xray 启动路径或 JSON 配置目录。请核对 systemd 的 ExecStart 和目录所有者",
            )
        })?;
        let user = if prop("User").is_empty() {
            "root"
        } else {
            prop("User")
        };
        let group = if prop("Group").is_empty() {
            output("/usr/bin/id", &["-gn", "--", user])
        } else {
            prop("Group").to_owned()
        };
        let gid = credentials(user, &group)?;
        let active = prop("ActiveState") == "active";
        if active && !process_matches(prop("MainPID"), &bin) {
            return Err((409, "运行中的内核和服务定义不一致，请检查原服务后重新检测"));
        }
        let mut files = BTreeMap::new();
        let mut size = 0;
        let mut tags = std::collections::BTreeSet::new();
        let mut permissions = Vec::new();
        for p in paths {
            let md = fs::symlink_metadata(&p).map_err(err)?;
            size += md.len();
            if !safe_arg(&p)
                || !md.is_file()
                || !trusted(Path::new(&p))
                || size > LIMIT
                || files.contains_key(&p)
            {
                return Err(UNSAFE);
            }
            permissions.push((md.gid(), md.mode()));
            let raw = fs::read_to_string(&p).map_err(err)?;
            let v: Value = serde_json::from_str(&raw)
                .map_err(|_| (409, "当前文件不是严格 JSON，请先备份并处理注释或语法错误"))?;
            if json_has_duplicate_keys(&raw) {
                return Err((409, "配置中存在重复字段，请先消除歧义"));
            }
            if !v.is_object() || v.get("inbounds").is_some_and(|i| !i.is_array()) {
                return Err(UNSAFE);
            }
            for inbound in arr(&v["inbounds"]) {
                if !inbound.is_object() || s(&inbound["protocol"]).is_empty() {
                    return Err(UNSAFE);
                }
                let tag = s(&inbound["tag"]);
                if !tag.is_empty() && !tags.insert(tag.to_owned()) {
                    return Err(UNSAFE);
                }
            }
            files.insert(p, raw);
        }
        let home = Path::new(ROOT).join(unit);
        let meta = if home.join("metadata").exists() {
            serde_json::from_slice(&fs::read(home.join("metadata")).map_err(err)?)
                .map_err(|_| IO)?
        } else {
            json!({"disabled":[],"nodes":{}})
        };
        let plan = Plan {
            bin: bin.clone(),
            files,
            meta,
        };
        let original = fs::read_to_string(home.join("original")).unwrap_or_else(|_| bin.clone());
        let working = prop("WorkingDirectory").to_string();
        let md = fs::metadata(&bin).map_err(err)?;
        let identity = format!(
            "{unit}:{user}:{group}:{args:?}:{working}:{permissions:?}:{}:{}",
            md.ino(),
            md.mtime()
        );
        let version = output(
            "/usr/bin/systemd-run",
            &[
                "--wait",
                "--pipe",
                "--quiet",
                "--collect",
                "-p",
                "User=nobody",
                "-p",
                "NoNewPrivileges=yes",
                "-p",
                "ProtectSystem=strict",
                "-p",
                "RuntimeMaxSec=4",
                "--setenv=GOMAXPROCS=2",
                "--",
                &bin,
                "version",
            ],
        )
        .split_whitespace()
        .nth(1)
        .filter(|v| {
            v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
        })
        .unwrap_or("未知")
        .to_string();
        Ok(Self {
            unit: unit.into(),
            user: user.into(),
            group,
            gid,
            home,
            version,
            active,
            boot: prop("UnitFileState") == "enabled",
            plan,
            args,
            working,
            original,
            identity,
        })
    }
    pub fn rev(&self) -> String {
        hash(&serde_json::to_vec(&(&self.identity, &self.plan)).unwrap_or_default())
    }
    pub fn managed(&self) -> bool {
        self.home.join("managed").exists()
    }
    fn snapshot(&self, name: &str) -> Result<()> {
        store(&self.home.join(name), &self.plan)
    }
    pub fn inspect(&self) -> Result<Value> {
        let rows = nodes::summary(self)?;
        let previous = fs::read(self.home.join("version"))
            .ok()
            .and_then(|data| serde_json::from_slice::<Plan>(&data).ok())
            .and_then(|old| {
                if !trusted(Path::new(&old.bin)) || old.bin == self.plan.bin {
                    return None;
                }
                Path::new(&old.bin)
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
            });
        let port = nodes::free_port(&self.plan);
        let checked = fs::read_to_string(self.home.join("checked"))
            .ok()
            .is_some_and(|r| r == self.rev());
        Ok(
            json!({"address":certs::public_address(),"checked":checked,"unit":self.unit,"version":self.version,"managed":self.managed(),"active":self.active,"boot":self.boot,
 "user":self.user,"binary":self.plan.bin,"files":self.plan.files.keys().collect::<Vec<_>>(),"revision":self.rev(),"nodes":rows,"port":port,
 "renewError":self.home.join("renew-error").exists(),"pinned":self.home.join("pin").exists(),"restore":(["previous","backup","initial","version"].iter().filter(|p|self.home.join(p).is_file()).collect::<Vec<_>>()),
 "previousBinary":previous,"owned":self.unit==UNIT,"external":!self.plan.bin.starts_with(OPT)}),
        )
    }
    fn independent(&self) -> Result<()> {
        let known = units()?;
        if known.len() > 32 {
            return Err(UNSAFE);
        }
        for peer in known.iter().filter(|u| **u != self.unit) {
            if let Ok((_, _, paths)) = parsed(peer, &property(peer, "ExecStart")) {
                if paths.iter().any(|path| self.plan.files.contains_key(path)) {
                    return Err((409, "该配置由多个实例共享，请先为每个实例指定独立配置文件"));
                }
            }
        }
        Ok(())
    }
    pub fn adopt(&self) -> Result<Value> {
        if self.managed() {
            return self.inspect();
        }
        mkdir(&self.home, 0o700)?;
        self.independent()?;
        self.validate(&self.plan)?;
        if !self.home.join("initial").is_file() {
            self.snapshot("initial")?;
        }
        save(
            &self.home.join("original"),
            self.original.as_bytes(),
            0o600,
            0,
        )?;
        save(&self.home.join("checked"), self.rev().as_bytes(), 0o600, 0)?;
        store(&self.home.join("managed"), &true)?;
        self.inspect()
    }
    pub fn detach(&self) -> Result<Value> {
        if self.managed() {
            fs::remove_file(self.home.join("managed")).map_err(err)?;
        }
        Ok(json!({}))
    }

    pub fn validate(&self, p: &Plan) -> Result<()> {
        if !p.files.keys().eq(self.plan.files.keys())
            || !trusted(Path::new(&p.bin))
            || !(p.bin == self.original || p.bin.starts_with(&format!("{OPT}/{}/xray-", self.unit)))
        {
            return Err(UNSAFE);
        }
        let temp = PathBuf::from(format!("/run/agxr-{}", revision()?));
        mkdir(&temp, 0o711)?;
        let result = (|| {
            let mut cmd = Command::new("/usr/bin/timeout");
            // The admin socket may lack CAP_SETUID. Let the service manager run
            // the candidate as the real service account, with read-only mounts.
            cmd.args([
                "-k",
                "2",
                "16",
                "/usr/bin/systemd-run",
                "--wait",
                "--pipe",
                "--quiet",
                "--collect",
                "-p",
                "NoNewPrivileges=yes",
                "-p",
                "ProtectSystem=strict",
                "-p",
                "RuntimeMaxSec=12",
                "-p",
                "MemoryMax=96M",
                "--setenv=GOMAXPROCS=2",
                "-p",
                &format!("User={}", self.user),
                "-p",
                &format!("Group={}", self.group),
            ]);
            if !self.working.is_empty() {
                cmd.arg(format!("--working-directory={}", self.working));
            }
            cmd.args(["--", &p.bin, "run", "-test"]);
            let mut total = 0;
            let mut ordered = vec![];
            for a in self.args.chunks(2) {
                for (path, text) in &p.files {
                    if (a[0] == "-confdir" && Path::new(path).parent() == Some(Path::new(&a[1])))
                        || path == &a[1]
                    {
                        total += text.len();
                        if total > LIMIT as usize {
                            return Err(INVALID);
                        }
                        let path = temp.join(format!("{}.json", ordered.len()));
                        save(&path, text.as_bytes(), 0o640, self.gid)?;
                        cmd.arg("-config").arg(&path);
                        ordered.push(path);
                    }
                }
            }
            if ordered.len() != p.files.len()
                || !cmd
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .stdout(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
            {
                return Err(CHECK);
            }
            Ok(())
        })();
        let _ = fs::remove_dir_all(&temp);
        result
    }
    fn apply(&self, p: &Plan, force: bool) -> Result<()> {
        for (path, data) in &p.files {
            if force || self.plan.files.get(path) != Some(data) {
                let f = Path::new(path);
                if !trusted(f) {
                    return Err(UNSAFE);
                }
                let m = f.metadata().map_err(err)?;
                save(f, data.as_bytes(), m.mode() & 0o777, m.gid())?;
            }
        }
        store(&self.home.join("metadata"), &p.meta)?;
        let dir = PathBuf::from(format!("{SYS}/{}.d", self.unit));
        let dropin = dir.join("99-armguard-xray.conf");
        if force || p.bin != self.plan.bin {
            if dropin.exists()
                && !fs::read_to_string(&dropin)
                    .is_ok_and(|v| v.starts_with("# Managed by ArmGuard Xray\n"))
            {
                return Err(UNSAFE);
            }
            if p.bin == self.original {
                if dropin.exists() {
                    fs::remove_file(dropin).map_err(err)?;
                }
            } else {
                mkdir(&dir, 0o755)?;
                let data = format!(
                    "# Managed by ArmGuard Xray\n[Service]\nExecStart=\nExecStart={} run {}\n",
                    p.bin,
                    self.args.join(" ")
                );
                save(&dropin, data.as_bytes(), 0o644, 0)?;
            }
            ctl(&["daemon-reload"])?;
        }
        Ok(())
    }
    fn start(&self, action: &str) -> Result<()> {
        // An explicit edit burst can hit systemd's rate limit. Retry once only
        // for that reason so an otherwise valid rollback can still restart.
        match ctl(&[action, &self.unit]) {
            Err(_) if property(&self.unit, "Result") == "start-limit-hit" => {
                ctl(&["reset-failed", &self.unit])?;
                ctl(&["start", &self.unit])
            }
            result => result,
        }
    }
    fn running(&self, p: &Plan) -> bool {
        for _ in 0..14 {
            std::thread::sleep(Duration::from_millis(160));
            let pid = property(&self.unit, "MainPID");
            if process_matches(&pid, &p.bin) && nodes::listening(p, &pid) {
                return true;
            }
        }
        false
    }
    // Clean up only ArmGuard-written files recorded by this instance. Unknown
    // files are never considered candidates, even in the private core folder.
    fn collect_unused(&self, active: &Plan, candidate: &str) -> Result<()> {
        let mut protected = vec![active.bin.clone(), self.original.clone()];
        for slot in ["initial", "previous", "version", "backup"] {
            let path = self.home.join(slot);
            if !path.is_file() {
                continue;
            }
            let snap: Plan =
                serde_json::from_slice(&fs::read(path).map_err(err)?).map_err(|_| IO)?;
            protected.push(snap.bin);
        }
        let dir = Path::new(OPT).join(&self.unit);
        if !trusted(&dir) {
            return Ok(());
        }
        let history = self.home.join("downloads");
        let mut names: Vec<String> = if history.exists() {
            serde_json::from_slice(&fs::read(&history).map_err(err)?).map_err(|_| IO)?
        } else {
            vec![]
        };
        for item in [self.plan.bin.as_str(), active.bin.as_str(), candidate] {
            if Path::new(item).parent() == Some(dir.as_path()) && !names.iter().any(|n| n == item) {
                names.push(item.to_owned());
            }
        }
        names.retain(|file| {
            let p = Path::new(file);
            protected.contains(file)
                || p.parent() != Some(dir.as_path())
                || !trusted(p)
                || fs::remove_file(p).is_err()
        });
        store(&history, &names)
    }
    pub fn commit(&self, p: Plan, start: bool) -> Result<Value> {
        self.independent()?;
        self.validate(&p)?;
        let before = Self::load(&self.unit)?;
        if before.rev() != self.rev() || before.active != self.active {
            return Err(STALE);
        }
        if p.bin != self.plan.bin && self.home.join("pin").exists() {
            return Err((409, "请先取消版本锁定"));
        }
        self.snapshot("previous")?;
        let run = self.active || start;
        let changed = p.bin != self.plan.bin || p.files != self.plan.files;
        let result = (|| {
            self.apply(&p, false)?;
            if run && (changed || !self.active) {
                self.start("restart")?;
                if !self.running(&p) || !certs::live_matches(&self.plan, &p) {
                    return Err(FAIL);
                }
            }
            let current = Self::load(&self.unit)?;
            if current.plan.bin != p.bin {
                return Err(FAIL);
            }
            save(
                &self.home.join("checked"),
                current.rev().as_bytes(),
                0o600,
                0,
            )?;
            if self.plan.bin != p.bin {
                self.snapshot("version")?
            }
            current.inspect()
        })();
        if result.is_err() {
            if self.apply(&self.plan, true).is_err()
                || (self.active && (self.start("restart").is_err() || !self.running(&self.plan)))
                || (!self.active && ctl(&["stop", &self.unit]).is_err())
            {
                return Err((500, "回退未完成，请核对系统服务与 previous 备份"));
            }
            return Err(FAIL);
        }
        if self.plan.bin != p.bin {
            let _ = self.collect_unused(&p, &p.bin);
        }
        result
    }
    pub fn maintain(&self, action: &str, d: &Value) -> Result<Value> {
        match action {
            "install" => {
                if self.home.join("pin").exists() {
                    return Err((409, "请先取消版本锁定"));
                }
                if !self.plan.bin.starts_with(OPT) && d["migrate"] != true {
                    return Err((409, "请确认将内核切换到面板管理，原二进制会保留"));
                }
                let mut p = self.plan.clone();
                p.bin = releases::download(d, &self.unit)?;
                let selected = p.bin.clone();
                let result = self.commit(p, false);
                if result.is_err() && selected != self.plan.bin {
                    // Never touch an active or a referenced backup after a failed switch.
                    if let Ok(current) = Self::load(&self.unit) {
                        let _ = current.collect_unused(&current.plan, &selected);
                    }
                }
                return result;
            }
            "pin" => {
                if d["on"] == true {
                    store(&self.home.join("pin"), &true)?
                } else if self.home.join("pin").exists() {
                    fs::remove_file(self.home.join("pin")).map_err(err)?;
                }
            }
            "restore" => {
                let name = s(&d["slot"]);
                if !matches!(name, "initial" | "backup" | "previous" | "version") {
                    return Err(INVALID);
                }
                let p: Plan = serde_json::from_slice(&fs::read(self.home.join(name)).map_err(err)?)
                    .map_err(|_| IO)?;
                return self.commit(p, false);
            }
            "validate" => {
                self.validate(&self.plan)?;
                save(&self.home.join("checked"), self.rev().as_bytes(), 0o600, 0)?;
            }
            "backup" => self.snapshot("backup")?,
            "boot" => ctl(&[
                if d["on"] == true { "enable" } else { "disable" },
                &self.unit,
            ])?,
            "stop" => ctl(&["stop", &self.unit])?,
            "start" | "restart" => {
                self.validate(&self.plan)?;
                self.start(action)?;
                if !self.running(&self.plan) {
                    return Err((502, "服务未正常监听，请检查日志"));
                }
            }
            "uninstall" | "purge" => {
                if self.unit != UNIT || self.active || s(&d["confirm"]) != self.unit {
                    return Err((409, "只能卸载已停止的面板原生实例，请先停止服务"));
                }
                let unit = Path::new(SYS).join(UNIT);
                if !fs::read_to_string(&unit)
                    .map_err(err)?
                    .starts_with("# ArmGuard Xray\n")
                {
                    return Err(UNSAFE);
                }
                ctl(&["disable", UNIT])?;
                let override_file = PathBuf::from(format!("{SYS}/{UNIT}.d/99-armguard-xray.conf"));
                if override_file.exists() {
                    fs::remove_file(override_file).map_err(err)?;
                }
                fs::remove_file(unit).map_err(err)?;
                ctl(&["daemon-reload"])?;
                fs::remove_dir_all(Path::new(OPT).join(UNIT)).map_err(err)?;
                if action == "purge" {
                    let dir = Path::new(ETC).join(UNIT);
                    if dir.exists() {
                        fs::remove_dir_all(dir).map_err(err)?;
                    }
                    fs::remove_file(Path::new(ETC).join("config.json")).map_err(err)?;
                    fs::remove_dir_all(&self.home).map_err(err)?;
                } else {
                    self.detach()?;
                }
                return Ok(json!({}));
            }
            _ => return Err(INVALID),
        }
        Self::load(&self.unit)?.inspect()
    }
}
pub fn fresh(d: &Value) -> Result<Value> {
    let inv = inventory()?;
    if !arr(&inv["instances"]).is_empty() || inv["external"] == true {
        return Err((409, "已有 Xray 安装，请先检查现有服务，避免重复安装"));
    }
    let unit = Path::new(SYS).join(UNIT);
    if unit.exists() || Path::new(&format!("{SYS}/{UNIT}.d/99-armguard-xray.conf")).exists() {
        return Err(UNSAFE);
    }
    let bin = releases::download(d, UNIT)?;
    command(
        "/usr/bin/systemd-sysusers",
        &["-"],
        b"u ag-xray - \"ArmGuard Xray\" /nonexistent\n",
        "8",
    )?;
    let gid = credentials("ag-xray", "ag-xray")?;
    mkdir(Path::new(ETC), 0o711)?;
    let conf = Path::new(ETC).join("config.json");
    if !conf.exists() {
        save(&conf,br#"{"log":{"loglevel":"warning"},"inbounds":[],"outbounds":[{"protocol":"freedom","tag":"direct"}]}"#,0o640,gid)?;
    }
    let data=format!("# ArmGuard Xray\n[Unit]\nDescription=ArmGuard Xray\nAfter=network.target\n[Service]\nUser=ag-xray\nGroup=ag-xray\nExecStart={bin} run -config {ETC}/config.json\nRestart=on-failure\nRestartSec=5\nNoNewPrivileges=yes\nAmbientCapabilities=CAP_NET_BIND_SERVICE\nCapabilityBoundingSet=CAP_NET_BIND_SERVICE\nProtectSystem=strict\nProtectHome=yes\nPrivateTmp=yes\n[Install]\nWantedBy=multi-user.target\n");
    save(&unit, data.as_bytes(), 0o644, 0)?;
    let result = (|| {
        ctl(&["daemon-reload"])?;
        let inst = Instance::load(UNIT)?;
        // Reinstalling retains user configuration. Snapshots referencing removed
        // binaries need to be checked against the newly installed core.
        for slot in ["backup", "previous", "initial", "version"] {
            let path = inst.home.join(slot);
            if !path.is_file() {
                continue;
            }
            let mut snap: Plan =
                serde_json::from_slice(&fs::read(&path).map_err(err)?).map_err(|_| IO)?;
            if !Path::new(&snap.bin).exists() {
                snap.bin = bin.clone();
                store(&path, &snap)?
            }
        }
        mkdir(&inst.home, 0o700)?;
        save(&inst.home.join("original"), bin.as_bytes(), 0o600, 0)?;
        let inst = Instance::load(UNIT)?;
        inst.adopt()?;
        ctl(&["enable", UNIT])?;
        Instance::load(UNIT)?.inspect()
    })();
    if result.is_err() {
        let _ = ctl(&["disable", UNIT]);
        let _ = fs::remove_file(unit);
        let _ = ctl(&["daemon-reload"]);
    }
    result
}
pub fn logs(inst: &Instance) -> Result<Value> {
    // Journal messages may include client addresses, credentials and configuration.
    // Expose only a timestamp, severity and a safe fixed category.
    let raw = output(
        "/usr/bin/journalctl",
        &[
            "-u",
            &inst.unit,
            "--no-pager",
            "-n",
            "60",
            "-o",
            "json",
            "--output-fields=MESSAGE,PRIORITY",
        ],
    );
    let lines: Vec<_> = raw
        .lines()
        .rev()
        .filter_map(|l| {
            let row: Value = serde_json::from_str(l).ok()?;
            let m = s(&row["MESSAGE"]).to_lowercase();
            let label = if m.contains("address already in use") {
                "端口已被占用"
            } else if m.contains("permission denied") {
                "文件或监听权限不足"
            } else if m.contains("certificat") {
                "证书相关事件"
            } else if m.contains("failed") || m.contains("error") {
                "运行错误"
            } else if m.contains("started") {
                "服务已启动"
            } else if m.contains("stop") {
                "服务停止"
            } else if m.contains("accepted") {
                "收到连接"
            } else {
                "服务事件"
            };
            let time = s(&row["__REALTIME_TIMESTAMP"]).parse::<u64>().ok()? / 1000;
            Some(json!({"time":time,"message":label,"level":row["PRIORITY"]}))
        })
        .collect();
    Ok(json!(lines))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_is_restricted_to_known_units() {
        for u in ["xray.service", "xray@demo.service", UNIT] {
            assert!(valid_unit(u));
        }
        for u in [
            "xray@.service",
            "xray@../../etc.service",
            "xray-panel.service",
            "ssh.service",
            "-h",
        ] {
            assert!(!valid_unit(u));
        }
        assert!(parsed(
            "xray.service",
            "{ argv[]=/tmp/xray run -config /etc/xray/config.json ; }"
        )
        .is_err());
    }
}

// serde_json::Value keeps the last value for duplicate object keys. Check
// already parsed source text before allowing a round-trip through the editor.
fn json_has_duplicate_keys(input: &str) -> bool {
    let mut objects: Vec<std::collections::BTreeSet<String>> = Vec::new();
    let mut chars = input.char_indices();
    while let Some((offset, ch)) = chars.next() {
        match ch {
            '{' => objects.push(Default::default()),
            '}' => {
                objects.pop();
            }
            '"' => {
                while let Some((end, c)) = chars.next() {
                    if c == '\\' {
                        chars.next();
                        continue;
                    }
                    if c == '"' {
                        if input[end + 1..].trim_start().starts_with(':') {
                            let Ok(key) = serde_json::from_str::<String>(&input[offset..=end])
                            else {
                                return true;
                            };
                            if !objects.last_mut().is_some_and(|keys| keys.insert(key)) {
                                return true;
                            }
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    false
}
#[test]
fn duplicate_check_preserves_distinct_nested_fields() {
    assert!(json_has_duplicate_keys(r#"{"id":1,"\u0069d":2}"#));
    assert!(!json_has_duplicate_keys(
        r#"{"id":"{}\"","other":[{"id":2},{"id":3}]}"#
    ));
}
