#!/usr/bin/env python3
"""Build original shared source for both explicit targets and run real consumers.

Requires the already-installed pinned nightly/rust-src selected by the runtime
builder. No toolchain installation and no synthetic Wasm fixtures occur here.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[2]
KHAN = ROOT / "khan"
EXPORTS = ("square", "main", "recover", "after_output_failure", "chunked_output",
           "loans", "recursive", "weak_counts", "binary_arm", "invalid_utf8", "quota",
           "echo_i64", "echo_i32", "echo_bool", "echo_f32", "echo_f64", "confined_local",
           "step_limit", "depth_limit")


def run(arguments, env, *, capture=False):
    result = subprocess.run(arguments, cwd=ROOT, env=env, check=True,
                            stdout=subprocess.PIPE if capture else None, text=True)
    return result.stdout if capture else None


def write_package(workspace, source):
    for name in ("app", "dep"):
        package = workspace / name
        (package / "src").mkdir(parents=True)
        dependencies = 'dep = "dep"\n' if name == "app" else ""
        (package / "Khan.toml").write_text(
            f'schema_version = 7\nname = "{name}"\nversion = "0.1.0"\n'
            'entry = "main"\npublish = false\nlanguage_profile = "shared-ownership-experiment-0"\n'
            '[sources]\nmain = "src/main.kh"\n[dependencies]\n' + dependencies,
            encoding="utf-8")
    for name in EXPORTS:
        source = source.replace(f"\nfn {name}(", f"\npub fn {name}(", 1)
    (workspace / "dep/src/main.kh").write_text(
        "module main;\n" + source
        + "\npub fn imported()->i64 effects [] {999}\nfn hidden()->i64 effects [] {888}\n",
        encoding="utf-8")
    roots = ["module main; use dep.main as d;"]
    scalar_results = {"loans", "recursive", "weak_counts", "binary_arm", "confined_local"}
    io_entries = {"main", "after_output_failure", "chunked_output"}
    for name in EXPORTS:
        public = "" if name == "main" else "pub "
        if name == "square" or name.startswith("echo_"):
            scalar = "i64" if name == "square" else name.removeprefix("echo_")
            effects = "trap" if name == "square" else ""
            roots.append(f"{public}fn {name}(x {scalar})->{scalar} effects [{effects}] {{x d.{name}}}")
        else:
            result = "->i64" if name in scalar_results else ""
            effects = "allocation trap"
            if name not in {"invalid_utf8", "quota", "confined_local"}:
                effects += " nontermination-possible"
            if name in io_entries:
                effects += " host-io"
            roots.append(f"{public}fn {name}(){result} effects [{effects}] {{d.{name}}}")
    roots.append("fn hidden()->i64 effects [] {777}")
    (workspace / "app/src/main.kh").write_text("\n".join(roots) + "\n", encoding="utf-8")


def check(directory):
    env = os.environ.copy()
    # The producer is a host executable even when another build target is ambient.
    env.pop("CARGO_BUILD_TARGET", None)
    # The compiler may live in a custom target directory outside the checkout; it finds the runtime builder here.
    env["KHAN_SOURCE_ROOT"] = str(KHAN)
    manifest = str(KHAN / "Cargo.toml")
    run(["cargo", "build", "--locked", "--offline", "--manifest-path", manifest,
         "--bin", "khan"], env)
    metadata = json.loads(run(["cargo", "metadata", "--locked", "--offline",
                               "--no-deps", "--format-version", "1",
                               "--manifest-path", manifest], env, capture=True))
    compiler = Path(metadata["target_directory"]) / "debug" / "khan"
    template = (KHAN / "web/test/fixtures/wasm-shared-family.kh.in").read_text(encoding="utf-8")
    standalones, packages, pure_standalones, pure_packages = {}, {}, {}, {}
    for mode, strong, weak in (("local", "LocalShared", "LocalWeak"),
                               ("atomic", "AtomicShared", "AtomicWeak")):
        source = (template.replace("__FAMILY__", mode).replace("__STRONG__", strong)
                  .replace("__WEAK__", weak).replace("__CHUNKED__", "Aλ🙂" * 190))
        input_path = directory / f"{mode}.kh"
        output = directory / f"{mode}.wasm"
        input_path.write_text(source, encoding="utf-8")
        target = f"wasm32-{mode}-shared-v1"
        exports = [value for name in EXPORTS for value in ("--export", f"{name}={name}")]
        run([str(compiler), "build", str(input_path), "--language-profile",
             "shared-ownership-experiment-0", "--target", target, "-o", str(output),
             *exports], env)
        standalones[mode] = output.with_suffix(".web.json")
        pure_input = directory / f"{mode}-pure.kh"
        pure_input.write_text("fn square(x i64)->i64 effects [trap] {x x *}\n"
                              "fn main() effects [] {}\n", encoding="utf-8")
        pure_output = directory / f"{mode}-pure.wasm"
        run([str(compiler), "build", str(pure_input), "--language-profile",
             "shared-ownership-experiment-0", "--target", target, "-o", str(pure_output),
             "--export", "square=square"], env)
        pure_standalones[mode] = pure_output.with_suffix(".web.json")
        workspace = directory / f"package-{mode}"
        write_package(workspace, source)
        common = [str(workspace / "app"), "--workspace", str(workspace), "--target", target]
        lock = workspace / f"{mode}.lock"
        run([str(compiler), "lock", *common, "-o", str(lock)], env)
        run([str(compiler), "check", *common, "--locked", str(lock)], env)
        package_output = workspace / f"{mode}.wasm"
        run([str(compiler), "build", *common, "--locked", str(lock),
             "-o", str(package_output), *exports], env)
        packages[mode] = package_output.with_suffix(".web.json")
        pure_package = workspace / f"{mode}-pure.wasm"
        run([str(compiler), "build", *common, "--locked", str(lock),
             "-o", str(pure_package), "--export", "square=square"], env)
        pure_packages[mode] = pure_package.with_suffix(".web.json")
    for fixtures, pure in ((standalones, pure_standalones), (packages, pure_packages)):
        for mode, manifest in fixtures.items():
            env[f"KHAN_SHARED_WASM_{mode.upper()}_MANIFEST"] = str(manifest)
            env[f"KHAN_SHARED_WASM_{mode.upper()}_PURE_MANIFEST"] = str(pure[mode])
        run(["node", "--test", "--test-isolation=none",
             str(KHAN / "web/test/wasm-shared-runtime.consumer.mjs")], env)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", type=Path,
                        help="retain source/artifacts in this new, nonexisting directory")
    arguments = parser.parse_args()
    if arguments.out is not None:
        directory = arguments.out.resolve()
        directory.mkdir(parents=True, exist_ok=False)
        check(directory)
    else:
        with tempfile.TemporaryDirectory(prefix="khan-shared-wasm-consumers-") as temporary:
            check(Path(temporary))


if __name__ == "__main__":
    main()
