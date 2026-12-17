#!/usr/bin/env python3
"""Inspect and signal a native-job-owned fixture without trusting a reusable PID."""
import json
import os
import signal
import sys
from pathlib import Path
from typing import TypedDict


PROC_ROOT = Path('/proc')


class Identity(TypedDict):
    pid: int
    state: str
    ppid: int
    pgid: int
    startTicks: int
    cgroup: str


def identity(pid: int, proc_root: Path = PROC_ROOT) -> Identity:
    proc = proc_root / str(pid)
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


def observe_core(pid: int, parent: int, cgroup: str, executable: str, socket: str, runtime: str) -> dict[str, object]:
    # Pin the process and its proc directory before reading the private fixture environment.
    fd = os.pidfd_open(pid)
    proc_fd = None
    try:
        proc_fd = os.open(f'/proc/{pid}', os.O_RDONLY | os.O_DIRECTORY)
        signal.pidfd_send_signal(fd, 0)
        before = identity(pid)
        exe = os.readlink('exe', dir_fd=proc_fd)
        if before['ppid'] != parent or before['cgroup'] != cgroup or exe != executable:
            raise RuntimeError('not the owned fixture Core; refusing observation')
        env_fd = os.open('environ', os.O_RDONLY, dir_fd=proc_fd)
        with os.fdopen(env_fd, 'rb') as env_file:
            values = dict(item.split(b'=', 1) for item in env_file.read().split(b'\0') if b'=' in item)
        signal.pidfd_send_signal(fd, 0)
        after = identity(pid)
        if any(before[key] != after[key] for key in ('pid', 'ppid', 'pgid', 'startTicks', 'cgroup')):
            raise RuntimeError('fixture Core identity changed during observation')
        guard = {'HC_NO_AUTOSTART': values.get(b'HC_NO_AUTOSTART') == b'1',
                 'HC_SOCKET': values.get(b'HC_SOCKET') == os.fsencode(socket),
                 'XDG_RUNTIME_DIR': values.get(b'XDG_RUNTIME_DIR') == os.fsencode(runtime)}
        return {**before, 'executable': exe, 'socket': socket, 'guard': guard}
    finally:
        if proc_fd is not None:
            os.close(proc_fd)
        os.close(fd)


def remaining(pgid: int, cgroup: str, executable: str, proc_root: Path = PROC_ROOT) -> list[dict[str, int | str]]:
    found: list[dict[str, int | str]] = []
    uid = os.getuid()
    for proc in proc_root.iterdir():
        if not proc.name.isdecimal():
            continue
        try:
            if proc.stat().st_uid != uid:
                continue
            item = identity(int(proc.name), proc_root)
            if item['state'] == 'Z' or (item['pgid'] != pgid and item['cgroup'] != cgroup):
                continue
            exe = str((proc / 'exe').readlink())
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
    elif action == 'observe-core':
        print(json.dumps(observe_core(int(sys.argv[2]), int(sys.argv[3]), *sys.argv[4:8])))
    elif action == 'remaining':
        print(json.dumps(remaining(int(sys.argv[2]), sys.argv[3], sys.argv[4])))
    else:
        raise ValueError(f'unknown action: {action}')


if __name__ == '__main__':
    main()
