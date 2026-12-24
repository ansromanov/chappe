"""Both macOS archives are built in one job: of two macOS jobs queued together, a hosted runner
took only one in the releases v0.20.0 to v0.22.0 (#337)."""
import re
import unittest
from pathlib import Path

WORKFLOW = (Path(__file__).parent.parent / ".github" / "workflows" / "release.yml").read_text()


def jobs():
    body = WORKFLOW.split("\njobs:\n", 1)[1]
    parts = re.split(r"(?m)^  ([a-z][\w-]*):\n", body)
    return dict(zip(parts[1::2], parts[2::2]))


class MacosRelease(unittest.TestCase):
    def test_one_runner_builds_both_architectures(self):
        job = jobs()["build-macos"]
        self.assertNotIn("matrix:", job)
        self.assertEqual(job.count("runs-on: macos"), 1)
        for arch in ("aarch64", "x86_64"):
            self.assertIn(f"--target {arch}-apple-darwin", job)
            self.assertIn(f"name: chappe-macos-{arch}", job)

    def test_release_does_not_wait_for_macos(self):
        self.assertNotIn("build-macos", re.search(r"needs: .*", jobs()["release"]).group())
        self.assertIn("build-macos", jobs()["release-macos"])


if __name__ == "__main__":
    unittest.main()
