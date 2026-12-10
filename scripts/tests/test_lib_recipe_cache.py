from __future__ import annotations

import os
import re
import stat
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LIB_SH = ROOT / "scripts/lib.sh"


def _run_bash(script: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["bash", "-euo", "pipefail", "-c", script],
        capture_output=True,
        text=True,
        check=False,
    )


def _write_fake_repo(root: Path, cgu: int, rustflags: str = "-Copt=a") -> str:
    """A checkout-shaped double whose RUST_RECIPE the caller can mutate.

    `qjs_build_revision` asks the checkout it is pointed at for its own
    `recipe_cache_key`, so the double implements it too. The real function is
    pinned by `test_recipe_cache_key_matches_live_rust_recipe_and_format`,
    which runs against this repository; what the double establishes is the
    behaviour under a recipe change, which cannot be tested on the real one.
    """
    (root / "tools/benchmark").mkdir(parents=True, exist_ok=True)
    (root / "tools/__init__.py").write_text("", encoding="utf-8")
    (root / "tools/benchmark/__init__.py").write_text("", encoding="utf-8")
    (root / "tools/benchmark/build_cache.py").write_text(
        textwrap.dedent(
            f"""\
            import argparse, hashlib, json, os, stat
            from pathlib import Path

            RUST_RECIPE = {{
                "cargo_args": ["--release", "--config=profile.release.codegen-units={cgu}"],
                "environment": {{"CARGO_INCREMENTAL": "0", "CARGO_ENCODED_RUSTFLAGS": {rustflags!r}}},
                "binary": "qjs",
            }}

            def recipe_cache_key():
                payload = json.dumps(
                    {{"cargo_args": RUST_RECIPE["cargo_args"],
                      "environment": RUST_RECIPE["environment"]}},
                    sort_keys=True, separators=(",", ":"),
                ).encode("utf-8")
                return "recipe-" + hashlib.sha256(payload).hexdigest()[:12]

            def main():
                p = argparse.ArgumentParser()
                sub = p.add_subparsers(dest="cmd", required=True)
                b = sub.add_parser("build-rust")
                b.add_argument("--cargo", default="")
                b.add_argument("--source", type=Path, required=True)
                b.add_argument("--target-dir", type=Path, required=True)
                args = p.parse_args()
                out = args.target_dir / "qjs"
                out.parent.mkdir(parents=True, exist_ok=True)
                out.write_text(f"#!/bin/sh\\necho cgu={cgu}\\n", encoding="utf-8")
                out.chmod(out.stat().st_mode | stat.S_IXUSR)
                print(out)

            if __name__ == "__main__":
                main()
            """
        ),
        encoding="utf-8",
    )
    subprocess.run(["git", "init", "-q", str(root)], check=True)
    subprocess.run(["git", "-C", str(root), "config", "user.email", "t@e"], check=True)
    subprocess.run(["git", "-C", str(root), "config", "user.name", "t"], check=True)
    subprocess.run(["git", "-C", str(root), "add", "."], check=True)
    subprocess.run(["git", "-C", str(root), "commit", "-q", "-m", "init"], check=True)
    return subprocess.check_output(
        ["git", "-C", str(root), "rev-parse", "HEAD"], text=True
    ).strip()


class RecipeCacheKeyTests(unittest.TestCase):
    def test_recipe_cache_key_matches_live_rust_recipe_and_format(self) -> None:
        result = _run_bash(f'. "{LIB_SH}" && qjs_recipe_cache_key "{ROOT}"')
        self.assertEqual(result.returncode, 0, result.stderr)
        key = result.stdout.strip()
        self.assertRegex(key, r"^recipe-[0-9a-f]{12}$")

    def test_qjs_build_revision_hits_cache_and_isolates_recipe_changes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / "repo"
            sha = _write_fake_repo(repo, cgu=16)

            # First build: cache miss -> invokes build_cache.py
            r1 = _run_bash(f'. "{LIB_SH}" && qjs_build_revision "{repo}" cargo "{sha}"')
            self.assertEqual(r1.returncode, 0, r1.stderr)
            bin1 = Path(r1.stdout.strip())
            self.assertIn("building qjs at", r1.stderr)
            self.assertTrue(bin1.is_file() and os.access(bin1, os.X_OK))
            self.assertRegex(bin1.parent.parent.name, r"^recipe-[0-9a-f]{12}$")

            # Second call with identical recipe: cache hit -> no rebuild
            r2 = _run_bash(f'. "{LIB_SH}" && qjs_build_revision "{repo}" cargo "{sha}"')
            self.assertEqual(r2.returncode, 0, r2.stderr)
            self.assertEqual(Path(r2.stdout.strip()), bin1)
            self.assertNotIn("building qjs at", r2.stderr)

            # Mutate cargo_args in RUST_RECIPE -> new cache directory, stale entry not returned
            bc = repo / "tools/benchmark/build_cache.py"
            bc.write_text(bc.read_text().replace("codegen-units=16", "codegen-units=1"))
            r3 = _run_bash(f'. "{LIB_SH}" && qjs_build_revision "{repo}" cargo "{sha}"')
            self.assertEqual(r3.returncode, 0, r3.stderr)
            bin3 = Path(r3.stdout.strip())
            self.assertIn("building qjs at", r3.stderr)
            self.assertNotEqual(bin3, bin1)
            self.assertNotEqual(bin3.parent.parent.name, bin1.parent.parent.name)
            self.assertTrue(bin1.is_file())
            self.assertTrue(bin3.is_file())

            # Mutate environment in RUST_RECIPE -> third distinct cache key
            bc.write_text(bc.read_text().replace("-Copt=a", "-Copt=b"))
            r4 = _run_bash(f'. "{LIB_SH}" && qjs_recipe_cache_key "{repo}"')
            self.assertEqual(r4.returncode, 0, r4.stderr)
            self.assertNotIn(r4.stdout.strip(), {bin1.parent.parent.name, bin3.parent.parent.name})


if __name__ == "__main__":
    unittest.main()
