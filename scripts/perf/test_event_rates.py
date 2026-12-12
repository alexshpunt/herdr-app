"""Run with python -m unittest discover -s scripts/perf -p test_event_rates.py."""

import importlib.machinery
import importlib.util
import os
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
loader = importlib.machinery.SourceFileLoader("event_rates", os.path.join(HERE, "event_rates"))
event_rates = importlib.util.module_from_spec(importlib.util.spec_from_loader("event_rates", loader))
loader.exec_module(event_rates)


class EventRatesRoutingTest(unittest.TestCase):
    def run_cli(self, options):
        inherited = {"HC_SOCKET": "/live/core.sock", "HC_SESSION": "live", "HC_SCOPE": "live",
                     "HC_TERMINAL_ID": "t1", "HC_TERMINAL_SOCKET": "/live/terminal.sock", "PATH": "/bin"}
        with mock.patch.dict(os.environ, inherited, clear=True), \
             mock.patch("sys.argv", ["event_rates", *options, "out.jsonl", "1"]), \
             mock.patch.object(event_rates.subprocess, "Popen", side_effect=RuntimeError("captured")) as popen:
            with self.assertRaises(RuntimeError):
                event_rates.main()
        return popen.call_args.kwargs["env"]

    def test_default_does_not_inherit_core_or_terminal_context(self):
        self.assertEqual(self.run_cli([]), {"PATH": "/bin"})

    def test_explicit_socket_selects_private_core_without_other_context(self):
        self.assertEqual(self.run_cli(["--socket", "/private/runtime/core.sock"]),
                         {"PATH": "/bin", "HC_SOCKET": "/private/runtime/core.sock"})


if __name__ == "__main__":
    unittest.main()
