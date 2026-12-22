#!/usr/bin/env python3
"""Notes when a Linux machine takes a processor away for a moment.

usage: sudo -n chrt --fifo 99 python3 stalls.py

Runs one process per processor, each of which sleeps for 2 ms again and again. At
this priority only the kernel or the host of a virtual machine can hold one up, not
what the tests do. Prints a JSON line for each hold of 4 ms or longer: when it ended
on the monotonic clock, how long it was and on which processor. Ends with its stdin.
"""

import json
import os
import sys
import time

BEAT = 0.002
SHORTEST = 0.004


def watch(cpu):
    os.sched_setaffinity(0, {cpu})
    parent = os.getppid()
    last = time.monotonic()
    while os.getppid() == parent:
        time.sleep(BEAT)
        now = time.monotonic()
        held = now - last - BEAT
        if held >= SHORTEST:
            line = {"end": round(now, 4), "held": round(held, 4), "cpu": cpu}
            os.write(1, (json.dumps(line) + "\n").encode())
        last = now


for cpu in sorted(os.sched_getaffinity(0)):
    if os.fork() == 0:
        watch(cpu)
        os._exit(0)
print(json.dumps({"ready": True}), flush=True)
sys.stdin.read()
