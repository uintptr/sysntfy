#!/usr/bin/env python3
"""Sign the programs for macOS in a release on GitHub, and publish the release.

GitHub builds a release for each tag such as v1.0.6, and leaves it as a draft
that nobody else can see. This downloads the programs for macOS, signs them with
the "Developer ID Application" certificate of this Mac, lets Apple notarize them,
and replaces them in the release. So the certificate never leaves this Mac.

It needs the GitHub program `gh` with a login, and the login for Apple that
macos/install.sh also uses:

    xcrun notarytool store-credentials sysntfy
"""

import argparse
import hashlib
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

REPOSITORY = "uintptr/sysntfy"
ARCHIVE = "sysntfy-macos.tar.gz"
APP = "sysntfy.app"
PROGRAM = "ntfy"

# Where `notarytool` keeps the login for Apple in the keychain.
PROFILE = "sysntfy"


class SigningError(Exception):
    """A problem that the user can solve."""


def run(*command: str | Path) -> None:
    """Run a command that the user can watch."""

    subprocess.run(command, check=True)


def read(*command: str | Path) -> str:
    """Run a command, and return what it prints."""

    return subprocess.run(command, check=True, stdout=subprocess.PIPE, text=True).stdout


def find_draft() -> str:
    """Return the tag of the only draft."""

    fields = read("gh", "release", "list", "--repo", REPOSITORY, "--json", "tagName,isDraft")
    drafts: list[str] = [release["tagName"] for release in json.loads(fields) if release["isDraft"]]

    if 1 != len(drafts):
        raise SigningError(f"Which release? These are drafts: {', '.join(drafts) or 'none'}")

    return drafts[0]


def find_certificate() -> str:
    """Return the identifier of the certificate, and make sure that it can be used."""

    identities = read("security", "find-identity", "-v", "-p", "codesigning")
    match = re.search(r'([0-9A-F]{40}) "Developer ID Application: ', identities)

    if match is None:
        raise SigningError('This Mac has no "Developer ID Application" certificate.')

    # The keychain is locked over SSH. This asks for its password.
    if 0 != subprocess.run(["security", "show-keychain-info"], stderr=subprocess.DEVNULL).returncode:
        run("security", "unlock-keychain")

    # Find out now if Apple does not accept the login.
    read("xcrun", "notarytool", "history", "--keychain-profile", PROFILE)

    return match[1]


def download(tag: str, directory: Path) -> Path:
    """Return a folder with the programs of a release, after checking that our workflow built them."""

    archive = directory / ARCHIVE
    run("gh", "release", "download", tag, "--repo", REPOSITORY, "--pattern", ARCHIVE, "--dir", directory)

    # Never sign something that somebody else put there. This also fails if it is signed already.
    run("gh", "attestation", "verify", archive, "--repo", REPOSITORY, "--source-ref", f"refs/tags/{tag}",
        "--signer-workflow", f"{REPOSITORY}/.github/workflows/ci.yml")

    folder = directory / "programs"
    folder.mkdir()
    run("tar", "-xzf", archive, "-C", folder, APP, PROGRAM)

    return folder


def sign(certificate: str, folder: Path) -> None:
    """Sign both programs, and let Apple notarize them."""

    programs = [folder / APP, folder / PROGRAM]

    # Apple wants a trusted time in the signature, and the hardened runtime.
    run("codesign", "--force", "--options", "runtime", "--timestamp", "--sign", certificate, *programs)

    print("Waiting for Apple to notarize them. This usually takes a few minutes.", flush=True)
    upload = folder.with_suffix(".zip")
    run("ditto", "-c", "-k", folder, upload)
    run("xcrun", "notarytool", "submit", upload, "--keychain-profile", PROFILE, "--wait")

    # Attach the approval, so that Macs can check it offline. Only an app has a place for it.
    run("xcrun", "stapler", "staple", folder / APP)
    run("codesign", "--verify", "--strict", "--check-notarization", "-R=notarized", *programs)


def publish(tag: str, folder: Path) -> None:
    """Replace the programs in the release, and let everybody see it."""

    archive = folder.with_name(ARCHIVE)
    run("tar", "--no-mac-metadata", "-czf", archive, "-C", folder, APP, PROGRAM)
    checksum = folder.with_name(f"{ARCHIVE}.sha256")
    checksum.write_text(f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  {ARCHIVE}\n")

    run("gh", "release", "upload", tag, "--repo", REPOSITORY, "--clobber", archive, checksum)
    run("gh", "release", "edit", tag, "--repo", REPOSITORY, "--draft=false", "--latest")


def main() -> int:

    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("tag", nargs="?", help="The release, such as v1.0.6 (default: the only draft)")
    args = parser.parse_args()

    try:
        # First, because this unlocks the keychain, where `gh` also has its login.
        certificate = find_certificate()
        tag = args.tag or find_draft()
        print(f"Signing {tag}", flush=True)

        with tempfile.TemporaryDirectory() as directory:
            folder = download(tag, Path(directory))
            sign(certificate, folder)
            publish(tag, folder)

    except SigningError as e:
        print(e, file=sys.stderr)
        return 1
    except subprocess.CalledProcessError as e:
        print(f"This failed: {' '.join(map(str, e.cmd))}", file=sys.stderr)
        return 1

    print(f"Published {tag}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
