"""Compare two offline repair runs against the same immutable originals.

Run after fixture-runner and verify_draws.py --mode installed in both labs.
A failed check needs investigation. A clean run cannot establish appearance.
"""
from collections import Counter
import json
from pathlib import Path
import sys


def load(lab):
    evidence = json.loads((lab / "evidence.json").read_bytes())
    if not all(evidence[k] is True for k in (
        "passed", "originals_unchanged", "repeat_unchanged", "rollback_exact"
    )) or evidence["source_before"] != evidence["source_after"]:
        raise ValueError(f"{lab} failed repeat, rollback or original-file checks")
    report = json.loads((lab / f"verify_{evidence['tag']}.json").read_bytes())
    if (report["mode"] != "installed" or report["tag"] != evidence["tag"]
            or not report["items"] or report["items"].keys() != evidence["outfits"].keys()):
        raise ValueError(f"Missing or incomplete paired audit in {lab}")
    return evidence["source_before"], report


def checked_draws(audit):
    return Counter(
        (row["ini"], row["component"], tuple(sorted(row.get("selectors", {}).items())))
        for row in audit["components"] if row["status"] == "checked"
    )


def compare(previous, current):
    original, old = load(previous)
    same, new = load(current)
    if original != same or old["items"].keys() != new["items"].keys():
        raise ValueError("Runs must use identical original packages")
    concerns = []
    transitions = Counter()
    for name in sorted(old["items"]):
        left, right = old["items"][name], new["items"][name]
        if left["before"] != right["before"]:
            raise ValueError(f"Different baseline audit for {name}. Run both with the same verifier.")
        a, b = left["after"], right["after"]
        transitions[a["status"], b["status"]] += 1
        if a["status"] == "checked" and b["status"] != "checked":
            concerns.append((name, "lost complete structural check"))
        if checked_draws(a) - checked_draws(b):
            concerns.append((name, "lost previously verified component or selector"))
        for key in ("broken", "mismatch", "unresolved", "unmapped_hooks", "unreadable_ini"):
            if b[key] > a[key]:
                concerns.append((name, f"{key} increased from {a[key]} to {b[key]}"))
        for key in ("errors", "mismatches", "uncertain"):
            for reason in sorted(set(b[key]) - set(a[key])):
                concerns.append((name, f"new {key} entry {reason}"))
        if b["triangles"] != a["triangles"]:
            print(name, "triangle delta", b["triangles"] - a["triangles"])
        if b["status"] != "checked":
            print(name, "still", b["status"])
    for label, report in [("Prior", old), ("Current", new)]:
        print(label, report["summary"]["after"]["packages"])
        paired = report["paired"]
        print("Matched component and selector checks",
              paired["rechecked_scenarios"], "of", paired["flagged_scenarios"])
    for (a, b), count in sorted(transitions.items()):
        print(a, "->", b, count)
    return concerns


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit("Usage: compare_repairs.py PRIOR_LAB NEW_LAB")
    problems = compare(Path(sys.argv[1]), Path(sys.argv[2]))
    for package, issue in problems:
        print("Review", package, issue)
    raise SystemExit(int(bool(problems)))
