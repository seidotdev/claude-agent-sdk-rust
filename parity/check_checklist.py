#!/usr/bin/env python3
"""Check that parity/CHECKLIST.md has one row per public member of sdk.d.ts.

Usage: python3 parity/check_checklist.py [path/to/sdk.d.ts] [path/to/CHECKLIST.md]

Members come from five places in sdk.d.ts: the `Query` interface methods, the
`Options` fields, `HOOK_EVENTS`, the `SDKMessage` union and the top-level
`export declare function|const|class` lines. A row is a markdown table line
whose first cell is the member name in backticks.

Prints MISSING (in sdk.d.ts, no row) and STALE (row, not in sdk.d.ts) per
section and exits 1 when either is non-empty. Sections 4 (incoming control
requests) and 7 (Python-isms) have no sdk.d.ts anchor and are not checked.
"""

import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def block(lines, start_pattern):
    """Lines inside the `{ ... }` that opens on the first line matching start_pattern."""
    start = next(i for i, line in enumerate(lines) if re.match(start_pattern, line))
    depth, out = 0, []
    for line in lines[start:]:
        depth += line.count("{") - line.count("}")
        out.append(line)
        if depth == 0 and len(out) > 1:
            break
    return out[1:-1]


def members(dts):
    lines = dts.splitlines()
    query = {
        m.group(1)
        for line in block(lines, r"export declare interface Query\b")
        if (m := re.match(r"^    (?:readonly )?([A-Za-z_]\w*)[?]?[(<:]", line))
    }
    options = {
        m.group(1)
        for line in block(lines, r"export declare type Options = \{")
        if (m := re.match(r"^    ([A-Za-z_]\w*)\??:", line))
    }
    hooks_line = next(line for line in lines if line.startswith("export declare const HOOK_EVENTS"))
    hooks = set(re.findall(r"'([^']+)'", hooks_line))
    union_line = next(line for line in lines if line.startswith("export declare type SDKMessage ="))
    messages = {name.strip(" ;") for name in union_line.split("=", 1)[1].split("|")}
    exports = set(
        re.findall(r"^export declare (?:abstract )?(?:function|const|class) (\w+)", dts, re.M)
    )
    return {
        "1": ("Query methods", query),
        "2": ("Options fields", options),
        "3": ("Hook events", hooks),
        "5": ("Top-level exports", exports),
        "6": ("SDKMessage members", messages),
    }


def rows(checklist):
    """Section number -> set of member names in that section's table rows."""
    out, section = {}, None
    for line in checklist.splitlines():
        if m := re.match(r"^## (\d+)\.", line):
            section = m.group(1)
            out.setdefault(section, set())
        elif section and (m := re.match(r"^\|\s*`([^`]+)`", line)):
            # A TS-only concept row (e.g. zod schemas) names no sdk.d.ts member.
            if "| skip-ts-only |" in line and " " in m.group(1):
                continue
            out[section].add(m.group(1))
    return out


def main():
    dts_path = Path(sys.argv[1]) if len(sys.argv) > 1 else HERE / "sdk.d.ts"
    checklist_path = Path(sys.argv[2]) if len(sys.argv) > 2 else HERE / "CHECKLIST.md"
    have = rows(checklist_path.read_text())
    problems = 0
    for section, (title, want) in members(dts_path.read_text()).items():
        got = have.get(section, set())
        missing, stale = sorted(want - got), sorted(got - want)
        problems += len(missing) + len(stale)
        print(f"§{section} {title}: {len(want)} in sdk.d.ts, {len(got)} rows")
        for name in missing:
            print(f"  MISSING {name}")
        for name in stale:
            print(f"  STALE   {name}")
    print("OK" if problems == 0 else f"{problems} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
