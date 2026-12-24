"""Run from the repository root on a Linux graphical session with python3-psutil."""
from pathlib import Path
import re
import statistics
import subprocess
import sys
import tempfile
import time

import psutil


def sample(binary, arguments, seconds):
    peak_kib = 0
    listeners = set()
    with tempfile.TemporaryFile() as log, subprocess.Popen(
        [binary, *arguments], stderr=log
    ) as child:
        try:
            app = psutil.Process(child.pid)
            start = time.monotonic()
            while time.monotonic() - start < seconds:
                if child.poll() is not None:
                    log.seek(0)
                    raise RuntimeError(log.read().decode())
                processes = [app, *app.children(recursive=True)]
                try:
                    peak_kib = max(peak_kib, sum(p.memory_info().rss for p in processes) // 1024)
                    for process in processes:
                        for socket in process.net_connections(kind="inet"):
                            if socket.status == psutil.CONN_LISTEN:
                                listeners.add(socket.laddr)
                except psutil.NoSuchProcess:
                    pass  # A short-lived PDF helper exited during sampling.
                time.sleep(0.025)
            print(f"peak RSS including children {peak_kib} KiB, listening sockets {len(listeners)}")
            if listeners:
                raise RuntimeError("Unexpected listener")
            if not arguments:
                cpu = app.cpu_percent(interval=3)
                print(f"idle RSS {app.memory_info().rss // 1024} KiB, CPU {cpu}% of one core")
        finally:
            child.terminate()
            child.wait()
        log.seek(0)
        return log.read().decode()


def main():
    binary = Path(sys.argv[1]).resolve()
    sample(binary, [], 3)
    with tempfile.TemporaryDirectory() as folder:
        pdf = Path(folder, "large.pdf")
        subprocess.run(["pdfunite", *(["tests/fixtures/sample.pdf"] * 500), pdf], check=True)
        log = sample(binary, ["--benchmark", pdf, "999"], 10)
    times = [int(t) / 1000 for t in re.findall(r"key_next_frame_us=(\d+)", log)]
    print(re.sub(r"key_next_frame_us=\d+\n", "", log).strip())
    if len(times) < 40 or "preview_ready_ms=" not in log or "first_frame_ms=" not in log:
        raise RuntimeError("Incomplete benchmark")
    p95 = statistics.quantiles(times, n=100, method="inclusive")[94]
    print(f"key to next frame p95 {p95:.2f} ms ({len(times)} samples)")


if __name__ == "__main__":
    main()
