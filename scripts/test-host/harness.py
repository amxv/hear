"""Runs a hear binary as a child process and reports checks as JSON lines.

Shared by the live tests of every system. A test script is called with the
absolute path of the binary and, optionally, a directory for its files. Needs
the Python package jsonschema: every object hear prints is checked against the
published schema.
"""

import json
import os
import pathlib
import subprocess
import sys
import tempfile

import jsonschema

HEAR = sys.argv[1]
OUT = pathlib.Path(sys.argv[2] if len(sys.argv) > 2 else tempfile.mkdtemp(prefix="hear-live-"))
ENV = {**os.environ, "TMPDIR": str(OUT)}
OUT.mkdir(parents=True, exist_ok=True)
SCHEMA = json.loads((pathlib.Path(__file__).parents[2] / "schemas/hear-v1.schema.json").read_text())
VALIDATOR = jsonschema.Draft202012Validator(SCHEMA)
failures = 0


def parse(line):
    """Reads one object and checks it against the schema."""
    value = json.loads(line)
    VALIDATOR.validate(value)
    return value


def check(name, passed, **facts):
    """Prints one result. Facts are the measurements behind it."""
    global failures
    failures += not passed
    print(json.dumps({"check": name, "passed": bool(passed), **facts}), flush=True)


def run(*args, env=ENV):
    """Runs hear with --json. Returns its exit status and its one object."""
    child = subprocess.run([HEAR, *args, "--json"], env=env, capture_output=True, text=True, timeout=60)
    try:
        return child.returncode, parse(child.stdout or child.stderr)
    except json.JSONDecodeError as error:
        shown = f"hear {args} exited with {child.returncode}, stdout {child.stdout!r}, stderr {child.stderr!r}"
        raise AssertionError(shown) from error


def start(*args):
    """Starts hear with --events in `args`. Returns it and its first event."""
    child = subprocess.Popen([HEAR, *args], env=ENV, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    return child, parse(child.stdout.readline())


def finish(child):
    """Waits for hear. Returns its last event and its stderr."""
    out, err = child.communicate(timeout=60)
    return [parse(line) for line in out.splitlines()][-1] if out else None, err


def done():
    """Checks that no staging file is left and exits."""
    left = [path.name for path in OUT.iterdir() if path.name.startswith((".hear-", "hear-"))]
    check("nothing left behind", not left, left=left)
    sys.exit(failures > 0)
