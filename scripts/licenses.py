#!/usr/bin/env python3
"""Writes THIRD-PARTY-LICENSES.txt, the notices of all code of others that ships.

usage: python3 scripts/licenses.py [--check]

Reads Cargo.lock for every release target, and takes the texts from the sources that
cargo downloaded and from the notices that come with the Rust toolchain. With --check
it writes nothing and fails if the file is not what it would write. Either way it
fails if a crate has no license that ACCEPTED names, or no text for it. Needs the
targets of rust-toolchain.toml and runs on Linux. The result depends on the lock file,
the toolchain, dist-workspace.toml and licenses/ alone.
"""

import html
import json
import pathlib
import re
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[1]
RESULT = ROOT / "THIRD-PARTY-LICENSES.txt"
DIST = tomllib.loads((ROOT / "dist-workspace.toml").read_text())["dist"]
RUST = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]

# Licenses that let hear ship under Apache-2.0, in the order of choice where a crate
# offers several, and words that only their text contains. All are permissive but
# MPL-2.0, which covers its own files only: the program may have any license if its
# users learn where the source is, so its crates must ship unmodified.
ACCEPTED = {
    "MIT": "Permission is hereby granted, free of charge, to any person obtaining a copy",
    "ISC": "provided that the above copyright notice and this permission notice appear in all copies",
    "0BSD": "Permission to use, copy, modify, and/or distribute this software for any purpose with or without fee is hereby granted.",
    "BSD-2-Clause": "Redistributions in binary form must reproduce the above copyright notice",
    "Apache-2.0": "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION",
    "MPL-2.0": "Mozilla Public License Version 2.0",
}

# Crates that ship without a license text, by the commit they were built from. The text
# is that of their repository at this commit. Those with MIT.txt have none there either,
# so their notice names the authors instead. Look again when a commit changes.
LOFTY = "lofty.txt"
CAPTURE = "capture-system-or-process-audio.txt"
MISSING = {
    "lofty": (LOFTY, "bdd04c1ee9e89ed1972a8eb9bf6320746748f896"),
    "ogg_pager": (LOFTY, "0c9c8222fb78d870b3b7068645197cc16c63560d"),
    "capture-system-or-process-audio": (CAPTURE, "93d609ad2579df5d150c4b4d960a34e2491cf7c3"),
    "capture-system-or-process-audio-core": (CAPTURE, "93d609ad2579df5d150c4b4d960a34e2491cf7c3"),
    "capture-system-or-process-audio-linux": (CAPTURE, "93d609ad2579df5d150c4b4d960a34e2491cf7c3"),
    "capture-system-or-process-audio-macos": (CAPTURE, "93d609ad2579df5d150c4b4d960a34e2491cf7c3"),
    "capture-system-or-process-audio-windows": (CAPTURE, "93d609ad2579df5d150c4b4d960a34e2491cf7c3"),
    "block2": ("MIT.txt", "b4167b582b2f75f9a1be75495c41b765344fd03c"),
    "dispatch2": ("MIT.txt", "8852b424193ca41602281b3d7540d7c8ed51e49a"),
    "objc2": ("MIT.txt", "d7d2fa23ceaa5e6096c923b081040e5d81b3b9df"),
    "objc2-encode": ("MIT.txt", "8d214f5477365ffcbcbb7de058c86ed9a518efb7"),
}
# The npm package holds a launcher that dist generates. Its text belongs to this version.
DIST_VERSION = "0.32.0"

# Parts of the Rust toolchain that no program of hear links: tests and compiler plugins.
UNUSED = {"getopts", "test", "proc_macro", "profiler_builtins", "rustc_literal_escaper"}
# The parts of the standard library itself. All others come from other authors.
OWN = {"alloc", "compiler_builtins", "core", "panic_abort", "panic_unwind", "std", "std_detect", "sysroot", "unwind"}
OWN |= {f"rustc_std_workspace_{name}" for name in ("alloc", "core", "std")}
NOTICE_FILE = re.compile(r"(?i)^(licen[sc]e|copying|unlicense|notice|copyright)")


def output(*command):
    return subprocess.run(command, cwd=ROOT, stdout=subprocess.PIPE, text=True, check=True).stdout


def words(text):
    return " ".join(text.split())


def tidy(text):
    lines = [line.rstrip() for line in text.replace("\r\n", "\n").replace("\f", "").split("\n")]
    return "\n".join(lines).strip("\n")


def choose(crate, expression):
    """The accepted license of a crate. One with several at once needs a person."""
    offered = {part.strip(" ()") for part in re.split(r" OR |/", expression)}
    for name in ACCEPTED:
        if name in offered:
            return name
    sys.exit(f"{crate}: the license {expression!r} is not covered. See ACCEPTED in scripts/licenses.py.")


def text_of(crate, license, files):
    """The text of a license among the files of a crate, by name and content."""
    for name, text in sorted(files.items()):
        if words(ACCEPTED[license]) in words(text):
            return tidy(text)
    sys.exit(f"{crate}: found no text of {license} in {sorted(files)}. See MISSING in scripts/licenses.py.")


def linked():
    """Every crate in the programs, as (name, version), with the targets that link it."""
    found = {}
    for target in DIST["targets"]:
        tree = output(
            "cargo", "tree", "--locked", "--package", "hear", "--target", target,
            "--edges", "normal,no-proc-macro", "--prefix", "none", "--no-dedupe", "--format", "{p}",
        )  # fmt: skip
        for line in set(tree.splitlines()):
            name, version = line.split()[:2]
            found.setdefault((name, version.removeprefix("v")), set()).add(target)
    return found


def systems(targets):
    names = {"darwin": "macOS", "linux": "Linux", "windows": "Windows"}
    found = [label for key, label in names.items() if any(key in target for target in targets)]
    return "" if len(found) == len(names) else f", {' and '.join(found)} only"


def crates():
    """What each crate asks for: (line in the list, text)."""
    packages = json.loads(output("cargo", "metadata", "--locked", "--format-version", "1"))["packages"]
    packages = {(package["name"], package["version"]): package for package in packages}
    used = set()
    for (name, version), targets in sorted(linked().items()):
        package = packages[name, version]
        if package["source"] is None:
            continue
        folder = pathlib.Path(package["manifest_path"]).parent
        license = choose(name, package["license"] or "none")
        line = f"{name} {version} ({license}{systems(targets)})"
        files = {path.name: path.read_text() for path in folder.iterdir() if path.is_file() and NOTICE_FILE.match(path.name)}
        if name in MISSING:
            used.add(name)
            source, commit = MISSING[name]
            built_from = json.loads((folder / ".cargo_vcs_info.json").read_text())["git"]["sha1"]
            if built_from != commit or files:
                sys.exit(f"{name}: its source changed. Check its license again and update MISSING in scripts/licenses.py.")
            files = {source: (ROOT / "licenses" / source).read_text()}
            if source == "MIT.txt":
                line += f"\n    by {', '.join(package['authors'])}"
        if license == "MPL-2.0":
            line += f"\n    unmodified source: https://crates.io/crates/{name}/{version}"
        yield line, text_of(name, license, files)
        for file, text in files.items():
            if file.upper().startswith("NOTICE"):
                yield line, tidy(text)
    if unused := set(MISSING) - used:
        sys.exit(f"No program links {sorted(unused)} any more. Remove them from MISSING in scripts/licenses.py.")


def rust():
    """The same for the standard library, which every program contains."""
    toolchain = pathlib.Path(output("rustc", "--print", "sysroot").strip())
    folder = toolchain / "share/doc/rust"
    line = f"The Rust standard library {RUST} (Apache-2.0"
    for name in ("Apache-2.0", "LLVM-exception", "Unicode-3.0"):
        yield line + ", with parts under the LLVM exception and Unicode-3.0)", tidy((folder / f"licenses/{name}.txt").read_text())

    names = {}
    for target in ("aarch64-apple-darwin", "x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"):
        libraries = list((toolchain / "lib/rustlib" / target / "lib").glob("lib*.rlib"))
        if not libraries:
            sys.exit(f"The toolchain lacks the target {target}.")
        for path in libraries:
            names.setdefault(path.stem.removeprefix("lib").rsplit("-", 1)[0], set()).add(target)
    # The first document leaves out what the backtrace part uses. The second is that of the compiler.
    documents = [(folder / name).read_text() for name in ("COPYRIGHT-library.html", "COPYRIGHT.html")]
    for name in sorted(set(names) - UNUSED - OWN):
        heading = re.compile(rf"<h3>📦 {re.sub('[-_]', '[-_]', name)}-\d[^<]*</h3>(.*?)(?=<h3>|\Z)", re.S)
        entries = next(filter(None, map(heading.findall, documents)), None)
        if not entries:
            sys.exit(f"The notices of the Rust toolchain do not name {name}.")
        for entry in entries:
            license = choose(name, re.search(r"License:</b> ([^<]*)", entry)[1])
            texts = re.findall(r"<summary><code>(.*?)</code></summary>\s*<pre>(.*?)</pre>", entry, re.S)
            files = {file: html.unescape(text) for file, text in texts}
            yield f"{name} ({license}{systems(names[name])}), in the standard library", text_of(name, license, files)


def dist():
    if DIST["cargo-dist-version"] != DIST_VERSION:
        sys.exit("dist changed. Check the license of its npm launcher and update DIST_VERSION in scripts/licenses.py.")
    yield f"cargo-dist {DIST_VERSION} (MIT), launcher in the npm package only", tidy((ROOT / "licenses/cargo-dist.txt").read_text())


def document():
    notices = {}
    for line, text in [*crates(), *rust(), *dist()]:
        # The same text with other line breaks is the same text.
        users = notices.setdefault(words(text), (text, []))[1]
        if line not in users:
            users.append(line)
    parts = [
        "hear is licensed under the Apache License 2.0, see LICENSE. It contains code of\n"
        "others, listed here with the license under which hear uses each and its notice.\n"
        "One list serves all systems. scripts/licenses.py in the source of hear writes it."
    ]
    for text, users in notices.values():
        parts.append("\n".join(["=" * 80, *users, "=" * 80, "", text]))
    return "\n\n".join(parts) + "\n"


written = document()
if "--check" not in sys.argv[1:]:
    RESULT.write_text(written)
elif not RESULT.is_file() or RESULT.read_text() != written:
    sys.exit("THIRD-PARTY-LICENSES.txt is out of date. Run `just licenses` and commit the result.")
print(f"{RESULT.name}: {len(written)} bytes")
