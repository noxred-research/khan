"""Two clean builds of the Khan toolchain artifacts and a diffoscope-style comparison (P008-T04).

Each build starts from `git archive --prefix=khan/ <commit>`, vendors the locked crates into its own directory, and builds
the release binaries under a different path, HOME, USER, TZ, locale, temporary directory, build parallelism and
wall-clock time, optionally in a user namespace with a different effective uid. SOURCE_DATE_EPOCH is the commit
time; source, vendor and toolchain paths are remapped. Identical bytes are compared by SHA-256. On any difference
`diff_report` explains it without an external tool (diffoscope is not installed): ELF section table and per-section
digests, differing byte ranges with context, and the printable strings inside them.
"""
from __future__ import annotations

import gzip
import hashlib
import json
import os
import shutil
import struct
import subprocess
import tarfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ARTIFACT_BINARIES = ("khan", "khan-macro-worker")


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as stream:
        for block in iter(lambda: stream.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def run(command, *, cwd=None, env=None, timeout=3600) -> subprocess.CompletedProcess:
    return subprocess.run([str(part) for part in command], cwd=cwd, env=env, stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout, check=True)


def commit_info(commit: str) -> dict:
    full = run(["git", "-C", ROOT, "rev-parse", commit]).stdout.strip()
    epoch = int(run(["git", "-C", ROOT, "log", "-1", "--format=%ct", full]).stdout.strip())
    return {"commit": full, "source_date_epoch": epoch}


def unpack_source(commit: str, destination: Path) -> Path:
    destination.mkdir(parents=True)
    archive = subprocess.run(["git", "-C", str(ROOT), "archive", "--format=tar", "--prefix=khan/", commit], capture_output=True, check=True).stdout
    tar = destination / "source.tar"
    tar.write_bytes(archive)
    run(["tar", "-xf", tar, "-C", destination])
    tar.unlink()
    return destination / "khan"


def vendor(source: Path, cargo_home: Path) -> None:
    """Offline vendoring from the already populated registry cache; identical config text in every build."""
    env = dict(os.environ, CARGO_HOME=str(cargo_home))
    run(["cargo", "vendor", "--locked", "--offline", str(source / "vendor")], cwd=source, env=env)
    config = source / ".cargo/config.toml"
    config.parent.mkdir(exist_ok=True)
    config.write_text('[source.crates-io]\nreplace-with = "vendored-sources"\n\n[source.vendored-sources]\ndirectory = "vendor"\n')


def _forms(path: Path) -> list[str]:
    """The lexical path and its canonical (symlink-resolved) form: rustc and cargo record whichever one the tool resolved."""
    forms = [str(path.absolute())]
    resolved = str(path.resolve())
    if resolved not in forms:
        forms.append(resolved)
    return forms


def remap_flags(base: Path, label: str, *, toolchain_root: Path | None, home: Path | None = None) -> list[str]:
    """`--remap-path-prefix` flags for every prefix a build can leak, in both lexical and canonical spelling.

    rustc applies the last matching mapping, so generic prefixes come first and specific ones after. The build root, the
    unpacked source (including its vendored crates), the per-build HOME with its CARGO_HOME and registry, the target
    directory and the toolchain each map to a fixed name that does not depend on the build's location or label.
    """
    home = home or base / f"home-{label}"
    ordered = [(base, "/build"), (home, "/build/home"), (base / "target", "/build/target"), (base / "src" / "khan", "/build/khan")]
    if toolchain_root is not None:
        ordered.append((toolchain_root, "/rust-toolchain"))
    flags: list[str] = []
    for prefix, target in ordered:
        for form in _forms(prefix):
            flag = f"--remap-path-prefix={form}={target}"
            if flag not in flags:
                flags.append(flag)
    return flags


def build_environment(*, label: str, base: Path, epoch: int, tz: str, lang: str, jobs: int, remap_toolchain: bool) -> dict:
    home = base / f"home-{label}"
    tmp = base / f"tmp-{label}"
    for directory in (home, tmp):
        directory.mkdir(parents=True, exist_ok=True)
    toolchain_root = Path(run(["rustc", "--print", "sysroot"]).stdout.strip())
    flags = remap_flags(base, label, toolchain_root=toolchain_root if remap_toolchain else None, home=home)
    env = {
        "PATH": os.environ["PATH"], "HOME": str(home), "USER": f"builder-{label}", "LOGNAME": f"builder-{label}", "TMPDIR": str(tmp),
        "TZ": tz, "LANG": lang, "LC_ALL": lang, "SOURCE_DATE_EPOCH": str(epoch), "CARGO_INCREMENTAL": "0", "CARGO_BUILD_JOBS": str(jobs),
        "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags), "CARGO_HOME": str(home / ".cargo"),
        "RUSTUP_HOME": os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")),
    }
    return env


def build_one(commit: str, base: Path, *, label: str, epoch: int, tz: str, lang: str, jobs: int, userns: bool, remap_toolchain: bool,
              cargo_home_for_vendor: Path) -> dict:
    started = time.time()
    source = unpack_source(commit, base / "src")
    vendor(source, cargo_home_for_vendor)
    env = build_environment(label=label, base=base, epoch=epoch, tz=tz, lang=lang, jobs=jobs, remap_toolchain=remap_toolchain)
    command = ["cargo", "build", "--release", "--locked", "--offline", "--target-dir", base / "target", *sum((["--bin", b] for b in ARTIFACT_BINARIES), [])]
    if userns:
        # A user namespace gives the build a different effective uid (root) without privileges.
        command = ["unshare", "--user", "--map-root-user", *command]
    run(command, cwd=source, env=env)
    outputs = {}
    for name in ARTIFACT_BINARIES:
        path = base / "target/release" / name
        outputs[name] = {"path": str(path), "sha256": sha256_file(path), "bytes": path.stat().st_size}
    return {"label": label, "base": str(base), "started_epoch": started, "finished_epoch": time.time(), "uid_in_build": 0 if userns else os.getuid(),
            "environment": {k: v for k, v in env.items() if k not in ("PATH",)}, "command": [str(c) for c in command], "outputs": outputs}


# ---------------------------------------------------------------- diffoscope-style explanation

def elf_sections(data: bytes) -> list[dict]:
    if data[:4] != b"\x7fELF" or data[4] != 2 or data[5] != 1:
        raise ValueError("only little-endian ELF64 is explained")
    shoff, = struct.unpack_from("<Q", data, 0x28)
    shentsize, shnum, shstrndx = struct.unpack_from("<HHH", data, 0x3A)
    headers = []
    for index in range(shnum):
        name, kind, flags, addr, offset, size = struct.unpack_from("<IIQQQQ", data, shoff + index * shentsize)
        headers.append({"index": index, "name_offset": name, "type": kind, "flags": flags, "addr": addr, "offset": offset, "size": size})
    names = headers[shstrndx]
    blob = data[names["offset"]:names["offset"] + names["size"]]
    for header in headers:
        end = blob.find(b"\0", header["name_offset"])
        header["name"] = blob[header["name_offset"]:end].decode("ascii", "replace")
        header["sha256"] = hashlib.sha256(data[header["offset"]:header["offset"] + header["size"]]).hexdigest() if header["type"] != 8 else None
    return headers


def differing_ranges(a: bytes, b: bytes, limit: int = 1_000_000, block: int = 4096) -> list[tuple[int, int]]:
    ranges, start, shortest = [], None, min(len(a), len(b))
    for base in range(0, shortest, block):
        end = min(base + block, shortest)
        if start is None and a[base:end] == b[base:end]:
            continue
        for index in range(base, end):
            if a[index] != b[index]:
                if start is None:
                    start = index
            elif start is not None:
                ranges.append((start, index))
                start = None
                if len(ranges) >= limit:
                    return ranges
    if start is not None:
        ranges.append((start, shortest))
    if len(a) != len(b):
        ranges.append((shortest, max(len(a), len(b))))
    return ranges


def printable_strings(data: bytes, minimum: int = 6) -> list[str]:
    out, current = [], bytearray()
    for byte in data:
        if 32 <= byte < 127:
            current.append(byte)
        else:
            if len(current) >= minimum:
                out.append(current.decode())
            current.clear()
    if len(current) >= minimum:
        out.append(current.decode())
    return out


def diff_report(path_a: Path, path_b: Path, *, context: int = 24, section_limit: int = 24) -> dict:
    a, b = path_a.read_bytes(), path_b.read_bytes()
    report = {"a_sha256": hashlib.sha256(a).hexdigest(), "b_sha256": hashlib.sha256(b).hexdigest(), "a_bytes": len(a), "b_bytes": len(b), "identical": a == b}
    if a == b:
        return report
    ranges = differing_ranges(a, b)
    report["differing_byte_ranges"] = len(ranges)
    report["ranges_capped"] = len(ranges) >= 1_000_000
    report["differing_bytes"] = sum(e - s for s, e in ranges)
    report["first_ranges"] = [{"start": s, "end": e, "a_hex": a[max(0, s - context // 2):e + context // 2][:2 * context].hex(),
                               "b_hex": b[max(0, s - context // 2):e + context // 2][:2 * context].hex()} for s, e in ranges[:8]]
    try:
        sections_a, sections_b = elf_sections(a), elf_sections(b)
    except (ValueError, struct.error) as error:
        report["elf"] = f"not explained: {error}"
        return report
    by_name_b = {h["name"]: h for h in sections_b}
    different = []
    for header in sections_a:
        other = by_name_b.get(header["name"])
        if other is None:
            different.append({"section": header["name"], "difference": "missing in b"})
        elif header["sha256"] != other["sha256"] or header["size"] != other["size"]:
            ra = a[header["offset"]:header["offset"] + header["size"]]
            rb = b[other["offset"]:other["offset"] + other["size"]]
            section_ranges = differing_ranges(ra, rb)
            strings_a = set(printable_strings(ra)) - set(printable_strings(rb))
            strings_b = set(printable_strings(rb)) - set(printable_strings(ra))
            different.append({"section": header["name"], "a_size": header["size"], "b_size": other["size"], "ranges": len(section_ranges),
                              "differing_bytes": sum(e - s for s, e in section_ranges), "strings_only_in_a": sorted(strings_a)[:12], "strings_only_in_b": sorted(strings_b)[:12]})
    report["elf"] = {"sections": len(sections_a), "differing_sections": different[:section_limit], "section_names_differ": [h["name"] for h in sections_a] != [h["name"] for h in sections_b]}
    return report


def compare_builds(build_a: dict, build_b: dict) -> dict:
    result = {"artifacts": {}, "all_identical": True}
    for name in ARTIFACT_BINARIES:
        pa, pb = Path(build_a["outputs"][name]["path"]), Path(build_b["outputs"][name]["path"])
        entry = diff_report(pa, pb)
        result["artifacts"][name] = entry
        result["all_identical"] &= entry["identical"]
    return result


# ---------------------------------------------------------------- deterministic source archive

def source_archive(commit: str, destination: Path, epoch: int) -> Path:
    """Gzip tarball of the repository at `commit`, members under `khan/`, with fixed mtime, owner and sorted entries."""
    raw = subprocess.run(["git", "-C", str(ROOT), "archive", "--format=tar", "--prefix=khan/", commit], capture_output=True, check=True).stdout
    scratch = destination.with_suffix(".tmp")
    scratch.mkdir(parents=True)
    tar = scratch / "in.tar"
    tar.write_bytes(raw)
    with tarfile.open(tar) as source:
        members = sorted(source.getmembers(), key=lambda m: m.name)
        with open(destination, "wb") as raw_out, gzip.GzipFile(filename="", mode="wb", fileobj=raw_out, mtime=0, compresslevel=9) as gz:
            with tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as out:
                for member in members:
                    member.mtime, member.uid, member.gid, member.uname, member.gname = epoch, 0, 0, "", ""
                    member.pax_headers = {}
                    out.addfile(member, source.extractfile(member) if member.isfile() else None)
    shutil.rmtree(scratch)
    return destination


# ---------------------------------------------------------------- symlinked-path pair

def symlink_pair(commit: str, work: Path, *, cargo_home: Path | None = None) -> dict:
    """Build once through a symlinked directory and once through its resolved path, under different environments, and compare.

    The first build's base is `work/link-a`, a symlink to `work/real-a`; the second builds in `work/other/deeper/path/build-b`.
    Both are made by `build_one`, so the same remap flags are exercised that a release build uses.
    """
    info = commit_info(commit)
    work.mkdir(parents=True, exist_ok=True)
    real_a, link_a = work / "real-a", work / "link-a"
    real_a.mkdir()
    link_a.symlink_to(real_a, target_is_directory=True)
    assert str(link_a.resolve()) != str(link_a.absolute()), "the first build path must differ lexically from its canonical form"
    cargo_home = cargo_home or Path.home() / ".cargo"
    common = dict(epoch=info["source_date_epoch"], remap_toolchain=True, cargo_home_for_vendor=cargo_home)
    build_a = build_one(info["commit"], link_a, label="a", tz="UTC", lang="C", jobs=4, userns=False, **common)
    build_b = build_one(info["commit"], work / "other/deeper/path/build-b", label="b", tz="America/Los_Angeles", lang="C.UTF-8", jobs=8, userns=True, **common)
    comparison = compare_builds(build_a, build_b)
    leaks = {}
    for key, build in (("a", build_a), ("b", build_b)):
        for name, output in build["outputs"].items():
            data = Path(output["path"]).read_bytes()
            leaks[f"{key}/{name}"] = {str(prefix): data.count(str(prefix).encode()) for prefix in {real_a, link_a, Path(build["base"]).resolve(), Path(build["base"])}}
    return {"kind": "khan-symlink-reproducibility-pair", "schema_version": 1, "commit": info, "first_build_path_lexical": str(link_a), "first_build_path_canonical": str(link_a.resolve()),
            "builds": {"a": build_a, "b": build_b}, "comparison": comparison, "base_path_occurrences_in_outputs": leaks,
            "all_identical": comparison["all_identical"] and all(count == 0 for entry in leaks.values() for count in entry.values())}


def main(argv=None) -> int:
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    pair = sub.add_parser("symlink-pair", help="build through a symlinked path and a resolved path and compare the bytes")
    pair.add_argument("--commit", default="HEAD")
    pair.add_argument("--work", type=Path, required=True)
    pair.add_argument("--out", type=Path, required=True)
    args = parser.parse_args(argv)
    result = symlink_pair(args.commit, args.work)
    with args.out.open("x") as handle:
        json.dump(result, handle, indent=1, sort_keys=True)
        handle.write("\n")
    print(json.dumps({"all_identical": result["all_identical"], "binaries": {k: v["identical"] for k, v in result["comparison"]["artifacts"].items()}}))
    return 0 if result["all_identical"] else 2


if __name__ == "__main__":
    raise SystemExit(main())
