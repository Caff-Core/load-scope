#!/usr/bin/env python3
"""Measure resident memory and CPU of a running load-scope release build (AC-004).

Usage: scripts/measure.py [--warmup S] [--window S] -- <binary> [args...]
Reports average and peak RSS (MiB) and average CPU as % of one logical CPU.
"""
import argparse, os, subprocess, sys, time

def stat(pid):
    with open(f"/proc/{pid}/stat") as f:
        fields = f.read().rsplit(")", 1)[1].split()
    ticks = int(fields[11]) + int(fields[12])  # utime + stime
    with open(f"/proc/{pid}/status") as f:
        rss_kib = next(int(l.split()[1]) for l in f if l.startswith("VmRSS:"))
    return ticks, rss_kib

def main():
    p = argparse.ArgumentParser()
    p.add_argument("--warmup", type=float, default=10)
    p.add_argument("--window", type=float, default=60)
    p.add_argument("cmd", nargs=argparse.REMAINDER)
    a = p.parse_args()
    cmd = a.cmd[1:] if a.cmd[:1] == ["--"] else a.cmd
    if not cmd:
        p.error("missing command")
    hz = os.sysconf("SC_CLK_TCK")
    proc = subprocess.Popen(cmd)
    try:
        time.sleep(a.warmup)
        if proc.poll() is not None:
            sys.exit(f"process exited during warm-up with {proc.returncode}")
        t0, (k0, _) = time.monotonic(), stat(proc.pid)
        rss = []
        while time.monotonic() - t0 < a.window:
            time.sleep(1)
            rss.append(stat(proc.pid)[1])
        t1, (k1, last) = time.monotonic(), stat(proc.pid)
        cpu = (k1 - k0) / hz / (t1 - t0) * 100
        print(f"cmd={' '.join(cmd)} warmup={a.warmup:.0f}s window={t1 - t0:.0f}s "
              f"rss_avg={sum(rss) / len(rss) / 1024:.1f}MiB rss_max={max(rss) / 1024:.1f}MiB "
              f"rss_end={last / 1024:.1f}MiB cpu_avg={cpu:.2f}%")
    finally:
        proc.terminate()
        proc.wait(timeout=10)

if __name__ == "__main__":
    main()
