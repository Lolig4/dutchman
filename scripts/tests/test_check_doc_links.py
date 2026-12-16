import importlib.util
import json
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch, MagicMock
from urllib.error import HTTPError, URLError
from urllib.parse import urlsplit
from pathlib import Path

SPEC = importlib.util.spec_from_file_location(
    "check_doc_links", Path(__file__).resolve().parent.parent / "check-doc-links.py"
)
mod = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(mod)

class Extract(unittest.TestCase):
    def urls(self, text):
        return [u for u, _ in mod.extract(text)[0]]

    def test_markdown_and_bare(self):
        text = "See [guide](https://github.com/dutchman-cad/dutchman/releases) and\nhttps://dutchmancad.xyz/a, or <https://dutchmancad.xyz/b>."
        self.assertEqual(
            self.urls(text),
            [
                "https://github.com/dutchman-cad/dutchman/releases",
                "https://dutchmancad.xyz/a",
                "https://dutchmancad.xyz/b",
            ],
        )

    def test_line_numbers(self):
        links, _ = mod.extract("a\n\nhttps://dutchmancad.xyz/x\n")
        self.assertEqual(links, [("https://dutchmancad.xyz/x", 3)])

    def test_code_block_curl(self):
        text = "```sh\ncurl -fLO https://github.com/dutchman-cad/dutchman/releases/x.tgz\n```\n"
        self.assertEqual(self.urls(text), ["https://github.com/dutchman-cad/dutchman/releases/x.tgz"])

    def test_variables_expand(self):
        text = (
            "```sh\n"
            "VERSION=1.2.3 TARGET=linux\n"
            "base=https://github.com/dutchman-cad/dutchman/releases/download/v$VERSION\n"
            'curl -fLO "$base/dutchman-$VERSION-${TARGET}.tar.gz"\n'
            "```\n"
        )
        self.assertEqual(
            self.urls(text),
            [
                "https://github.com/dutchman-cad/dutchman/releases/download/v1.2.3/dutchman-1.2.3-linux.tar.gz",
            ],
        )

    def test_unresolved_variable_and_placeholder_skipped(self):
        links, skipped = mod.extract(
            "curl https://dutchmancad.xyz/$UNKNOWN/a\nhttps://dutchmancad.xyz/v<name>\nhttps://dutchmancad.xyz/vX.Y.Z\n"
        )
        self.assertEqual(links, [])
        self.assertEqual(len(skipped), 3)

    def test_variables_reset_between_blocks(self):
        links, skipped = mod.extract("```\nV=1\n```\n```\nhttps://dutchmancad.xyz/$V\n```\n")
        self.assertEqual(links, [])
        self.assertEqual(len(skipped), 1)


class Domains(unittest.TestCase):
    def test_filter(self):
        yes = [
            "https://github.com/dutchman-cad/dutchman/releases",
            "https://dutchmancad.xyz/",
            "https://fixtures.dutchmancad.xyz/booklet.pdf",
        ]
        no = [
            "https://github.com/other/repo",
            "https://example.com/dutchmancad.xyz",
            "https://notdutchmancad.xyz/",
            "https://github.com/dutchman-cadx/x",
        ]
        for url in yes:
            self.assertTrue(mod.is_checked(url), url)
        for url in no:
            self.assertFalse(mod.is_checked(url), url)

    def test_fragment_ignored(self):
        self.assertEqual(mod.strip_fragment("https://dutchmancad.xyz/a#b"), "https://dutchmancad.xyz/a")


class Network(unittest.TestCase):
    def setUp(self):
        self.base = "https://dutchmancad.xyz"
        self.hits = {}
        self.requests = []
        transport = patch.object(mod.urllib.request, "urlopen", side_effect=self.respond)
        self.urlopen = transport.start()
        self.addCleanup(transport.stop)
        sleep = patch.object(mod.time, "sleep")
        self.sleep = sleep.start()
        self.addCleanup(sleep.stop)

    def respond(self, request, *, timeout):
        self.assertGreater(timeout, 0)
        path = urlsplit(request.full_url).path
        self.requests.append(request)
        self.hits[path] = self.hits.get(path, 0) + 1
        code = {"/ok": 200, "/gone": 404, "/redirect": 200, "/limited": 429,
                "/nohead": 405 if request.method == "HEAD" else 200,
                "/flaky": 503 if self.hits[path] == 1 else 200}[path]
        if code >= 400:
            raise HTTPError(request.full_url, code, "synthetic response", {}, None)
        response = MagicMock()
        response.__enter__.return_value = SimpleNamespace(status=code)
        return response

    def check(self, path):
        return mod.check_url(self.base + path, timeout=5, backoff=(0.01, 0.01))[0]

    def test_ok(self):
        self.assertEqual(self.check("/ok"), mod.OK)

    def test_404_fails(self):
        self.assertEqual(self.check("/gone"), mod.FAIL)

    def test_redirect_resolved_by_urlopen_passes(self):
        self.assertEqual(self.check("/redirect"), mod.OK)

    def test_429_warns(self):
        self.hits.clear()
        self.assertEqual(self.check("/limited"), mod.WARN)
        self.assertEqual(self.hits["/limited"], 3)
        self.assertEqual(self.sleep.call_count, 2)

    def test_head_refused_falls_back_to_get(self):
        self.assertEqual(self.check("/nohead"), mod.OK)
        self.assertEqual([r.method for r in self.requests], ["HEAD", "GET"])
        self.assertEqual(self.requests[-1].get_header("Range"), "bytes=0-0")

    def test_5xx_retried_once(self):
        self.hits.clear()
        self.assertEqual(self.check("/flaky"), mod.OK)

    def test_network_error_warns(self):
        self.urlopen.side_effect = URLError("synthetic connection failure")
        state, _ = mod.check_url(self.base + "/ok", timeout=1)
        self.assertEqual(state, mod.WARN)

    def test_cache_reuse(self):
        self.hits.clear()
        cache = {}
        url = self.base + "/ok"
        mod.check_urls([url], cache, now=1000.0)
        self.assertEqual(self.hits["/ok"], 1)
        again = mod.check_urls([url], cache, now=1000.0 + 3600)
        self.assertEqual(again[url], (mod.OK, "cached"))
        self.assertEqual(self.hits["/ok"], 1)
        mod.check_urls([url], cache, now=1000.0 + 25 * 3600)
        self.assertEqual(self.hits["/ok"], 2)

    def test_failures_not_cached(self):
        cache = {}
        mod.check_urls([self.base + "/gone"], cache, now=1.0)
        self.assertEqual(cache, {})

    def test_main_exit_codes_and_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            good = Path(tmp) / "good.md"
            bad = Path(tmp) / "bad.md"
            good.write_text("nothing to check here\n")
            bad.write_text("x\n")
            cache = str(Path(tmp) / "c" / "cache.json")
            self.assertEqual(mod.main(["--cache", cache, "--files", str(good)]), 0)
            self.assertTrue(json.loads(Path(cache).read_text()) == {})


if __name__ == "__main__":
    unittest.main()
