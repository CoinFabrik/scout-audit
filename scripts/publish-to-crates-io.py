import argparse
import json
from pathlib import Path
import subprocess
import sys
from urllib.parse import quote

import requests


def get_crate_metadata(crate_path):
    """Let Cargo resolve inherited workspace fields instead of parsing raw TOML."""
    manifest = (Path(crate_path) / "Cargo.toml").resolve()
    result = subprocess.run(
        [
            "cargo",
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--locked",
            "--manifest-path",
            str(manifest),
        ],
        cwd=manifest.parent,
        check=True,
        capture_output=True,
        text=True,
    )
    metadata = json.loads(result.stdout)
    for package in metadata["packages"]:
        if Path(package["manifest_path"]).resolve() == manifest:
            return package["name"], package["version"]
    raise ValueError(f"Cargo metadata did not contain {manifest}")


def registry_record(url):
    """Only an explicit 404 means available; registry failures must stop a release."""
    response = requests.get(url, headers={"User-Agent": "Scout-CI/1.0"}, timeout=30)
    if response.status_code == 404:
        return None
    response.raise_for_status()
    record = response.json()
    if not isinstance(record, dict):
        raise ValueError(f"Unexpected registry response from {url}")
    return record


def is_crate_published(name, version):
    record = registry_record(
        f"https://crates.io/api/v1/crates/{quote(name, safe='')}/{quote(version, safe='')}"
    )
    if record is None:
        return False
    if record.get("version", {}).get("num") != version:
        raise ValueError("Unexpected crates.io version response")
    return True


def check_docker_tag(image, version):
    record = registry_record(
        f"https://hub.docker.com/v2/repositories/{quote(image, safe='/')}/tags/"
        f"{quote(version, safe='')}/"
    )
    if record is not None:
        raise ValueError(
            f"Docker tag {image}:{version} already exists; refusing to overwrite it"
        )


def publish_crate(crate_path, dry_run=False, docker_image=None, check_only=False):
    name, version = get_crate_metadata(crate_path)
    if is_crate_published(name, version):
        raise ValueError(
            f"{name} {version} is already published; bump the release version"
        )
    if docker_image:
        check_docker_tag(docker_image, version)
    if check_only:
        print(f"Release preflight passed for {name} {version}")
        return

    command = ["cargo", "publish", "--locked"]
    if dry_run:
        command.append("--dry-run")
    print(f"{'Validating' if dry_run else 'Publishing'} {name} {version}", flush=True)
    subprocess.run(command, cwd=crate_path, check=True)


def main():
    parser = argparse.ArgumentParser(
        description="Validate and publish a Rust crate release."
    )
    parser.add_argument("--crate-path", type=Path, required=True)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--dry-run", action="store_true")
    mode.add_argument("--check-only", action="store_true")
    mode.add_argument("--print-version", action="store_true")
    parser.add_argument(
        "--docker-image", help="Also require this Docker Hub version tag to be unused"
    )
    args = parser.parse_args()
    try:
        if args.print_version:
            print(get_crate_metadata(args.crate_path)[1])
        else:
            publish_crate(
                args.crate_path, args.dry_run, args.docker_image, args.check_only
            )
    except (
        OSError,
        ValueError,
        KeyError,
        requests.RequestException,
        subprocess.CalledProcessError,
    ) as error:
        print(f"Release failed: {error}", file=sys.stderr)
        if isinstance(error, subprocess.CalledProcessError) and error.stderr:
            print(error.stderr, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
