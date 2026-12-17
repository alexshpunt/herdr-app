#!/usr/bin/env python3
"""Inspect and signal a native-job-owned fixture without trusting a reusable PID."""
import json
import os
import signal
import sys
from pathlib import Path
from typing import TypedDict


class Identity(TypedDict):
    pid: int
    state: str
    ppid: int
    pgid: int
    startTicks: int
    cgroup: str


def identity(pid: int) -> Identity:
    proc = Path('/proc') / str(pid)
    stat = (proc / 'stat').read_text().rsplit(')', 1)[1].split()
    return {'pid': pid, 'state': stat[0], 'ppid': int(stat[1]), 'pgid': int(stat[2]),
            'startTicks': int(stat[19]), 'cgroup': (proc / 'cgroup').read_text().strip()}


def terminate(pid: int, start: int, cgroup: str, parent: int, script: str) -> None:
    # The descriptor pins the target even if the numeric PID is subsequently reused.
    fd = os.pidfd_open(pid)
    try:
        current = identity(pid)
        args = (Path('/proc') / str(pid) / 'cmdline').read_bytes().split(b'\0')
        if (current['startTicks'] != start or current['cgroup'] != cgroup or
                current['pgid'] != pid or current['ppid'] != parent or
                len(args) < 4 or args[1] != os.fsencode(script) or args[3] != b'serve'):
            raise RuntimeError('fixture identity changed; refusing signal')
        signal.pidfd_send_signal(fd, signal.SIGTERM)
    finally:
        os.close(fd)


def remaining(pgid: int, executable: str) -> list[dict[str, int | str]]:
    found: list[dict[str, int | str]] = []
    uid = os.getuid()
    for proc in Path('/proc').iterdir():
        if not proc.name.isdecimal():
            continue
        try:
            if proc.stat().st_uid != uid:
                continue
            item = identity(int(proc.name))
            if item['state'] == 'Z':
                continue
            exe = os.readlink(proc / 'exe')
            if item['pgid'] == pgid or exe.removesuffix(' (deleted)') == executable:
                found.append({'pid': item['pid'], 'startTicks': item['startTicks'],
                              'cgroup': item['cgroup'], 'executable': exe})
        except FileNotFoundError:
            continue
    return found


def main():
    action = sys.argv[1]
    if action == 'identity':
        print(json.dumps(identity(int(sys.argv[2]))))
    elif action == 'terminate':
        terminate(int(sys.argv[2]), int(sys.argv[3]), sys.argv[4], int(sys.argv[5]), sys.argv[6])
    elif action == 'remaining':
        print(json.dumps(remaining(int(sys.argv[2]), sys.argv[3])))
    else:
        raise ValueError(f'unknown action: {action}')


if __name__ == '__main__':
    main()
