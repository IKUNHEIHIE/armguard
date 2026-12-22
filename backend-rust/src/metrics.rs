use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env::consts::ARCH,
    fs, io,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub struct Host(Value);

pub struct Sample {
    pub info: Value,
    pub realtime: Value,
    pub counters: Counters,
    pub taken: Instant,
}

#[derive(Clone)]
pub struct Counters {
    at: Instant,
    cpu: BTreeMap<String, Cpu>,
    net: Option<(u64, u64)>,
}

#[derive(Clone, Copy)]
struct Cpu {
    total: u64,
    idle: u64,
}

fn percent(used: u64, total: u64) -> Option<f64> {
    (total > 0 && used <= total).then(|| (used as f64 * 1000.0 / total as f64).round() / 10.0)
}

impl Cpu {
    fn read(line: &str) -> Option<(String, Self)> {
        let mut fields = line.split_whitespace();
        let name = fields.next()?;
        let id = name.strip_prefix("cpu")?;
        if !id.is_empty() {
            id.parse::<u32>().ok()?;
        }
        // Guest time is already counted in user and nice.
        let mut total = 0u64;
        let mut idle = None;
        for (index, field) in fields.take(8).enumerate() {
            let v = field.parse::<u64>().ok()?;
            total = total.checked_add(v)?;
            if index == 3 {
                idle = Some(v);
            } else if index == 4 {
                idle = Some(idle?.checked_add(v)?);
            }
        }
        let idle = idle?;
        Some((name.to_owned(), Self { total, idle }))
    }

    fn usage(self, prev: Self) -> Option<f64> {
        let total = self.total.checked_sub(prev.total)?;
        let idle = self.idle.checked_sub(prev.idle)?;
        percent(total.checked_sub(idle)?, total)
    }
}

fn memory(text: &str) -> Option<Value> {
    let bytes = |key: &str| {
        let rest = text.lines().find_map(|line| line.strip_prefix(key))?;
        rest.split_whitespace()
            .next()?
            .parse::<u64>()
            .ok()?
            .checked_mul(1024)
    };
    let total = bytes("MemTotal:")?;
    let free = bytes("MemAvailable:").or_else(|| bytes("MemFree:"))?;
    let used = total.checked_sub(free)?;
    let swap = bytes("SwapTotal:");
    let swap_used = swap.and_then(|n| n.checked_sub(bytes("SwapFree:")?));
    let swap_percent = match (swap_used, swap) {
        (Some(0), Some(0)) => Some(0.0),
        (Some(u), Some(t)) => percent(u, t),
        _ => None,
    };
    Some(
        json!({"total":total,"used":used,"free":free,"percent":percent(used,total),
        "swap_total":swap,"swap_used":swap_used,"swap_percent":swap_percent}),
    )
}

fn network(text: &str) -> Option<(u64, u64)> {
    let mut totals = None;
    for (name, values) in text.lines().filter_map(|line| line.split_once(':')) {
        if name.trim() == "lo" {
            continue;
        }
        let mut fields = values.split_whitespace();
        let rx = fields.next()?.parse::<u64>().ok()?;
        let tx = fields.nth(7)?.parse::<u64>().ok()?;
        let (r, t) = totals.unwrap_or((0u64, 0u64));
        totals = Some((r.checked_add(rx)?, t.checked_add(tx)?));
    }
    totals
}

fn disk(timestamp: u64) -> Value {
    let Ok(s) = rustix::fs::statvfs("/") else {
        return json!({"total":null,"used":null,"free":null,"percent":null,"status":"unavailable",
            "updated_at":null,"read_bytes_sec":null,"write_bytes_sec":null});
    };
    let used = s.f_blocks.saturating_sub(s.f_bfree);
    json!({"total":s.f_blocks*s.f_frsize,"used":used*s.f_frsize,"free":s.f_bavail*s.f_frsize,
        "percent":percent(used,used+s.f_bavail),"status":"ok","updated_at":timestamp,
        "read_bytes_sec":null,"write_bytes_sec":null})
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid Linux host counters")
}

impl Host {
    pub fn read() -> io::Result<Self> {
        let arch = match ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x64",
            other => other,
        };
        let os = fs::read_to_string("/etc/os-release").unwrap_or_default();
        let cpu = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let model = cpu
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| matches!(key.trim(), "model name" | "Hardware"))
            .map(|(_, value)| value.trim());
        let board = fs::read_to_string("/proc/device-tree/model").ok();
        Ok(Self(json!({
            "hostname":fs::read_to_string("/proc/sys/kernel/hostname")?.trim(),
            "os":"Linux",
            "distribution":os.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| v.trim_matches('"')),
            "kernel":fs::read_to_string("/proc/sys/kernel/osrelease")?.trim(),
            "arch":arch, "is_arm":matches!(ARCH, "aarch64" | "arm"),
            "cpu_model":model, "arm_board_model":board.as_deref().map(|v| v.trim_end_matches('\0')),
            "panel_version":concat!("v", env!("CARGO_PKG_VERSION"))
        })))
    }

    pub fn sample(&self, prev: Option<&Counters>) -> io::Result<Sample> {
        let taken = Instant::now();
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_millis() as u64;
        let cpu: BTreeMap<_, _> = fs::read_to_string("/proc/stat")?
            .lines()
            .take_while(|l| l.starts_with("cpu"))
            .filter_map(Cpu::read)
            .collect();
        if !cpu.contains_key("cpu") || cpu.len() < 2 {
            return Err(invalid());
        }
        let usage = |name: &str| cpu.get(name)?.usage(*prev?.cpu.get(name)?);
        let mut ids: Vec<_> = cpu
            .keys()
            .filter_map(|k| k.strip_prefix("cpu")?.parse::<u32>().ok())
            .collect();
        ids.sort_unstable();
        let cores: Vec<_> = ids.iter().map(|id| usage(&format!("cpu{id}"))).collect();
        let mem = memory(&fs::read_to_string("/proc/meminfo")?).ok_or_else(invalid)?;
        let disk = disk(timestamp);
        let net = fs::read_to_string("/proc/net/dev")
            .ok()
            .as_deref()
            .and_then(network);
        let rates = prev.and_then(|old| {
            let (rx, tx) = net?;
            let (old_rx, old_tx) = old.net?;
            let seconds = taken.duration_since(old.at).as_secs_f64();
            if seconds <= 0.0 {
                return None;
            }
            Some((
                (rx.checked_sub(old_rx)? as f64 / seconds).round(),
                (tx.checked_sub(old_tx)? as f64 / seconds).round(),
            ))
        });
        let load = fs::read_to_string("/proc/loadavg").unwrap_or_default();
        let mut fields = load.split_whitespace();
        let load_avg: [Option<f64>; 3] = std::array::from_fn(|_| fields.next()?.parse().ok());
        let uptime = fs::read_to_string("/proc/uptime")?
            .split('.')
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(invalid)?;
        let mut info = self.0.clone();
        info["cpu_cores"] = json!(cores.len());
        info["memory_total_bytes"] = mem["total"].clone();
        info["disk_total_bytes"] = disk["total"].clone();
        info["uptime_seconds"] = json!(uptime);
        let realtime = json!({
            "timestamp":timestamp,
            "cpu":{"percent":usage("cpu"),"cores_percent":cores,"frequency_mhz":null},
            "memory":mem,"disk":disk,"load_avg":load_avg,
            "network":{"total_rx_bytes":net.map(|n| n.0),"total_tx_bytes":net.map(|n| n.1),
                "rx_bytes_sec":rates.map(|r| r.0),"tx_bytes_sec":rates.map(|r| r.1)}
        });
        Ok(Sample {
            info,
            realtime,
            taken,
            counters: Counters {
                at: taken,
                cpu,
                net,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_guest_time_and_counts_iowait_as_idle() {
        let (_, cpu) = Cpu::read("cpu 20 0 10 60 10 0 0 0 15 0").unwrap();
        assert_eq!(cpu.usage(Cpu { total: 0, idle: 0 }), Some(30.0));
        assert_eq!(cpu.usage(cpu), None);
        assert_eq!(
            cpu.usage(Cpu {
                total: 101,
                idle: 80
            }),
            None
        );
        assert!(Cpu::read("cpu 1 2").is_none());
    }

    #[test]
    fn available_memory_is_in_bytes_and_missing_swap_is_unknown() {
        let m = memory("MemTotal: 100 kB\nMemFree: 1 kB\nMemAvailable: 40 kB").unwrap();
        assert_eq!(m["used"], 60 * 1024);
        assert!(m["swap_used"].is_null());
        assert!(memory("MemTotal: 4 kB\nMemFree: 10 kB").is_none());
    }

    #[test]
    fn network_excludes_loopback() {
        let data = "lo: 100 0 0 0 0 0 0 0 100\neth0: 22 0 0 0 0 0 0 0 12\neth1: 8 0 0 0 0 0 0 0 2";
        assert_eq!(network(data), Some((30, 14)));
        assert_eq!(network("eth0: 12"), None);
    }

    #[test]
    fn first_sample_does_not_invent_rates() {
        let sample = Host::read().unwrap().sample(None).unwrap();
        assert!(sample.realtime["cpu"]["percent"].is_null());
        assert!(sample.realtime["network"]["tx_bytes_sec"].is_null());
        assert_eq!(
            sample.info["memory_total_bytes"],
            sample.realtime["memory"]["total"]
        );
    }
}
