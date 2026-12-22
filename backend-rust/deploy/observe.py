"""Bounded, opt-in observation of one ArmGuard systemd service."""
import http.client
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time


def sample(unit, port):
    pid = int(subprocess.check_output(
        ["systemctl", "show", "--property=MainPID", "--value", unit], timeout=4))
    if pid < 1:
        raise ValueError("inactive")
    proc = Path("/proc") / str(pid)
    fields = (proc / "stat").read_text().rsplit(")", 1)[1].split()
    rss = int((proc / "statm").read_text().split()[1]) * os.sysconf("SC_PAGE_SIZE") // 1024
    ticks = int(fields[11]) + int(fields[12])
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=4)
    try:
        conn.request("GET", "/healthz")
        healthy = conn.getresponse().status == 200
    finally:
        conn.close()
    return (pid, fields[19]), ticks, rss, healthy


def observe(unit, port, hours):
    directory = Path("/var/lib") / unit
    start = time.monotonic()
    end = start + hours * 3600
    report = dict(hours=hours, started=int(time.time()), checks=0, failures=0,
                  process_changes=0, rss_peak_kib=0, cpu_peak_pct=0, complete=False)
    previous = None
    seconds = cpu = total = readings = 0
    while True:
        report["checks"] += 1
        try:
            ident, ticks, rss, healthy = sample(unit, port)
            now = time.monotonic()
            if not healthy:
                report["failures"] += 1
            readings += 1
            total += rss
            report.update(rss_kib=rss, rss_mean_kib=total // readings,
                          rss_peak_kib=max(rss, report["rss_peak_kib"]))
            if previous and previous[0] == ident:
                elapsed = now - previous[2]
                used = (ticks - previous[1]) / os.sysconf("SC_CLK_TCK")
                seconds += elapsed
                cpu += used
                report.update(cpu_mean_pct=round(cpu * 100 / seconds, 4),
                              cpu_peak_pct=max(report["cpu_peak_pct"], round(used * 100 / elapsed, 4)))
            elif previous:
                report["process_changes"] += 1
            previous = (ident, ticks, now)
        except (OSError, ValueError, IndexError, subprocess.SubprocessError, http.client.HTTPException):
            report["failures"] += 1
        now = time.monotonic()
        report.update(updated=int(time.time()), elapsed_s=int(now - start), complete=now >= end)
        with tempfile.NamedTemporaryFile("w", dir=directory, delete=False) as temp:
            json.dump(report, temp, indent=2)
            temp.write(chr(10))
        os.replace(temp.name, directory / "observation.json")
        if report["complete"]:
            return
        time.sleep(min(60, end - now))


if __name__ == "__main__":
    observe(sys.argv[1], int(sys.argv[2]), int(sys.argv[3]))
