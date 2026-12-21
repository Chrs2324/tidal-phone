"""Writes the license notices for the Rust crates built into tidal-phone-bridge.exe.

Usage: python third_party_licenses.py <path to src/bridge/Cargo.toml>  > THIRD-PARTY-LICENSES.txt

Only crates compiled into the Windows exe count (normal dependencies, not build tools). Each
crate is listed with its license; the license files it ships follow, each distinct text once,
with the crates that carry it.
"""
import json
import os
import subprocess
import sys

TARGET = "x86_64-pc-windows-msvc"
NAMES = ("license", "licence", "copying", "notice", "unlicense", "copyright")


def main(manifest):
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--filter-platform", TARGET,
         "--manifest-path", manifest, "--offline"],
        check=True, capture_output=True, text=True).stdout)
    pkgs = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = meta["resolve"]["root"]

    # Walk normal (not build or dev) dependencies from the bridge.
    seen, todo = set(), [root]
    while todo:
        cur = todo.pop()
        for d in nodes[cur]["deps"]:
            if any(k["kind"] is None for k in d["dep_kinds"]) and d["pkg"] not in seen:
                seen.add(d["pkg"])
                todo.append(d["pkg"])

    crates = sorted((pkgs[i] for i in seen), key=lambda p: (p["name"], p["version"]))
    texts = {}  # license text -> crates carrying it
    missing = []
    for p in crates:
        folder = os.path.dirname(p["manifest_path"])
        files = sorted(f for f in os.listdir(folder)
                       if f.lower().startswith(NAMES) and os.path.isfile(os.path.join(folder, f)))
        if p.get("license_file"):
            lf = os.path.basename(p["license_file"])
            if lf not in files and os.path.isfile(os.path.join(folder, p["license_file"])):
                files.append(lf)
        if not files:
            missing.append(p)
        for f in files:
            with open(os.path.join(folder, f), encoding="utf-8", errors="replace") as fh:
                t = fh.read().replace("\r\n", "\n").strip()
            texts.setdefault(t, []).append(f"{p['name']} {p['version']} ({f})")

    out = []
    out.append("Third-party software in tidal-phone-bridge.exe")
    out.append("=" * 47)
    out.append("")
    out.append("tidal-phone-bridge.exe is built from Rust code that uses these crates (libraries),")
    out.append("each under its own license, listed here with the license texts they ship.")
    out.append("")
    for p in crates:
        repo = p.get("repository") or p.get("homepage") or ""
        out.append(f"  {p['name']} {p['version']}  -  {p.get('license') or 'see license file'}"
                   + (f"  -  {repo}" if repo else ""))
    out.append("")
    if missing:
        out.append("These crates ship no license file; their license is the one named above, whose")
        out.append("standard text is published at https://spdx.org/licenses/ :")
        for p in missing:
            out.append(f"  {p['name']} {p['version']}  -  {p.get('license')}")
        out.append("")
    for t, who in sorted(texts.items(), key=lambda kv: kv[1][0]):
        out.append("-" * 78)
        out.append("Used by: " + ", ".join(who))
        out.append("-" * 78)
        out.append(t)
        out.append("")
    sys.stdout.reconfigure(encoding="utf-8", newline="\r\n")
    sys.stdout.write("\n".join(out) + "\n")


if __name__ == "__main__":
    main(sys.argv[1])
