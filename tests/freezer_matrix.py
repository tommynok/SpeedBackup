"""Verify the QQ screen-on matrix from raw logs and timing.csv, without ADB."""
import csv
import re
import sys
from decimal import Decimal
from pathlib import Path


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check(directory):
    tag = directory.name.split("-")[-1]
    hashes = (directory / "sha256.txt").read_text().splitlines()
    require(len(hashes) == 2 and all(re.fullmatch(r"[a-fA-F0-9]{64}\s+\S+", s) for s in hashes)
            and {s.split()[1] for s in hashes} == {"dex/classes.dex", "rust/out/speednative"}, "payload hashes")
    with (directory / "timing.csv").open(encoding="utf-8-sig") as table:
        rows = list(csv.DictReader(table))
    require(len(rows) == 144, f"{tag} incomplete matrix ({len(rows)} rows)")
    passed = True
    for device in ("davinci", "fuxi", "klimt"):
        elapsed = []
        for group in range(4):
            block = f"{tag}-{device}-{group}"
            data = (directory / (block + ".log")).read_text(encoding="utf8")
            section = [r for r in rows if r["block"] == block]
            samples = re.findall(r"^QA_SAMPLE round=(\d+) priorPid=(\d+) pid=(\d+) ", data, re.M)
            start = re.findall(r"^CGROUP_FREEZE_START_DONE ok=true token=(\d+) ", data, re.M)
            stop = re.findall(r"^CGROUP_FREEZE_STOP_DONE ok=true token=(\d+) .* failed=0 stateDeleted=true", data, re.M)
            require(len(start) == 1 and start == stop and "QA_SAMPLE_FAILED" not in data
                    and "STILL_FROZEN" not in data and re.search(
                        r"^QA_END pkg=com\.tencent\.mobileqq .* rc=0\s*$", data, re.M), block)
            require(len(section) == len(samples) == 12 and
                    [int(s[0]) for s in samples] == list(range(1, 13)), block)
            for row, (_, old, pid) in zip(section, samples):
                key = f"{block}/{pid}"
                require(old != pid == row["pid"] and row["origin"] == "mkdir"
                        and row["release_ok"] == row["screen_on"] == "True", key)
                first, last = int(row["mkdir_boot_us"]), int(row["verified_boot_us"])
                marks = re.findall(r" (\d+\.\d+): cgroup_mkdir: .*?/pid_" + pid + r"\b", data)
                require(first in {int(Decimal(t) * 1000000) for t in marks}, key + " mkdir")
                receipt = ("V1_PID_FROZEN pid=" + pid + " bootUs=" if device == "davinci"
                           else r"V2_PID_FROZEN pid=" + pid + r" eventBootUs=\d+ frozenBootUs=")
                require(re.search("^" + receipt + str(last) + " ", data, re.M)
                        and last - first == int(row["total_us"]) > 0, key + " probe")
                elapsed.append(last - first)
        ok = sum(v <= 50000 for v in elapsed)
        print(tag, device, f"{ok}/48", f"max {max(elapsed)/1000:.3f} ms")
        passed &= ok == 48
    return tuple(sorted(hashes)), passed


if __name__ == "__main__":
    results = [check(Path(name)) for name in sys.argv[1:]]
    require(len({h for h, _ in results}) == 1, "provide runs of the same binaries")
    sys.exit(0 if all(ok for _, ok in results) else 1)
