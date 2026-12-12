"""Run with python -m unittest discover -s scripts/perf -p test_recorder.py."""

import contextlib
import importlib.machinery
import importlib.util
import io
import json
import os
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
loader = importlib.machinery.SourceFileLoader("recorder", os.path.join(HERE, "recorder"))
recorder = importlib.util.module_from_spec(importlib.util.spec_from_loader("recorder", loader))
loader.exec_module(recorder)


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)


def fake_process(root, pid, ppid, comm, args, ticks=0, rss_pages=0):
    """A /proc/<pid> with the stat fields the recorder reads (utime 14, stime 15, start 22, rss 24)."""
    fields = ["S", str(ppid)] + ["0"] * 9 + [str(ticks), "0"] + ["0"] * 6 + ["5", "0", str(rss_pages)]
    write(f"{root}/{pid}/stat", f"{pid} ({comm}) " + " ".join(fields))
    with open(f"{root}/{pid}/cmdline", "wb") as f:
        f.write(b"\0".join(a.encode() for a in args) + b"\0")


class RecorderTest(unittest.TestCase):
    def test_pis_get_their_terminal_and_helpers_by_kind(self):
        with tempfile.TemporaryDirectory() as root:
            fake_process(root, 10, 1, "pi", ["pi", "--secret-token", "abc"], ticks=100, rss_pages=2560)
            fake_process(root, 11, 10, "MainThread", ["/usr/bin/node", "/x/pi-clanker/src/broker-worker.ts"], ticks=50)
            fake_process(root, 12, 10, "MainThread", ["/usr/bin/node", "/x/linear-axi/dist/worker.js"])
            fake_process(root, 13, 10, "hc", ["hc", "events", "--terminal", "t7", "--doc", "x"])
            fake_process(root, 14, 12, "bash", ["bash", "-c", "echo token"])
            fake_process(root, 20, 1, "pi", ["pi"])  # no `hc events` child: terminal unknown
            fake_process(root, 30, 1, "hc", ["/root/.local/bin/hc", "connect"])  # no Pi owns it
            fake_process(root, 40, 1, "herdr-core", [os.path.expanduser("~/.local/bin/herdr-core"), "serve"], ticks=7)
            fake_process(root, 41, 1, "herdr-core", ["/tmp/preview/herdr-core", "serve"])
            fake_process(root, 50, 1, "sshd", ["sshd"])
            records = recorder.wsl_records(root)
            self.assertEqual(sorted(r["kind"] for r in records), sorted(
                ["pi", "pi", "pi-clanker-broker", "linear-axi", "hc-events", "other", "hc-connect", "core-serve", "core-serve-other"]))
            pct = {r["key"]: 10.0 for r in records}
            procs, pi, total, helpers, loose = recorder.wsl_block(records, pct)
            self.assertEqual(set(pi), {"t7", "unattributed"})
            self.assertEqual(set(pi["t7"]["helpers"]), {"pi-clanker-broker", "linear-axi", "hc-events", "other"})
            self.assertAlmostEqual(pi["t7"]["rss_mb"], 2560 * recorder.PAGE / recorder.MB)
            self.assertEqual(pi["unattributed"]["helpers"], {})
            self.assertEqual((total["n"], total["cpu"]), (2, 20.0))
            self.assertEqual(set(loose), {"hc-connect"})
            self.assertEqual(helpers["hc-connect"]["n"], 1)
            self.assertEqual(set(procs), {"core-serve", "core-serve-other"})
            self.assertNotIn("secret", json.dumps(records, default=str))

    def test_cpu_is_percent_of_one_core_over_the_interval(self):
        cpu = recorder.Cpu()
        self.assertEqual(cpu.update({"a": 10.0}, 100.0), {})
        out = cpu.update({"a": 12.5, "new": 1.0}, 105.0)
        self.assertAlmostEqual(out["a"], 50.0)
        self.assertAlmostEqual(out["new"], 20.0)

    def test_terminals_of_other_machines_are_not_this_core_s(self):
        counts = recorder.count_terminals([
            {"address": "t1", "state": "live", "status": "working"},
            {"address": "t2", "state": "live", "status": "done"},
            {"address": "t3", "state": "live"},
            {"address": "t4", "state": "asleep", "status": "idle"},
            {"address": "laptop-wsl/t1", "state": "live", "status": "working"},
        ])
        self.assertEqual(counts, {"live_terminals": 3, "live_agents": 2, "working_agents": 1})

    def test_windows_block(self):
        cpu = recorder.Cpu()
        proc = lambda cpu_s: {"pid": 1, "st": 5, "kind": "herdr-app", "cpu": cpu_s, "rss_mb": 200.0, "commit_mb": 250.0}
        reader = lambda cpu_s: {"pid": 2, "st": 6, "kind": "reader", "cpu": cpu_s, "rss_mb": 90.0}
        first = {"sw": 10.0, "avail_mb": 5000, "procs": [proc(100.0), reader(1.0)], "terminals": []}
        second = {"sw": 15.0, "avail_mb": 4900, "procs": [proc(102.0), reader(1.1)], "terminals": [],
                  "vmmem": {"rss_mb": 8000.0, "commit_mb": 9000.0}}
        recorder.win_block(first, cpu)
        block, reader_out, counts = recorder.win_block(second, cpu)
        self.assertAlmostEqual(block["procs"]["herdr-app"]["cpu"], 40.0)
        self.assertEqual(block["procs"]["herdr-app"]["commit_mb"], 250.0)
        self.assertEqual((block["avail_mb"], block["vmmem_wsl_commit_mb"]), (4900, 9000.0))
        self.assertAlmostEqual(reader_out["cpu"], 2.0)
        self.assertEqual(counts["live_terminals"], 0)

    def test_bench_counters_are_merged_when_fresh(self):
        with tempfile.TemporaryDirectory() as root:
            path = os.path.join(root, "bench.jsonl")
            self.assertEqual(recorder.read_bench(None, 1000), {"status": "unset"})
            self.assertEqual(recorder.read_bench(path, 1000), {"status": "missing"})
            write(path, "")
            self.assertEqual(recorder.read_bench(path, 1000), {"status": "empty"})
            write(path, '{"t":990,"window":1,"window_ms":9.5}\n{"t":998,"window":3,"window_ms":12.5,"frame_ms":14.25}\n')
            self.assertEqual(recorder.read_bench(path, 1000),
                             {"status": "ok", "window": 3, "window_ms": 12.5, "frame_ms": 14.25})
            self.assertEqual(recorder.read_bench(path, 1100), {"status": "stale", "age_s": 102})

    def test_bench_reads_a_long_latest_line_and_ignores_an_incomplete_tail(self):
        with tempfile.TemporaryDirectory() as root:
            path = os.path.join(root, "bench.jsonl")
            mods = {f"mod-{i}": {"scripts": i, "script_ms": i / 10} for i in range(300)}
            write(path, json.dumps({"t": 990, "scripts": 1}) + "\n" +
                  json.dumps({"t": 998, "scripts": 300, "mods": mods}) + "\n{\"t\":")
            self.assertEqual(recorder.read_bench(path, 1000),
                             {"status": "ok", "scripts": 300, "mods": mods})

    def test_summary_mod_shares_use_total_time_and_zero_for_absent_mods(self):
        with tempfile.TemporaryDirectory() as root:
            path = os.path.join(root, "mods.jsonl")
            rows = [
                {"t": 1, "time": "one", "bench": {"status": "ok", "script_ms": 10,
                    "mods": {"a": {"scripts": 2, "script_ms": 4}}}},
                {"t": 2, "time": "two", "bench": {"status": "ok", "script_ms": 30,
                    "mods": {"b": {"scripts": 3, "script_ms": 9}}}},
                {"t": 3, "time": "three", "bench": {"status": "missing"}},
                {"t": 4, "time": "four", "bench": {"status": "ok", "script_ms": 100}},
            ]
            write(path, "".join(json.dumps(row) + "\n" for row in rows))
            summary = recorder.summarize(path)
            self.assertEqual(summary["fields"]["bench.mods.a.script_ms"], {"n": 2, "median": 2, "p95": 4})
            self.assertEqual(summary["fields"]["bench.mods.b.scripts"], {"n": 2, "median": 1.5, "p95": 3})
            self.assertEqual(summary["mod_script_share_pct"], {"a": 10, "b": 22.5})
            self.assertIn("| a | 10 |", capture(recorder.cmd_summary,
                type("A", (), {"file": path, "start": None, "end": None, "json": False})))
            cut = recorder.summarize(path, start=2, end=2)
            self.assertEqual(cut["mod_script_share_pct"], {"b": 30})

    def test_old_recordings_have_no_mod_shares(self):
        with tempfile.TemporaryDirectory() as root:
            path = self.fixture(root, "old.jsonl", [1, 2])
            self.assertEqual(recorder.summarize(path).get("mod_script_share_pct", {}), {})

    def test_windows_bench_paths_map_to_wsl(self):
        self.assertEqual(recorder.wsl_path(r"C:\Users\Me\bench.jsonl"), "/mnt/c/Users/Me/bench.jsonl")
        self.assertEqual(recorder.wsl_path("/tmp/bench.jsonl"), "/tmp/bench.jsonl")

    def fixture(self, root, name, cpu_values, marks=()):
        path = os.path.join(root, name)
        with open(path, "w") as f:
            for i, v in enumerate(cpu_values):
                row = {"t": 1000 + 5 * i, "time": recorder.iso(1000 + 5 * i), "interval_s": 5.0,
                       "win": {"procs": {"herdr-app": {"cpu": v, "rss_mb": 200.0}}, "error": "x"},
                       "bench": {"status": "missing"}, "flag": True}
                if i == 2:
                    row["only_here"] = 1.0
                f.write(json.dumps(row) + "\n")
            for t, note in marks:
                f.write(json.dumps({"t": t, "time": recorder.iso(t), "mark": note}) + "\n")
        return path

    def test_summary_is_median_and_p95_per_numeric_field_over_a_window(self):
        with tempfile.TemporaryDirectory() as root:
            path = self.fixture(root, "a.jsonl", [10, 20, 30, 40, 100], marks=[(1007, "lagging now")])
            s = recorder.summarize(path)
            self.assertEqual(s["samples"], 5)
            cpu = s["fields"]["win.procs.herdr-app.cpu"]
            self.assertEqual((cpu["n"], cpu["median"], cpu["p95"]), (5, 30, 100))
            self.assertEqual(s["fields"]["win.procs.herdr-app.rss_mb"]["median"], 200.0)
            self.assertEqual(s["fields"]["only_here"]["n"], 1)
            self.assertEqual([m["mark"] for m in s["marks"]], ["lagging now"])
            for skipped in ("t", "time", "win.error", "bench.status", "flag"):
                self.assertNotIn(skipped, s["fields"])
            cut = recorder.summarize(path, start=1005, end=1015)
            self.assertEqual(cut["samples"], 3)
            self.assertEqual(cut["fields"]["win.procs.herdr-app.cpu"]["median"], 30)
            self.assertEqual(recorder.parse_time(recorder.iso(1005)), 1005.0)
            self.assertEqual(recorder.parse_time("1005"), 1005.0)

    def test_compare_prints_per_field_delta_of_two_summaries(self):
        with tempfile.TemporaryDirectory() as root:
            a = self.fixture(root, "a.jsonl", [10, 10, 10])
            b = self.fixture(root, "b.jsonl", [5, 5, 5, 5])
            saved = os.path.join(root, "b-summary.json")
            write(saved, json.dumps(recorder.summarize(b)))
            for second in (b, saved):  # a recording, or a saved `summary --json`
                args = type("A", (), {"a": a, "b": second})
                out = capture(recorder.cmd_compare, args)
                row = next(l for l in out.splitlines() if l.startswith("| win.procs.herdr-app.cpu "))
                self.assertEqual([c.strip() for c in row.strip("|").split("|")],
                                 ["win.procs.herdr-app.cpu", "10", "5", "-5", "-50.0%", "10", "5", "-5", "-50.0%"])
                only = next(l for l in out.splitlines() if l.startswith("| only_here "))
                self.assertIn("| 1 | 1 | 0 | +0.0% |", only)


def capture(fn, *args):
    buf = io.StringIO()
    with contextlib.redirect_stdout(buf):
        fn(*args)
    return buf.getvalue()


if __name__ == "__main__":
    unittest.main()
