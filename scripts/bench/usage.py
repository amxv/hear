"""What a running process uses, on Linux and macOS."""

import ctypes
import os
import pathlib
import sys


def usage(pid):
    """Processor seconds, KiB of memory and bytes written of a running process.

    The memory is what is resident on Linux. macOS compresses idle memory, which
    lowers the resident size at random, so there it is the footprint."""
    if sys.platform == "darwin":
        system = ctypes.CDLL("/usr/lib/libSystem.dylib")
        base = (ctypes.c_uint32 * 2)()
        system.mach_timebase_info(base)
        data = (ctypes.c_uint64 * 64)()
        assert system.proc_pid_rusage(pid, 2, data) == 0
        fields = data[2:]
        return (fields[0] + fields[1]) * base[0] / base[1] / 1e9, fields[7] // 1024, fields[17]
    process = pathlib.Path(f"/proc/{pid}")
    fields = (process / "stat").read_text().rsplit(")", 1)[1].split()
    ticks = (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")
    counts = dict(line.split(": ") for line in (process / "io").read_text().splitlines())
    return ticks, int(fields[21]) * os.sysconf("SC_PAGE_SIZE") // 1024, int(counts["write_bytes"])
