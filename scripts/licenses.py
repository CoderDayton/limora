"""Write assets/licenses.txt: the notices of everything shipped in the app.

Run after dependencies change: python3 scripts/licenses.py
"""

import json
import re
import subprocess
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "assets/licenses.txt"
PLATFORMS = ["x86_64-unknown-linux-gnu", "aarch64-apple-darwin"]
NOTICE = re.compile(r"(licen[sc]e|copying|copyright|notice|unlicense|ofl|ftl\.txt)", re.I)
NOT_SHIPPED = {"tests", "examples", "benches", "scripts", "images"}
RULE = "=" * 78

# Not crates: files in this repository that come from elsewhere.
BUNDLED = [
    ("Code editor, adapted from fast-code-editor (MIT)", "src/desktop/editor/LICENSE"),
    ("Geist font (OFL-1.1)", "assets/fonts/OFL-Geist.txt"),
    ("JetBrains Mono font (OFL-1.1)", "assets/fonts/OFL-JetBrainsMono.txt"),
    ("Symbols Nerd Font", "assets/fonts/LICENSE-SymbolsNerdFont.txt"),
    ("Lucide icons (ISC)", "assets/lucide/LICENSE-LUCIDE"),
    ("Program icons", "assets/programs/SOURCES.md"),
    ("Color themes", "assets/themes/SOURCES.md"),
]


def shipped():
    """The crates linked into the app, without build and test dependencies."""
    command = ["cargo", "metadata", "--format-version=1", "--locked"]
    for platform in PLATFORMS:
        command += ["--filter-platform", platform]
    data = json.loads(subprocess.check_output(command, cwd=ROOT))
    packages = {package["id"]: package for package in data["packages"]}
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    todo, seen = list(data["workspace_members"]), set()
    while todo:
        crate = todo.pop()
        if crate in seen:
            continue
        seen.add(crate)
        todo += [
            dep["pkg"]
            for dep in nodes[crate]["deps"]
            if any(kind["kind"] is None for kind in dep["dep_kinds"])
        ]
    found = [packages[crate] for crate in seen if packages[crate]["source"]]
    return sorted(found, key=lambda package: (package["name"], package["version"]))


def notices(package):
    folder = Path(package["manifest_path"]).parent
    found = [
        path
        for path in sorted(folder.rglob("*"))
        if NOTICE.match(path.name)
        and path.suffix != ".rs"
        and path.is_file()
        and not NOT_SHIPPED & set(path.relative_to(folder).parts)
    ]
    # Where the choice is offered, MIT is taken over Apache-2.0.
    names = [path.name.lower() for path in found]
    if re.search(r"\bOR\b|/", package["license"] or "") and any("mit" in n for n in names):
        found = [path for path in found if "apache" not in path.name.lower()]
    return found


def read(path):
    text = path.read_text(encoding="utf-8", errors="replace")
    return "\n".join(line.rstrip() for line in text.strip("\ufeff\n\r ").splitlines())


def main():
    parts = [
        "Limora is licensed under the Apache License 2.0.\n"
        "It includes the work of others, under the licenses below.",
        f"{RULE}\nLimora\n{RULE}\n\n{read(ROOT / 'LICENSE')}",
    ]
    parts += [f"{RULE}\n{title}\n{RULE}\n\n{read(ROOT / path)}" for title, path in BUNDLED]

    users, texts, without = defaultdict(list), {}, []
    for package in shipped():
        name = f"{package['name']} {package['version']} ({package['license'] or 'see text'})"
        files = notices(package)
        if not files:
            without.append(f"{name}  {package['repository'] or ''}".rstrip())
        for path in files:
            text = read(path)
            key = " ".join(text.split())
            texts.setdefault(key, text)
            if name not in users[key]:
                users[key].append(name)
    for key in sorted(users, key=lambda key: users[key][0]):
        parts.append(f"{RULE}\n" + "\n".join(users[key]) + f"\n{RULE}\n\n{texts[key]}")
    if without:
        parts.append(
            f"{RULE}\nCrates published without a license file, under the license named\n"
            f"{RULE}\n\n" + "\n".join(without)
        )
    OUT.write_text("\n\n\n".join(parts) + "\n", encoding="utf-8")
    print(f"{OUT}: {len(users)} texts, {OUT.stat().st_size // 1024} KB, {len(without)} without")


if __name__ == "__main__":
    main()
