#!/usr/bin/env python3
"""Check that parity/CHECKLIST.md has one row per public member of sdk.d.ts.

Usage: python3 parity/check_checklist.py [path/to/sdk.d.ts] [path/to/CHECKLIST.md]

Members come from five places in sdk.d.ts: the `Query` interface methods, the
`Options` fields, `HOOK_EVENTS`, the `SDKMessage` union and the top-level
`export declare function|const|class` lines. A row is a markdown table line
whose first cell is the member name in backticks.

Prints MISSING (in sdk.d.ts, no row), STALE (row, not in sdk.d.ts) and LINE
(the row's sdk.d.ts line is out of date) per section and exits 1 when any is
non-empty. `--fix-lines` rewrites the line column in place instead of
reporting LINE. Line conventions: a `Query` method or `Options` field is its
own line; a hook event is its `<Event>HookInput` type; an export is its
`export declare` line; a message is its `export declare type` line. Sections 4 (incoming control
requests) and 7 (Python-isms) have no sdk.d.ts anchor and are not checked.
"""

import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def block(lines, start_pattern):
    """(1-based line number, line) pairs inside the `{ ... }` that opens on the
    first line matching start_pattern."""
    start = next(i for i, line in enumerate(lines) if re.match(start_pattern, line))
    depth, out = 0, []
    for offset, line in enumerate(lines[start:]):
        depth += line.count("{") - line.count("}")
        out.append((start + offset + 1, line))
        if depth == 0 and len(out) > 1:
            break
    return out[1:-1]


def first_line(lines, pattern):
    return next((i + 1 for i, line in enumerate(lines) if re.match(pattern, line)), None)


def members(dts):
    """Section number -> (title, {member name: sdk.d.ts line or None})."""
    lines = dts.splitlines()
    query, options = {}, {}
    for number, line in block(lines, r"export declare interface Query\b"):
        if m := re.match(r"^    (?:readonly )?([A-Za-z_]\w*)[?]?[(<:]", line):
            query.setdefault(m.group(1), number)
    for number, line in block(lines, r"export declare type Options = \{"):
        if m := re.match(r"^    ([A-Za-z_]\w*)\??:", line):
            options.setdefault(m.group(1), number)
    hooks_line = next(line for line in lines if line.startswith("export declare const HOOK_EVENTS"))
    hooks = {
        name: first_line(lines, rf"export declare type {name}HookInput\b")
        for name in re.findall(r"'([^']+)'", hooks_line)
    }
    union_line = next(line for line in lines if line.startswith("export declare type SDKMessage ="))
    messages = {
        name: first_line(lines, rf"export declare type {name}\b")
        for name in (n.strip(" ;") for n in union_line.split("=", 1)[1].split("|"))
    }
    exports = {}
    for i, line in enumerate(lines):
        if m := re.match(r"^export declare (?:abstract )?(?:function|const|class) (\w+)", line):
            exports.setdefault(m.group(1), i + 1)
    return {
        "1": ("Query methods", query),
        "2": ("Options fields", options),
        "3": ("Hook events", hooks),
        "5": ("Top-level exports", exports),
        "6": ("SDKMessage members", messages),
    }


ROW = re.compile(r"^(\|\s*`([^`]+)`\s*\|\s*)(\d+|-)(\s*\|.*)$")


def rows(checklist):
    """Section number -> {member name: (index of the row in the file's lines, line column)}."""
    out, section = {}, None
    for index, line in enumerate(checklist.splitlines()):
        if m := re.match(r"^## (\d+)\.", line):
            section = m.group(1)
            out.setdefault(section, {})
        elif section and (m := ROW.match(line)):
            # A TS-only concept row (e.g. zod schemas) names no sdk.d.ts member.
            if "| skip-ts-only |" in line and " " in m.group(2):
                continue
            out[section][m.group(2)] = (index, m.group(3))
    return out


def main():
    args = [a for a in sys.argv[1:] if a != "--fix-lines"]
    fix = "--fix-lines" in sys.argv[1:]
    dts_path = Path(args[0]) if args else HERE / "sdk.d.ts"
    checklist_path = Path(args[1]) if len(args) > 1 else HERE / "CHECKLIST.md"
    checklist = checklist_path.read_text()
    out_lines = checklist.splitlines()
    have = rows(checklist)
    problems = fixed = 0
    for section, (title, want) in members(dts_path.read_text()).items():
        got = have.get(section, {})
        missing, stale = sorted(want.keys() - got.keys()), sorted(got.keys() - want.keys())
        problems += len(missing) + len(stale)
        print(f"§{section} {title}: {len(want)} in sdk.d.ts, {len(got)} rows")
        for name in missing:
            print(f"  MISSING {name}")
        for name in stale:
            print(f"  STALE   {name}")
        for name in sorted(want.keys() & got.keys()):
            index, column = got[name]
            line = want[name]
            if line is None or column == str(line):
                continue
            if fix:
                m = ROW.match(out_lines[index])
                assert m, out_lines[index]  # rows() matched this line with ROW
                out_lines[index] = f"{m.group(1)}{line}{m.group(4)}"
                fixed += 1
            else:
                problems += 1
                print(f"  LINE    {name}: row says {column}, sdk.d.ts has {line}")
    if fixed:
        checklist_path.write_text("\n".join(out_lines) + "\n")
        print(f"fixed {fixed} line number(s)")
    print("OK" if problems == 0 else f"{problems} problem(s)")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
