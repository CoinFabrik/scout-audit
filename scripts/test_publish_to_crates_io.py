import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import Mock, patch

import requests

spec = importlib.util.spec_from_file_location(
    "publisher", Path(__file__).with_name("publish-to-crates-io.py")
)
publisher = importlib.util.module_from_spec(spec)
spec.loader.exec_module(publisher)


class MetadataTests(unittest.TestCase):
    def test_resolves_workspace_version_with_cargo(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "Cargo.toml").write_text(
                '[workspace]\nmembers = ["member"]\nresolver = "2"\n'
                '[workspace.package]\nversion = "0.3.18"\n'
            )
            member = root / "member"
            (member / "src").mkdir(parents=True)
            (member / "Cargo.toml").write_text(
                '[package]\nname = "test-publisher"\nversion.workspace = true\n'
                'edition = "2021"\n'
            )
            (member / "src/lib.rs").write_text("")
            self.assertEqual(
                publisher.get_crate_metadata(member), ("test-publisher", "0.3.18")
            )

    def test_resolves_standalone_version(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "src").mkdir()
            (root / "Cargo.toml").write_text(
                '[package]\nname = "test-publisher"\nversion = "0.3.18"\n'
                'edition = "2021"\n'
            )
            (root / "src/lib.rs").write_text("")
            self.assertEqual(
                publisher.get_crate_metadata(root), ("test-publisher", "0.3.18")
            )

    @patch.object(publisher.subprocess, "run")
    def test_rejects_missing_package(self, run):
        run.return_value.stdout = json.dumps({"packages": []})
        with self.assertRaisesRegex(ValueError, "did not contain"):
            publisher.get_crate_metadata(Path("missing"))


class RegistryTests(unittest.TestCase):
    @patch.object(publisher.requests, "get")
    def test_exact_version_detects_historical_and_yanked_release(self, get):
        get.return_value = Mock(status_code=200)
        get.return_value.json.return_value = {
            "version": {"num": "0.3.16", "yanked": True}
        }
        self.assertTrue(publisher.is_crate_published("cargo-scout-audit", "0.3.16"))
        self.assertEqual(
            get.call_args.args[0],
            "https://crates.io/api/v1/crates/cargo-scout-audit/0.3.16",
        )
        self.assertEqual(get.call_args.kwargs["timeout"], 30)

    @patch.object(publisher.requests, "get")
    def test_only_404_means_available(self, get):
        get.return_value = Mock(status_code=404)
        self.assertFalse(publisher.is_crate_published("cargo-scout-audit", "0.3.18"))

    @patch.object(publisher.requests, "get")
    def test_registry_errors_stop_release(self, get):
        for status in (401, 403, 429, 500, 503):
            with self.subTest(status=status):
                get.return_value = Mock(status_code=status)
                get.return_value.raise_for_status.side_effect = requests.HTTPError(
                    str(status)
                )
                with self.assertRaises(requests.HTTPError):
                    publisher.is_crate_published("cargo-scout-audit", "0.3.18")

    @patch.object(publisher.requests, "get", side_effect=requests.Timeout("timeout"))
    def test_timeout_stops_release(self, get):
        with self.assertRaises(requests.Timeout):
            publisher.is_crate_published("cargo-scout-audit", "0.3.18")

    @patch.object(publisher.requests, "get")
    def test_null_or_array_response_is_not_treated_as_missing(self, get):
        for payload in (None, []):
            with self.subTest(payload=payload):
                get.return_value = Mock(status_code=200)
                get.return_value.json.return_value = payload
                with self.assertRaisesRegex(ValueError, "Unexpected registry response"):
                    publisher.is_crate_published("cargo-scout-audit", "0.3.18")

    @patch.object(publisher, "registry_record")
    def test_unexpected_registry_payload_stops_release(self, record):
        record.return_value = {"version": {"num": "0.3.17"}}
        with self.assertRaisesRegex(ValueError, "Unexpected"):
            publisher.is_crate_published("cargo-scout-audit", "0.3.18")

    @patch.object(publisher, "registry_record", return_value={"name": "0.3.18"})
    def test_existing_docker_tag_is_never_overwritten(self, record):
        with self.assertRaisesRegex(ValueError, "refusing to overwrite"):
            publisher.check_docker_tag("coinfabrik/scout", "0.3.18")

    @patch.object(publisher, "registry_record", return_value=None)
    def test_missing_docker_tag_is_available(self, record):
        publisher.check_docker_tag("coinfabrik/scout", "0.3.18")
        record.assert_called_once_with(
            "https://hub.docker.com/v2/repositories/coinfabrik/scout/tags/0.3.18/"
        )


class PublishTests(unittest.TestCase):
    def setUp(self):
        metadata = patch.object(
            publisher,
            "get_crate_metadata",
            return_value=("cargo-scout-audit", "0.3.18"),
        )
        self.metadata = metadata.start()
        self.addCleanup(metadata.stop)
        published = patch.object(publisher, "is_crate_published", return_value=False)
        self.published = published.start()
        self.addCleanup(published.stop)
        run = patch.object(publisher.subprocess, "run")
        self.run = run.start()
        self.addCleanup(run.stop)

    def test_dry_run_checks_availability_and_uses_locked_publish(self):
        publisher.publish_crate(Path("crate"), dry_run=True)
        self.published.assert_called_once_with("cargo-scout-audit", "0.3.18")
        self.run.assert_called_once_with(
            ["cargo", "publish", "--locked", "--dry-run"], cwd=Path("crate"), check=True
        )

    def test_publish_uses_locked_dependencies(self):
        publisher.publish_crate(Path("crate"))
        self.run.assert_called_once_with(
            ["cargo", "publish", "--locked"], cwd=Path("crate"), check=True
        )

    def test_existing_version_blocks_dry_run_too(self):
        self.published.return_value = True
        with self.assertRaisesRegex(ValueError, "already published"):
            publisher.publish_crate(Path("crate"), dry_run=True)
        self.run.assert_not_called()

    @patch.object(publisher, "check_docker_tag", side_effect=ValueError("tag exists"))
    def test_docker_collision_blocks_crate_publication(self, check):
        with self.assertRaisesRegex(ValueError, "tag exists"):
            publisher.publish_crate(Path("crate"), docker_image="coinfabrik/scout")
        self.run.assert_not_called()

    @patch.object(publisher, "check_docker_tag")
    def test_preflight_never_publishes(self, check):
        publisher.publish_crate(
            Path("crate"), docker_image="coinfabrik/scout", check_only=True
        )
        check.assert_called_once_with("coinfabrik/scout", "0.3.18")
        self.run.assert_not_called()

    def test_publish_failure_propagates(self):
        self.run.side_effect = subprocess.CalledProcessError(1, "cargo publish")
        with self.assertRaises(subprocess.CalledProcessError):
            publisher.publish_crate(Path("crate"))


if __name__ == "__main__":
    unittest.main()
