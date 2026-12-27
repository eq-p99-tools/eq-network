"""Exercise the release command in a disposable repository."""

import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


class Fold(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.script = self.root / "contrib" / "fold-changelog.py"
        self.script.parent.mkdir()
        shutil.copyfile(Path(__file__).with_name(self.script.name), self.script)
        self.note = self.root / "changelog.d" / "entry.md"
        self.note.parent.mkdir()
        self.note.write_bytes(b"- First entry.\n")
        self.log = self.root / "CHANGELOG.md"
        self.log.write_bytes(b"## Unreleased\n\n## Older\n")
        self.git("init", "-q")
        self.git("config", "core.autocrlf", "false")
        self.git("add", ".")
        self.commit()

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root)

    def commit(self):
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "commit", "--no-gpg-sign", "-qm", "Fixture")

    def fold(self):
        return subprocess.run([sys.executable, str(self.script)], cwd=self.root, capture_output=True)

    def assert_refused(self):
        files = {p: p.read_bytes() for p in (self.log, *self.note.parent.iterdir())}
        index = self.git("write-tree")
        result = self.fold()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(self.git("write-tree"), index)
        for path, original in files.items():
            self.assertEqual(path.read_bytes(), original)
        self.assertIn(b"Commit", result.stderr)

    def test_dirty_note_then_commit_and_retry_folds_once(self):
        self.note.write_bytes(b"- Revised.\n")
        self.assert_refused()
        self.git("add", "changelog.d")
        self.assert_refused()
        self.commit()
        for _ in range(2):
            self.assertEqual(self.fold().returncode, 0)
        self.assertFalse(self.note.exists())
        self.assertEqual(self.git("show", ":CHANGELOG.md").splitlines(),
                         [b"## Unreleased", b"", b"- Revised.", b"", b"## Older"])

    def test_failed_removal_restores_the_exact_log_bytes(self):
        original = self.log.read_bytes()
        # Simulate a second writer taking the index after the preflight.
        (self.root / ".git" / "index.lock").touch()
        result = self.fold()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"index.lock", result.stderr)
        self.assertEqual(self.log.read_bytes(), original)
        self.assertTrue(self.note.exists())

    def test_dirty_log_is_never_staged_or_rewritten(self):
        self.log.write_bytes(b"## Unreleased\n\nLocal edit\n")
        self.assert_refused()
        self.git("add", "CHANGELOG.md")
        self.assert_refused()

    def test_untracked_and_newly_staged_fragments_are_refused(self):
        (self.note.parent / "new.md").write_bytes(b"- Another.\n")
        self.assert_refused()
        self.git("add", "changelog.d")
        self.assert_refused()


if __name__ == "__main__":
    unittest.main()
