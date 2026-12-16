import contextlib
from email.message import Message
import importlib.util
import io
from pathlib import Path
import unittest
from unittest.mock import Mock, patch
from urllib.error import HTTPError
from urllib.request import Request


spec = importlib.util.spec_from_file_location("linux_ci_core", Path(__file__).with_name("linux-ci-core.py"))
assert spec is not None and spec.loader is not None
core = importlib.util.module_from_spec(spec)
spec.loader.exec_module(core)


class Response:
    def __init__(self, headers):
        self.headers = headers

    def __enter__(self):
        return self

    def __exit__(self, *args):
        pass

    def read(self):
        return b"data"


class CoreDownloadTests(unittest.TestCase):
    def test_archive_uses_api_without_fallback_on_success(self):
        with patch.object(core, "get", return_value=b"archive") as get, contextlib.redirect_stderr(io.StringIO()) as log:
            self.assertEqual(core.download_archive(42, 123), b"archive")
        get.assert_called_once_with(f"{core.API}/actions/artifacts/123/zip")
        self.assertIn("GitHub API", log.getvalue())

    def test_archive_falls_back_to_mirror_after_api_failure(self):
        error = HTTPError("https://api.github.com/", 403, "Forbidden", {}, None)
        with patch.object(core, "get", side_effect=[error, b"archive"]) as get, contextlib.redirect_stderr(io.StringIO()) as log:
            self.assertEqual(core.download_archive(42, 123), b"archive")
        self.assertEqual([call.args[0] for call in get.call_args_list], [
            f"{core.API}/actions/artifacts/123/zip",
            f"https://nightly.link/{core.REPO}/actions/runs/42/linux-build.zip",
        ])
        self.assertIn("HTTP 403", log.getvalue())
        self.assertIn("nightly.link", log.getvalue())

    def test_archive_reports_both_failures(self):
        errors = [HTTPError("api", 403, "Forbidden", {}, None), HTTPError("mirror", 500, "Error", {}, None)]
        with patch.object(core, "get", side_effect=errors), contextlib.redirect_stderr(io.StringIO()):
            with self.assertRaisesRegex(RuntimeError, r"GitHub API: HTTP 403.*nightly.link: HTTP 500"):
                core.download_archive(42, 123)

    def test_api_is_authenticated_but_mirror_is_not(self):
        requests = []

        def open_request(request, timeout):
            requests.append(request)
            return Response({"X-RateLimit-Limit": "1000", "X-RateLimit-Remaining": "999"})

        with patch.dict("os.environ", {"GH_TOKEN": "test-secret"}), patch("urllib.request.build_opener", return_value=Mock(open=open_request)), contextlib.redirect_stderr(io.StringIO()) as log:
            core.get(f"{core.API}/actions/runs")
            core.get("https://nightly.link/alexshpunt/herdr-core/archive.zip")
        self.assertEqual(requests[0].get_header("Authorization"), "Bearer test-secret")
        self.assertIsNone(requests[1].get_header("Authorization"))
        self.assertIn("1000", log.getvalue())
        self.assertNotIn("test-secret", log.getvalue())

    def test_api_works_without_token(self):
        opener = Mock()
        opener.open.return_value = Response({})
        with patch.dict("os.environ", {}, clear=True), patch("urllib.request.build_opener", return_value=opener):
            core.get(f"{core.API}/actions/runs")
        request = opener.open.call_args.args[0]
        self.assertIsNone(request.get_header("Authorization"))

    def test_failed_api_request_reports_safe_rate_limit(self):
        headers = Message()
        headers["X-RateLimit-Limit"] = "1000"
        headers["X-RateLimit-Remaining"] = "0"
        headers["X-RateLimit-Reset"] = "123456"
        error = HTTPError(core.API, 403, "Forbidden", headers, None)
        with patch.dict("os.environ", {"GH_TOKEN": "test-secret"}), patch("urllib.request.build_opener", return_value=Mock(open=Mock(side_effect=error))), contextlib.redirect_stderr(io.StringIO()) as log:
            with self.assertRaises(HTTPError):
                core.get(f"{core.API}/actions/runs")
        self.assertIn("1000", log.getvalue())
        self.assertIn("123456", log.getvalue())
        self.assertNotIn("test-secret", log.getvalue())

    def test_cross_origin_redirect_drops_authorization(self):
        request = Request(f"{core.API}/actions/runs", headers={"Authorization": "Bearer test-secret"})
        redirected = core.SafeRedirectHandler().redirect_request(request, None, 302, "Found", {}, "https://example.com/archive")
        self.assertIsNone(redirected.get_header("Authorization"))


if __name__ == "__main__":
    unittest.main()
