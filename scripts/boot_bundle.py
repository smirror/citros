"""Build a fresh CitrOS boot pair, or verify a local bundle without rebuilding."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile


ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / "target"
FILES = {
    "esp/EFI/BOOT/BOOTX64.EFI": "x86_64-unknown-uefi",
    "esp/kernel.elf": "x86_64-unknown-none",
}
FLAGS = ["+stable", "build", "--locked", "--release"]


def command(*args, env=None):
    return subprocess.check_output(args, cwd=ROOT, env=env).decode().strip()


def checked(path, directory=False):
    info = path.lstat()
    if not (stat.S_ISDIR if directory else stat.S_ISREG)(info.st_mode):
        raise ValueError(f"unexpected file type or symlink: {path}")
    if info.st_dev != ROOT.stat().st_dev:
        raise ValueError(f"refusing another volume: {path}")
    return path


def output_path(output, verify):
    # Check components before descending; resolving the output would follow links.
    path = Path.cwd() / output
    if TARGET not in path.parents or ".." in path.parts:
        raise ValueError("choose a directory below this repository's target/ without '..'")
    parent = ROOT
    for part in path.parent.relative_to(ROOT).parts:
        parent /= part
        if not verify and not parent.is_symlink():
            parent.mkdir(exist_ok=True)
        checked(parent, directory=True)
    if verify:
        return checked(path, directory=True)
    if path.is_symlink() or path.exists():
        raise ValueError("output already exists; choose a new directory")
    return path


def source_state():
    # Hash working-tree build inputs, not the index, timestamps or git status.
    names = subprocess.check_output([
        "git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--",
        "Cargo.toml", "Cargo.lock", "build.sh", "build.rs", "src", "boot-info", "kernel",
    ], cwd=ROOT)
    digest = hashlib.sha256()
    for name in sorted(set(names.split(b"\0")) - {b""}):
        path = Path(os.fsdecode(name))
        if {".pi", "target"}.intersection(path.parts):
            continue
        if path.name not in {"Cargo.toml", "Cargo.lock", "build.sh"} and path.suffix not in {".rs", ".ld"}:
            continue
        try:
            for parent in reversed(path.parents):
                checked(ROOT / parent, directory=True)
            data = checked(ROOT / path).read_bytes()
        except FileNotFoundError:
            continue  # Tracked input deleted in the working tree.
        digest.update(name + b"\0" + hashlib.sha256(data).digest())
    return {"base_revision": command("git", "rev-parse", "HEAD"), "source_sha256": digest.hexdigest()}


def artifacts(root, bundled):
    layout = {"esp": {"EFI", "kernel.elf"}, "esp/EFI": {"BOOT"}, "esp/EFI/BOOT": {"BOOTX64.EFI"}}
    if bundled:
        layout = {".": {"esp", "manifest.json"}, **layout}
    for directory, names in layout.items():
        folder = checked(root / directory, directory=True)
        if {entry.name for entry in folder.iterdir()} != names:
            raise ValueError(f"unexpected or missing entries in {folder}")
    return {name: checked(root / name).read_bytes() for name in FILES}


def hashes(images):
    return {name: hashlib.sha256(data).hexdigest() for name, data in images.items()}


def verify_bundle(output):
    images = artifacts(output, bundled=True)
    manifest = json.loads(checked(output / "manifest.json").read_text(encoding="utf-8"))
    if not isinstance(manifest, dict) or manifest.get("sha256") != hashes(images):
        raise ValueError("boot files do not match manifest SHA-256")
    if (manifest.get("targets") != FILES or manifest.get("cargo_flags") != FLAGS
            or not re.fullmatch("[0-9a-f]{40}|[0-9a-f]{64}", str(manifest.get("base_revision")))
            or not re.fullmatch("[0-9a-f]{64}", str(manifest.get("source_sha256")))
            or not all(manifest.get(key) for key in ("rustc", "cargo", "versions"))):
        raise ValueError("invalid build metadata")


def build_bundle(output):
    state = source_state()
    with tempfile.TemporaryDirectory(prefix="boot-build-", dir=TARGET) as work:
        env = dict(os.environ, CARGO_TARGET_DIR=work, CARGO_NET_OFFLINE="true")
        for key in list(env):
            if key == "RUSTFLAGS" or (key.startswith("CARGO_") and key.endswith("_RUSTFLAGS")):
                del env[key]
        env.pop("CARGO_BUILD_BUILD_DIR", None)
        metadata = json.loads(command("cargo", "+stable", "metadata", "--locked", "--no-deps",
                                      "--format-version=1", env=env))
        manifest = {
            **state, "targets": FILES, "cargo_flags": FLAGS,
            "rustc": command("rustc", "+stable", "--version", env=env),
            "cargo": command("cargo", "+stable", "--version", env=env),
            "versions": {p["name"]: p["version"] for p in metadata["packages"]},
        }
        subprocess.run(["./build.sh"], cwd=ROOT, env=env, check=True)
        images = artifacts(Path(work), bundled=False)
        subprocess.run([sys.executable, "-I", "tests/boot_artifacts.py"], cwd=ROOT, env=env, check=True)
        if state != source_state():
            raise ValueError("sources changed during build; retry with a stable working tree")
    manifest["sha256"] = hashes(images)
    output_path(output, verify=False)  # Recheck parents after the build.
    output.mkdir(mode=0o700)  # Exclusive even if another invocation won the race.
    for name, data in images.items():
        path = output / name
        path.parent.mkdir(parents=True, exist_ok=True)
        with path.open("xb") as stream:
            stream.write(data)
    with (output / "manifest.json").open("x", encoding="utf-8") as stream:
        json.dump(manifest, stream, indent=2, sort_keys=True)
        stream.write("\n")
    verify_bundle(output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=Path, help="directory below target/ (new for build)")
    parser.add_argument("--verify", action="store_true", help="check existing files against manifest.json")
    args = parser.parse_args()
    try:
        output = output_path(args.output, args.verify)
        if args.verify:
            verify_bundle(output)
        else:
            build_bundle(output)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    print(f"Verified boot bundle: {output}")


if __name__ == "__main__":
    main()
