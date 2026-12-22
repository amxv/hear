#!/usr/bin/env python3
"""Checks release artifacts before or after they are published.

usage: python3 scripts/check_release.py DIRECTORY

Looks at every hear archive and npm package in the directory: its checksum, that
it holds exactly the program, the license, the notices of linked code, the README and
the agent skill of this checkout, that the notices cover every crate the program
names, that the program is built for the system in its name, and that nothing private
or meant for tests got in. The archive for this machine is unpacked
elsewhere and its program run, without recording anything. Prints one JSON line
per check and exits 1 if any fails. Needs only Python.
"""

import hashlib
import json
import pathlib
import platform
import re
import struct
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import wave
import zipfile

ROOT = pathlib.Path(__file__).resolve().parents[1]
DOCUMENTS = {
    "LICENSE": ROOT / "LICENSE",
    "THIRD-PARTY-LICENSES.txt": ROOT / "THIRD-PARTY-LICENSES.txt",
    "README.md": ROOT / "README.md",
    "SKILL.md": ROOT / "skills/hear/SKILL.md",
}
# Where a panic in a crate says that it happened.
CRATE = re.compile(rb"index\.crates\.io-[0-9a-f]+[/\\]([\w-]+?)-(\d+\.\d+\.\d+[\w.+-]*)[/\\]")
NPM_FILES = {"package.json", "npm-shrinkwrap.json", ".gitignore", "install.js", "run-hear.js", "binary.js", "binary-install.js"}
VERSION = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]["version"]
CONFIG = tomllib.loads((ROOT / "dist-workspace.toml").read_text())["dist"]
OLDEST_GLIBC = (2, 34)
# Homes of people, not of the machines that build releases, and test-only code.
PRIVATE = re.compile(rb"[/\\](?:Users|home)[/\\](?!runner(?:admin)?[/\\])[\w.-]+[/\\]|HEAR_TEST_SOURCE|rust-cli-template|mycli|audiotee")
MACHINES = {("Darwin", "arm64"): "aarch64-apple-darwin", ("Darwin", "x86_64"): "x86_64-apple-darwin",
            ("Linux", "aarch64"): "aarch64-unknown-linux-gnu", ("Linux", "x86_64"): "x86_64-unknown-linux-gnu",
            ("Windows", "AMD64"): "x86_64-pc-windows-msvc"}  # fmt: skip
failures = 0


def check(name, passed, **facts):
    global failures
    failures += not passed
    print(json.dumps({"check": name, "passed": bool(passed), **facts}), flush=True)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def members(path):
    """The files of an archive by their path in it, with whether each may run."""
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            return {item.filename: (archive.read(item), True) for item in archive.infolist() if not item.is_dir()}
    with tarfile.open(path) as archive:
        items = [item for item in archive if not item.isdir()]
        assert all(item.isfile() for item in items), "an archive contains something that is no file"
        return {item.name: (archive.extractfile(item).read(), item.mode & 0o111 != 0) for item in items}


def built_for(program):
    """The target a program is built for, from its header."""
    if program[:4] == b"\x7fELF":
        return {62: "x86_64", 183: "aarch64"}.get(struct.unpack_from("<H", program, 18)[0], "?") + "-unknown-linux-gnu"
    if program[:4] == b"\xcf\xfa\xed\xfe":
        kind = struct.unpack_from("<I", program, 4)[0] & 0xFF
        return {7: "x86_64", 12: "aarch64"}.get(kind, "?") + "-apple-darwin"
    if program[:2] == b"MZ":
        header = struct.unpack_from("<I", program, 60)[0]
        return {0x8664: "x86_64"}.get(struct.unpack_from("<H", program, header + 4)[0], "?") + "-pc-windows-msvc"
    return "unknown"


def same_documents(found):
    """Whether the documents are those of this checkout, whatever ends their lines."""
    return all(
        found.get(name, b"").replace(b"\r\n", b"\n") == path.read_bytes().replace(b"\r\n", b"\n")
        for name, path in DOCUMENTS.items()
    )


def try_program(program, folder):
    """Runs the program of this machine. Nothing here opens an audio source."""

    def run(*args):
        child = subprocess.run([program, *args], capture_output=True, text=True, timeout=60, cwd=folder)
        return child.returncode, child.stdout, child.stderr

    status, out, err = run("--version")
    check("--version", (status, out, err) == (0, f"hear {VERSION}\n", ""), stdout=out, stderr=err)
    status, out, err = run("--help")
    check("--help", status == 0 and "Examples:" in out and err == "")
    with wave.open(str(folder / "one second.wav"), "wb") as fixture:
        fixture.setnchannels(1)
        fixture.setsampwidth(2)
        fixture.setframerate(48000)
        fixture.writeframes(bytes(96000))
    status, out, err = run("info", "one second.wav", "--json")
    if status == 0:
        found = json.loads(out)
        check("info on a file", (found["seconds"], found["frames"], found["codec"]) == (1.0, 48000, "pcm_s16le"))
    else:
        # A machine without FFmpeg must hear about it.
        check("info without FFmpeg", status == 1 and json.loads(err)["code"] == "missing_dependency", stderr=err)
    status, out, err = run("record", "5000", "--json")
    refused = json.loads(err)
    check("a refused command", status == 2 and out == "" and refused["code"] == "invalid_input", error=refused)


def check_archive(path):
    target = path.name.removeprefix("hear-").removesuffix(".tar.xz").removesuffix(".zip")
    sidecar = path.with_name(path.name + ".sha256").read_text().split()
    data = path.read_bytes()
    check(f"{path.name}: checksum", sidecar == [digest(data), f"*{path.name}"], sha256=digest(data))

    found = {pathlib.PurePosixPath(name).name: content for name, content in members(path).items()}
    binary = "hear.exe" if "windows" in target else "hear"
    check(f"{path.name}: contents", set(found) == {binary, *DOCUMENTS} and found[binary][1], files=sorted(found))
    check(f"{path.name}: documents", same_documents({name: data for name, (data, _) in found.items()}))
    program = found[binary][0]
    check(f"{path.name}: system", built_for(program) == target, bytes=len(program), sha256=digest(program))
    notices = DOCUMENTS["THIRD-PARTY-LICENSES.txt"].read_text()
    named = sorted({b" ".join(match).decode() for match in CRATE.findall(program)})
    missing = [crate for crate in named if f"\n{crate} (" not in notices]
    check(f"{path.name}: notices of its crates", named and not missing, named=len(named), missing=missing)
    leaked = sorted({match.decode() for match in PRIVATE.findall(program)})
    check(f"{path.name}: nothing private", not leaked, found=leaked)
    if "linux" in target:
        needs = sorted({tuple(map(int, match)) for match in re.findall(rb"GLIBC_(\d+)\.(\d+)", program)})
        check(f"{path.name}: glibc", needs[-1] <= OLDEST_GLIBC, newest=".".join(map(str, needs[-1])))

    if MACHINES.get((platform.system(), platform.machine())) == target:
        with tempfile.TemporaryDirectory(prefix="hear release ") as folder:
            folder = pathlib.Path(folder)
            unpacked = folder / binary
            unpacked.write_bytes(program)
            unpacked.chmod(0o755)
            try_program(unpacked, folder)


def check_npm(path):
    found = {pathlib.PurePosixPath(name).name: content for name, (content, _) in members(path).items()}
    check(f"{path.name}: contents", set(found) == NPM_FILES | set(DOCUMENTS), files=sorted(found))
    check(f"{path.name}: documents", same_documents(found))
    package = json.loads(found["package.json"])
    named = (package["name"], package["version"], package["license"], package["bin"])
    expected = (f"{CONFIG['npm-scope']}/{CONFIG['npm-package']}", VERSION, "Apache-2.0", {"hear": "run-hear.js"})
    check(f"{path.name}: identity", named == expected, found=named)
    release = f"https://github.com/amxv/hear/releases/download/v{VERSION}"
    check(f"{path.name}: source", package["artifactDownloadUrls"] == [release], urls=package["artifactDownloadUrls"])
    # Some systems without an archive of their own are given one that they can run.
    offered = {system: archive["artifactName"] for system, archive in package["supportedPlatforms"].items()}
    built = {target: archive for target, archive in offered.items() if target in archive}
    check(
        f"{path.name}: systems",
        set(built) == set(CONFIG["targets"]) and set(offered.values()) == set(built.values()),
        systems=offered,
    )
    private = sorted({match.decode() for data in found.values() for match in PRIVATE.findall(data)})
    check(f"{path.name}: nothing private", not private, found=private)


directory = pathlib.Path(sys.argv[1])
archives = sorted([*directory.glob("hear-*.tar.xz"), *directory.glob("hear-*.zip")])
check("archives", archives, found=[path.name for path in archives])
for archive in archives:
    check_archive(archive)
for package in directory.glob("hear-npm-package.tar.gz"):
    check_npm(package)
sys.exit(failures > 0)
