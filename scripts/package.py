#!/usr/bin/env python3
"""Packs finished binaries for npm and PyPI.

    scripts/package.py BINARIES OUTPUT

BINARIES holds one folder per platform (see PLATFORMS) with the binary inside. OUTPUT receives
`npm/`, ready for `npm publish`, and `pypi/` with one wheel per platform. Missing platforms are an
error unless --partial is given.
"""

import argparse
import base64
import hashlib
import json
import shutil
import tomllib
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# folder: (npm platform-arch, wheel platform tag). The Linux binaries are static, so they run with
# any C library.
PLATFORMS = {
    "linux-amd64": ("linux-x64", "manylinux_2_17_x86_64.musllinux_1_1_x86_64"),
    "linux-arm64": ("linux-arm64", "manylinux_2_17_aarch64.musllinux_1_1_aarch64"),
    "macos-amd64": ("darwin-x64", "macosx_10_12_x86_64"),
    "macos-arm64": ("darwin-arm64", "macosx_11_0_arm64"),
    "windows-amd64": ("win32-x64", "win_amd64"),
    "windows-arm64": ("win32-arm64", "win_arm64"),
}


def pack_npm(package, binaries, out):
    out.mkdir(parents=True)
    names = []
    for folder, binary in binaries.items():
        name = PLATFORMS[folder][0]
        names.append(name)
        (out / name).mkdir()
        shutil.copy(binary, out / name / binary.name)
        (out / name / binary.name).chmod(0o755)
    shutil.copy(ROOT / "npm" / "doordie.js", out)
    shutil.copy(ROOT / "README.md", out)
    shutil.copy(ROOT / "LICENSE", out)
    manifest = {
        "name": package["name"],
        "version": package["version"],
        "description": package["description"],
        "keywords": package["keywords"],
        "license": package["license"],
        "homepage": package["homepage"],
        # npm compares this with the repository that publishes.
        "repository": {"type": "git", "url": f"git+{package['repository']}.git"},
        "bin": {package["name"]: "doordie.js"},
        "files": ["doordie.js", *names],
        "os": sorted({name.split("-")[0] for name in names}),
        "cpu": sorted({name.split("-")[1] for name in names}),
        "engines": {"node": ">=18"},
    }
    (out / "package.json").write_text(json.dumps(manifest, indent=2) + "\n")


def pack_wheel(package, folder, binary, out):
    out.mkdir(parents=True, exist_ok=True)
    name, version, tag = package["name"], package["version"], PLATFORMS[folder][1]
    info = f"{name}-{version}.dist-info"
    metadata = [
        "Metadata-Version: 2.4",
        f"Name: {name}",
        f"Version: {version}",
        f"Summary: {package['description']}",
        f"License-Expression: {package['license']}",
        "License-File: LICENSE",
        f"Keywords: {','.join(package['keywords'])}",
        "Requires-Python: >=3.8",
        "Description-Content-Type: text/markdown",
        f"Project-URL: Documentation, {package['homepage']}",
        f"Project-URL: Repository, {package['repository']}",
    ]
    wheel = ["Wheel-Version: 1.0", "Generator: doordie", "Root-Is-Purelib: false"]
    wheel += [f"Tag: py3-none-{part}" for part in tag.split(".")]
    files = {
        f"{name}-{version}.data/scripts/{binary.name}": binary.read_bytes(),
        f"{info}/METADATA": "\n".join(metadata + ["", (ROOT / "README.md").read_text()]).encode(),
        f"{info}/WHEEL": ("\n".join(wheel) + "\n").encode(),
        f"{info}/licenses/LICENSE": (ROOT / "LICENSE").read_bytes(),
    }
    record = []
    with zipfile.ZipFile(out / f"{name}-{version}-py3-none-{tag}.whl", "w") as archive:

        def add(path, data):
            entry = zipfile.ZipInfo(path)
            entry.compress_type = zipfile.ZIP_DEFLATED
            entry.create_system = 3
            entry.external_attr = (0o100755 if "/scripts/" in path else 0o100644) << 16
            archive.writestr(entry, data, compresslevel=9)

        for path, data in files.items():
            add(path, data)
            digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=")
            record.append(f"{path},sha256={digest.decode()},{len(data)}")
        record.append(f"{info}/RECORD,,")
        add(f"{info}/RECORD", ("\n".join(record) + "\n").encode())


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("binaries", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--partial", action="store_true", help="allow missing platforms")
    args = parser.parse_args()

    package = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]

    binaries = {}
    for folder in PLATFORMS:
        file = "doordie.exe" if folder.startswith("windows") else "doordie"
        if (args.binaries / folder / file).is_file():
            binaries[folder] = args.binaries / folder / file
        elif not args.partial:
            parser.error(f"{args.binaries / folder / file} is missing")

    for name in ("npm", "pypi"):
        shutil.rmtree(args.output / name, ignore_errors=True)
    pack_npm(package, binaries, args.output / "npm")
    for folder, binary in binaries.items():
        pack_wheel(package, folder, binary, args.output / "pypi")


if __name__ == "__main__":
    main()
