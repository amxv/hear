#!/usr/bin/env python3
"""Writes text stubs (.tbd) for the macOS libraries hear links.

usage: macos-stubs.py DIRECTORY < LINK_LOG

Reads lld's undefined-symbol errors and declares each symbol in the library
that provides it. See build-macos.sh.
"""

import pathlib
import re
import sys

FRAMEWORKS = "/System/Library/Frameworks"
# First match wins. libSystem provides everything else.
LIBRARIES = [
    ("libobjc", "/usr/lib/libobjc.A.dylib", r"_objc_|_OBJC_(CLASS|METACLASS)_\$_NSObject$|_class_|_sel_|_object_|_method_|_ivar_|_protocol_|_imp_"),
    ("AudioToolbox", None, r"_Audio(Unit|Component|OutputUnit|Queue|File|Converter)"),
    ("CoreAudio", None, r"_Audio|_OBJC_CLASS_\$_CA"),
    ("CoreFoundation", None, r"_CF|_kCF|___CF"),
    ("Foundation", f"{FRAMEWORKS}/Foundation.framework/Versions/C/Foundation", r"_NS|_OBJC_CLASS_\$_NS"),
    ("libiconv", "/usr/lib/libiconv.2.dylib", r"_iconv"),
    ("libSystem", "/usr/lib/libSystem.B.dylib", r""),
]

root = pathlib.Path(sys.argv[1])
symbols = sorted(set(re.findall(r"error: undefined symbol: (\S+)", sys.stdin.read())))
exports = {name: [] for name, _, _ in LIBRARIES}
for symbol in symbols:
    exports[next(name for name, _, pattern in LIBRARIES if re.match(pattern, symbol))].append(symbol)

for name, install_name, _ in LIBRARIES:
    if name.startswith("lib"):
        paths = [root / f"{name}.tbd"]
        if name == "libSystem":
            paths += [root / "libc.tbd", root / "libm.tbd"]
    else:
        paths = [root / f"{name}.framework" / f"{name}.tbd"]
        paths[0].parent.mkdir(exist_ok=True)
        install_name = install_name or f"{FRAMEWORKS}/{name}.framework/Versions/A/{name}"
    targets = "[ x86_64-macos, arm64-macos ]"
    names = ", ".join(f"'{symbol}'" for symbol in exports[name])
    body = f"exports:\n  - targets: {targets}\n    symbols: [ {names} ]\n" if names else ""
    text = (
        f"--- !tapi-tbd\ntbd-version: 4\ntargets: {targets}\ninstall-name: '{install_name}'\n{body}...\n"
    )
    for path in paths:
        path.write_text(text)
