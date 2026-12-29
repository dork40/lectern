#!/usr/bin/env python3
"""Count PARITY.md and check that every test it names exists.

    scripts/parity.py                          numbers per section
    scripts/parity.py P3 done "text"           change one row (used while porting)
"""
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
FILE = HERE / "PARITY.md"
STATES = ("done", "partial", "missing")
ROW = re.compile(r"^\| ([A-Z]\d+) \|")


def cells(line):
    return [c.strip() for c in re.split(r"(?<!\\)\|", line)[1:-1]]


def main():
    lines = FILE.read_text(encoding="utf-8").splitlines()
    if len(sys.argv) == 4:
        ref, state, proof = sys.argv[1:]
        assert state in STATES, state
        at = next(i for i, line in enumerate(lines) if line.startswith(f"| {ref} |"))
        c = cells(lines[at])
        c[3], c[4] = state, proof
        lines[at] = "| " + " | ".join(c) + " |"
        FILE.write_text("\n".join(lines) + "\n", encoding="utf-8")
        return 0
    # the Python version's tests run against the Rust scanner too
    code = "\n".join([p.name for p in HERE.glob("tests/**/*.*")] + [
        p.read_text(encoding="utf-8") for p in HERE.glob("tests/*.py")]) + "\n".join(p.read_text(encoding="utf-8") for d in ("crates", "tests/rust") if (HERE / d).exists()
                     for p in (HERE / d).rglob("*") if p.suffix in (".rs", ".py", ".sh"))
    section, counts, bad = "", {}, 0
    for line in lines:
        if line.startswith("## "):
            section = line[3:]
        if not ROW.match(line):
            continue
        c = cells(line)
        if c[3] not in STATES:
            print(f"{c[0]}: unknown state {c[3]!r}")
            bad += 1
            continue
        counts.setdefault(section, dict.fromkeys(STATES, 0))[c[3]] += 1
        names = re.findall(r"`([a-z0-9_]+(?:::[a-z0-9_]+)*)(?:\.py|\.sh)?(?: \w+)?`", c[4])
        if c[3] == "done" and not names:
            print(f"{c[0]}: done, but no test named")
            bad += 1
        for name in names:
            if c[3] == "done" and not re.search(rf"\b{name.split('::')[-1]}\b", code):
                print(f"{c[0]}: no test called {name}")
                bad += 1
    total = {s: sum(c[s] for c in counts.values()) for s in STATES}
    for name, c in {**counts, "Total": total}.items():
        print(f"{name:42} " + "  ".join(f"{s} {c[s]:3}" for s in STATES))
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
