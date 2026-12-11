"""Offline installer regressions using each host's real checksum implementation."""

import hashlib
import io
import os
from pathlib import Path
import platform
import subprocess
import tarfile
import tempfile
import unittest


INSTALLER = Path(__file__).with_name("install-stellar-cli.sh").resolve()


class StellarInstallerTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="scout-installer-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.destination = self.root / "installed"
        self.destination.mkdir()
        self.existing = self.destination / "stellar"
        self.existing.write_text("existing installation\n")
        self.archive = self.root / "fixture.tar.gz"
        with tarfile.open(self.archive, "w:gz") as archive:
            content = b"#!/bin/sh\nprintf 'stellar test fixture\\n'\n"
            entry = tarfile.TarInfo("stellar")
            entry.mode = 0o755
            entry.size = len(content)
            archive.addfile(entry, io.BytesIO(content))
        self.checksum = hashlib.sha256(self.archive.read_bytes()).hexdigest()
        self.download_path = self.root / "download-path"
        self.extraction_marker = self.root / "extraction-attempted"
        self.environment = {
            **os.environ,
            # Exclude Homebrew/other developer tooling from these checks.
            "PATH": f"{self.bin}:/usr/bin:/bin:/usr/sbin:/sbin",
            "SCOUT_TEST_ARCHIVE": str(self.archive),
            "SCOUT_TEST_DOWNLOAD_PATH": str(self.download_path),
            "SCOUT_TEST_EXTRACTION_MARKER": str(self.extraction_marker),
        }

    def executable(self, name, body):
        path = self.bin / name
        path.write_text("#!/bin/bash\nset -eu\n" + body)
        path.chmod(0o755)

    def run_bash(self, *args):
        return subprocess.run(
            ["/bin/bash", *map(str, args)],
            env=self.environment,
            capture_output=True,
            text=True,
            timeout=30,
        )

    def verify(self, archive=None):
        return self.run_bash(
            "-c",
            'source "$1"; verify_checksum "$2" "$3"',
            "checksum-test",
            INSTALLER,
            archive or self.archive,
            self.checksum,
        )

    def test_accepts_matching_archive_with_native_checksum_tool(self):
        result = self.verify()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_accepts_archive_path_with_spaces(self):
        archive = self.root / "archive with spaces.tar.gz"
        archive.write_bytes(self.archive.read_bytes())
        result = self.verify(archive)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_rejects_corrupted_archive(self):
        self.archive.write_bytes(self.archive.read_bytes() + b"corruption")
        self.assertNotEqual(self.verify().returncode, 0)

    def test_rejects_missing_archive(self):
        self.assertNotEqual(self.verify(self.root / "missing.tar.gz").returncode, 0)

    def test_does_not_choose_checksum_tool_by_presence(self):
        # Reproduce the macOS failure mode even on Macs with GNU tools installed.
        # Linux must conversely keep using its native sha256sum implementation.
        unused = "sha256sum" if platform.system() == "Darwin" else "shasum"
        self.executable(unused, "echo 'incompatible checksum tool' >&2\nexit 64\n")
        result = self.verify()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def stub_download(self, fail=False):
        download = (
            "    exit 22\n"
            if fail
            else '    cp "$SCOUT_TEST_ARCHIVE" "$2"\n    exit 0\n'
        )
        self.executable(
            "curl",
            'while [ "$#" -gt 0 ]; do\n'
            '  if [ "$1" = "-o" ]; then\n'
            '    printf "%s" "$2" > "$SCOUT_TEST_DOWNLOAD_PATH"\n'
            + download
            + "  fi\n  shift\ndone\nexit 2\n",
        )
        self.executable(
            "tar",
            'touch "$SCOUT_TEST_EXTRACTION_MARKER"\nexit 99\n',
        )

    def assert_installation_untouched(self):
        self.assertEqual(self.existing.read_text(), "existing installation\n")
        self.assertFalse(self.extraction_marker.exists())
        staging = Path(self.download_path.read_text()).parent
        self.assertFalse(staging.exists(), "Failed installs must clean staging files")

    def test_full_installer_rejects_wrong_download_before_extraction(self):
        # Run the unmodified installer with its production pinned digest. The
        # fixture is a valid archive, but must never pass as the official asset.
        self.stub_download()
        result = self.run_bash(INSTALLER, self.destination)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("FAILED", result.stdout + result.stderr)
        self.assert_installation_untouched()

    def test_full_installer_stops_on_download_failure(self):
        self.stub_download(fail=True)
        result = self.run_bash(INSTALLER, self.destination)
        self.assertEqual(result.returncode, 22, result.stdout + result.stderr)
        self.assert_installation_untouched()

    def test_unsupported_platform_does_not_download(self):
        self.stub_download()
        self.executable("uname", "printf 'Unsupported\\n'\n")
        result = self.run_bash(INSTALLER, self.destination)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Unsupported platform", result.stderr)
        self.assertFalse(self.download_path.exists())
        self.assertFalse(self.extraction_marker.exists())
        self.assertEqual(self.existing.read_text(), "existing installation\n")


if __name__ == "__main__":
    unittest.main()
