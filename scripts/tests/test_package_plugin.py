"""The plugin archive carries its manifest's images and the importer's file types."""
import hashlib
import json
import tomllib
import os
import re
from pathlib import Path
import subprocess
import tempfile
import unittest
import zipfile

ROOT = Path(__file__).resolve().parents[2]


class PluginPackage(unittest.TestCase):
    def test_update_manifest_and_release_assets(self):
        manifest = json.loads((ROOT / "crates/dutchman-plugin/plugin.json").read_text())
        self.assertEqual(manifest["updates"]["github"], "dutchman-cad/dutchman")
        workflow = (ROOT / ".github/workflows/release.yml").read_text()
        expected = workflow.split("          expected=(", 1)[1].split(")", 1)[0]
        version = "0.5.3"
        assets = re.findall(r'"([^"\n]+)"', expected)
        assets = [name.replace("$VERSION", version) for name in assets]
        # SolidCraft's documented rule: exact id.zip or id-version.zip;
        # platform suffixes and the legacy dutchman-plugin name do not match.
        matches = [name for name in assets
                   if name in (f"{manifest['id']}.zip", f"{manifest['id']}-{version}.zip")]
        self.assertEqual(matches, [f"dutchman-{version}.zip"])
        # The candidate build packages the plugin; the release promotes that artifact.
        build = (ROOT / ".github/workflows/release-build.yml").read_text()
        upload = build.split("name: dutchman-plugin", 1)[1].split("\n\n", 1)[0]
        self.assertIn("plugin-out/dutchman-${{ env.VERSION }}.zip\n", upload)
        self.assertIn("plugin-out/dutchman-${{ env.VERSION }}.zip.sha256", upload)
        download = workflow.split("name: dutchman-plugin", 1)[1].split("\n\n", 1)[0]
        self.assertIn("path: artifacts/plugin", download)
        self.assertIn('! -f "$file.sha256"', workflow)
        self.assertIn('m.get("updates", {}).get("github")', workflow)

    def assert_update_offers(self, main, legacy):
        """SolidCraft refuses a package below its minimum host, and offers updates only to an
        installed manifest that names a repository. It always downloads the main package."""
        def version(text):
            return tuple(map(int, text.split(".")))

        for host, installed, offered in (
            ("0.51.2", None, False),
            ("0.52.0", legacy, False),
            ("0.54.1", legacy, False),
            ("0.55.0", main, True),
            ("0.62.0", main, True),
        ):
            with self.subTest(host=host):
                usable = [m for m in (main, legacy)
                          if version(m["min_host_version"]) <= version(host)]
                # The main package where it installs, else the legacy one.
                self.assertEqual(usable[0] if usable else None, installed)
                self.assertEqual("updates" in (installed or {}), offered)

    def test_icon_ships_in_unversioned_and_release_archives(self):
        # Component assembly is tested separately. Isolate the packaging step with
        # a synthetic wasm-tools stand-in; no compiler or CAD files are needed.
        with tempfile.TemporaryDirectory() as directory:
            folder = Path(directory)
            core = folder / "core.wasm"
            core.write_bytes(b"\0asm\1\0\0\0")
            tool = folder / "wasm-tools"
            tool.write_text(
                "#!/usr/bin/env python3\n"
                "from pathlib import Path\n"
                "import sys\n"
                "args = sys.argv[1:]\n"
                "if args[0] == 'print': print('(module)')\n"
                "elif args[:2] == ['component', 'new']:\n"
                "    Path(args[args.index('-o') + 1]).write_bytes(b'component fixture')\n"
                "elif args[:2] == ['component', 'wit']:\n"
                "    print('  import craft:plugin/source@0.1.0;')\n"
                "else: sys.exit(2)\n"
            )
            tool.chmod(0o700)
            for version in (None, "0.3.1"):
                with self.subTest(version=version):
                    out = folder / (version or "unversioned")
                    args = ["bash", str(ROOT / "scripts/package-plugin.sh"), str(core), str(out)]
                    if version:
                        args.append(version)
                    subprocess.run(args, env={**os.environ, "WASM_TOOLS": str(tool)},
                                   check=True, capture_output=True, text=True, timeout=10)
                    name = f"dutchman-plugin-{version}.zip" if version else "dutchman-plugin.zip"
                    archive = out / name
                    with zipfile.ZipFile(archive) as package:
                        manifest = json.loads(package.read("plugin.json"))
                        self.assertEqual(manifest["updates"]["github"], "dutchman-cad/dutchman")
                        entries = manifest["runtime"]["entries"] + manifest["runtime"]["commands"]
                        self.assertTrue(entries)
                        for entry in entries:
                            icon = entry["input_schema"]["x-solidcraft-icon"]
                            self.assertEqual(icon, "icons/dutchman.svg")
                            expected = (ROOT / "crates/dutchman-plugin" / icon).read_bytes()
                            self.assertEqual(package.read(icon), expected)
                            self.assertEqual((out / icon).read_bytes(), expected)
                        self.assertEqual(package.read("dutchman.wasm"), b"component fixture")
                        # The packaged importer offers the same files as the source manifest,
                        # Solid Edge parts, sheet metal and assemblies among them.
                        source = json.loads((ROOT / "crates/dutchman-plugin/plugin.json").read_text())
                        importer = manifest["runtime"]["entries"][0]
                        self.assertEqual(importer["kind"], "importer")
                        self.assertEqual(importer["extensions"],
                                         source["runtime"]["entries"][0]["extensions"])
                        for extension in ("par", "psm", "asm"):
                            self.assertIn(extension, importer["extensions"])
                        workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())
                        expected_version = version or workspace["workspace"]["package"]["version"]
                        self.assertEqual(manifest["version"], expected_version)
                    legacy_name = name.removesuffix(".zip") + "-solidcraft-0.52-0.54.zip"
                    with zipfile.ZipFile(out / legacy_name) as legacy:
                        old_manifest = json.loads(legacy.read("plugin.json"))
                        self.assertEqual(old_manifest["min_host_version"], "0.52.0")
                        extensions = old_manifest["runtime"]["entries"][0]["extensions"]
                        self.assertIn("onshapebundle", extensions)
                        self.assertNotIn("onshape-bundle", extensions)
                        self.assertEqual(legacy.read("dutchman.wasm"), b"component fixture")
                        self.assertEqual(old_manifest["version"], expected_version)
                        expected_legacy = json.loads(json.dumps(manifest))
                        expected_legacy["min_host_version"] = "0.52.0"
                        del expected_legacy["updates"]
                        expected_legacy["runtime"]["entries"][0]["extensions"].remove("onshape-bundle")
                        self.assertEqual(old_manifest, expected_legacy)
                    self.assert_update_offers(manifest, old_manifest)
                    legacy_archive = out / legacy_name
                    checksum = (out / f"{legacy_name}.sha256").read_text().split()
                    self.assertEqual(checksum, [hashlib.sha256(legacy_archive.read_bytes()).hexdigest(), legacy_name])
                    self.assertIn("onshape-bundle", manifest["runtime"]["entries"][0]["extensions"])
                    self.assertEqual(manifest["min_host_version"], "0.55.0")
                    if version:
                        alias = out / f"dutchman-{version}.zip"
                        self.assertEqual(alias.read_bytes(), archive.read_bytes())
                        checksum = alias.with_suffix(".zip.sha256").read_text().split()
                        self.assertEqual(checksum, [hashlib.sha256(alias.read_bytes()).hexdigest(), alias.name])
                        digest = (out / f"{name}.sha256").read_text().split()[0]
                        self.assertEqual(digest, hashlib.sha256(archive.read_bytes()).hexdigest())


if __name__ == "__main__":
    unittest.main()
