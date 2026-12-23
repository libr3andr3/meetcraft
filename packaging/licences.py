#!/usr/bin/env python3
# SPDX-FileCopyrightText: MeetCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
"""Write THIRD-PARTY-LICENCES.txt: every crate in the Linux binaries, with its licence texts."""
import json, pathlib, re, subprocess, sys

meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", "x86_64-unknown-linux-gnu"]))
pkgs = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
todo, used = list(meta["workspace_members"]), set()
while todo:
    i = todo.pop()
    if i in used:
        continue
    used.add(i)
    todo += [d["pkg"] for d in nodes[i]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
crates = sorted((pkgs[i] for i in used if pkgs[i]["source"]), key=lambda p: (p["name"], p["version"]))
texts, without = {}, []
wanted = re.compile(r"^(licen[sc]e|copying|copyright|notice|ofl|ufl|unlicense)", re.I)
code = {".rs", ".toml", ".py", ".c", ".h"}
for p in crates:
    root = pathlib.Path(p["manifest_path"]).parent
    files = [f for f in root.rglob("*") if f.is_file() and wanted.match(f.name) and f.suffix not in code and f.stat().st_size < 200_000]
    if not files:
        without.append(p)
    for f in sorted(files):
        t = f.read_text(errors="replace").strip()
        texts.setdefault(t, []).append(f'{p["name"]} {p["version"]}')
out = ["MeetCraft is under MIT or Apache-2.0 (LICENSE-MIT, LICENSE-APACHE). Its programs contain the work of others, listed here",
       "with the licences it comes under. The Rust standard library is also inside: MIT OR Apache-2.0,",
       "copyright The Rust Project Contributors.", "", "== What is inside", ""]
out += [f'{p["name"]} {p["version"]}: {p["license"] or "see its text below"}  {p["repository"] or ""}'.rstrip() for p in crates]
if without:
    out += ["", "These ship no licence file of their own; the licence named above applies, by the authors named here:", ""]
    out += [f'{p["name"]} {p["version"]}: {", ".join(p["authors"]) or "its contributors"}' for p in without]
for t, who in texts.items():
    out += ["", "=" * 78, "For: " + ", ".join(sorted(set(who))), "=" * 78, "", t]
pathlib.Path(sys.argv[1]).write_text("\n".join(out) + "\n")
print(f"{len(crates)} crates, {len(texts)} texts, {len(without)} without a file")
