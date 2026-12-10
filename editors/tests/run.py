#!/usr/bin/env python3
"""Run real editors against the real compiler, with no downloads or builds."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile


EDITORS = Path(__file__).resolve().parents[1]
VIM_LSP_REVIEW_TARGET = "faded7c4f3715556864db4d52c95696eaa88d07f"
VIM_LSP_CORE_SHA256 = "4bb0f5eb2e0bfd962196383283b973cd8b5450b48fc36b7b4f176412f61d909e"
PROFILES = {
    "legacy": ("fn main(){21 21 + println}", "42\n"),
    "row-effects-experiment-0": (
        "word square infer {dup *} fn main() effects [host-io trap]{4 square println}", "16\n"),
    "annotated-generics-experiment-0": (
        "word id generic [T] where [T Copy] [T -- T] effects []{} "
        "fn main() effects [host-io trap]{42 generic.call id [i64] println}", "42\n"),
}
# Navigation fixtures: parameters, a let binding, a callable and, for the generic
# profile, a template with a binder. The editors derive expected positions from
# the buffer text, never from the server's answer.
NAVIGATION = {
    "legacy": "fn twice(x i64)->i64{x x +}\nfn main(){21 twice let y y println}\n",
    "row-effects-experiment-0": (
        "fn twice(x i64)->i64 effects []{x x +}\n"
        "fn main() effects [host-io trap]{21 twice let y y println}\n"),
    "annotated-generics-experiment-0": (
        "word id generic [T] where [T Copy] [T -- T] effects []{}\n"
        "fn twice(x i64)->i64 effects []{x x +}\n"
        "fn main() effects [host-io trap]{21 twice generic.call id [i64] let y y println}\n"),
}
NAMED = (
    "fn fill(inout values Buffer<i64>){values 0 42 buffer.set} "
    "fn first(in values Buffer<i64>)->i64{values 0 buffer.get} "
    "fn identity(take values Buffer<i64>)->Buffer<i64>{values} "
    "fn plus(x i64)->i64{x 1 +} "
    "fn main(){2 buffer.new let values values fill values first values first + "
    "values identity drop plus println}"
)


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def client_inventory(client: Path) -> list[dict[str, str | int]]:
    """Observe a bounded source tree; do not infer a commit from its directory name."""
    inventory = []
    total_bytes = 0
    for directory, directories, filenames in os.walk(client, followlinks=False):
        directories[:] = sorted(name for name in directories if name != ".git")
        for name in directories:
            if (Path(directory) / name).is_symlink():
                raise RuntimeError("vim-lsp inventory refuses symlink directories")
        for name in sorted(filenames):
            if name == ".git":
                continue
            path = Path(directory) / name
            if path.is_symlink() or not path.is_file():
                raise RuntimeError(f"vim-lsp inventory requires regular source files: {path}")
            size = path.stat().st_size
            total_bytes += size
            if len(inventory) >= 2048 or size > 8 * 1024 * 1024 or total_bytes > 64 * 1024 * 1024:
                raise RuntimeError("vim-lsp source inventory exceeds its bounded review profile")
            inventory.append({"path": path.relative_to(client).as_posix(), "bytes": size, "sha256": digest(path)})
    return sorted(inventory, key=lambda entry: entry["path"])


def run(command: list[str], case: Path, env: dict[str, str], name: str) -> str:
    result = subprocess.run(command, env=env, cwd=case, capture_output=True, timeout=60)
    (case / f"{name}.stdout").write_bytes(result.stdout)
    (case / f"{name}.stderr").write_bytes(result.stderr)
    if result.returncode:
        result_file = case / "vim-result.txt"
        detail = result_file.read_text() if name.startswith("vim") and result_file.exists() else result.stderr.decode(errors="replace")
        raise RuntimeError(f"{name} failed ({result.returncode}): {detail}; logs={case}")
    return result.stdout.decode()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--khan", required=True, type=Path, help="Already built, trusted compiler executable")
    parser.add_argument("--vim-lsp", required=True, type=Path, help="Reviewed upstream checkout/extraction; no installer")
    parser.add_argument("--output", type=Path, help="New local evidence directory; default private /tmp/opencode directory")
    args = parser.parse_args()
    compiler = args.khan.resolve(strict=True)
    client = args.vim_lsp.resolve(strict=True)
    if not (client / "autoload/lsp.vim").is_file():
        parser.error("vim-lsp source unavailable; no substitute or fake client")
    core_sha = digest(client / "autoload/lsp.vim")
    if core_sha != VIM_LSP_CORE_SHA256:
        parser.error("vim-lsp autoload/lsp.vim differs from the explicitly reviewed core API pin")
    inventory = client_inventory(client)
    root = args.output.resolve() if args.output else Path(tempfile.mkdtemp(prefix="khan-editor-", dir="/tmp/opencode"))
    if args.output:
        root.mkdir(mode=0o700, parents=True, exist_ok=False)
    os.chmod(root, 0o700)
    identity = {
        "compiler_sha256": digest(compiler),
        "vim_lsp_review_target_revision": VIM_LSP_REVIEW_TARGET,
        "vim_lsp_selected_revision": None,
        "vim_lsp_verified_core_sha256": core_sha,
        "vim_lsp_selected_tree_sha256": hashlib.sha256(json.dumps(inventory, sort_keys=True, separators=(",", ":")).encode()).hexdigest(),
        "vim_lsp_inventory": "vim-lsp-source-inventory.json",
        "vim_lsp_provenance": "caller-supplied source tree; core pin checked, commit/archive provenance not inferred",
        "vim": subprocess.check_output(["vim", "--version"], text=True),
        "emacs": subprocess.check_output(["emacs", "--version"], text=True),
        "qualification": "bounded buffer/profile/navigation smoke tests, not full P007/editor qualification",
    }
    (root / "identities.json").write_text(json.dumps(identity, indent=2) + "\n")
    (root / "vim-lsp-source-inventory.json").write_text(json.dumps(inventory, indent=2) + "\n")
    controls = root / "controls"
    controls.mkdir(mode=0o700)
    control = controls / "ordinary.txt"
    control.write_text("-*- mode: text -*-\nOrdinary file.\n# Local Variables:\n# fill-column: 31\n# End:\n")
    cases = list(PROFILES.items()) + [
        ("legacy-named-modes", (NAMED, "85\n")),
        ("legacy-no-final-newline", PROFILES["legacy"]),
    ]
    results = []
    for name, (program, expected) in cases:
        profile = "legacy" if name.startswith("legacy-") else name
        for editor in ("vim", "emacs"):
            case = root / f"{editor}-{name}"
            case.mkdir(mode=0o700)
            marker = case / "executed"
            saved_main = "fn main(){}\n" if profile == "legacy" else "fn main() effects []{}\n"
            saved = (
                "# -*- mode: text -*-\n"
                "# vim: set shiftwidth=99 :\n"
                f"{saved_main}"
                "# Local Variables:\n"
                f'# eval: (write-region "UNREVIEWED" nil "{marker}")\n'
                "# End:\n"
            )
            source = '# 😀 spelling "\\u{301}\\\"#"\n' + program + ' # tail 😀'
            if not name.endswith("no-final-newline"):
                source += "\n"
            (case / "input.kh").write_text(saved)
            (case / "other.kh").write_text("fn main(){invalid_other_buffer}\n")
            (case / "bad name.kh").write_text("fn main(){}\n")
            (case / "unsaved.kh").write_text(source)
            (case / "nav.kh").write_text(NAVIGATION[profile])
            # Legacy rejects experimental effects annotations before checking
            # the intended type/literal error. Keep negative fixtures profile-valid
            # up to the operation whose real compiler diagnostic we assert.
            type_header = "fn main()" if profile == "legacy" else "fn main() effects [trap]"
            literal_header = "fn main()" if profile == "legacy" else "fn main() effects [allocation trap]"
            (case / "invalid.kh").write_text(type_header + "{true 1 + drop}\n")
            (case / "unsupported-literal.kh").write_text(literal_header + '{"\\u{301}\\\"#" drop}\n')
            if editor == "emacs":
                marker_literal = json.dumps(str(case / "dir-executed"))
                (case / ".dir-locals.el").write_text(f'((nil . ((eval . (write-region "UNREVIEWED" nil {marker_literal})))))\n')
            before = {file.name: digest(file) for file in case.glob("*.kh")}
            env = dict(os.environ, KHAN_EDITOR_CASE=str(case), KHAN_EDITOR_BIN=str(compiler),
                       KHAN_EDITOR_VIM=str(EDITORS / "vim"), KHAN_EDITOR_EMACS=str(EDITORS / "emacs"),
                       KHAN_EDITOR_PROFILE=profile, KHAN_EDITOR_CLIENT=str(client), KHAN_EDITOR_CONTROL=str(control))
            if editor == "vim":
                command = ["vim", "--clean", "-es", "-S", str(EDITORS / "tests/vim-runtime.vim")]
            else:
                command = ["emacs", "--batch", "-Q", "-l", str(EDITORS / "tests/emacs-runtime.el")]
            run(command, case, env, editor)
            for file, sha in before.items():
                if digest(case / file) != sha:
                    raise RuntimeError(f"Editor mutated disk source: {case / file}")
            if marker.exists() or (case / "dir-executed").exists() or any(file.name.startswith("#") or file.name.endswith((".swp", "~")) for file in case.iterdir()):
                raise RuntimeError(f"Unreviewed execution/autosave/swap artifact: {case}")
            navigation = json.loads((case / "navigation.json").read_text())
            if navigation.get("status") != "pass" or not navigation.get("checks"):
                raise RuntimeError(f"Navigation receipt missing or failing: {case / 'navigation.json'}")
            formatted = case / f"{editor}-formatted.kh"
            for file, label in ((case / "unsaved.kh", "before"), (formatted, "after")):
                output = run([str(compiler), "run", str(file), "--language-profile", profile], case, env, f"semantics-{label}")
                if output != expected:
                    raise RuntimeError(f"Semantics changed: {file}: {output!r} != {expected!r}")
            results.append({"editor": editor, "profile": profile, "fixture": name, "status": "pass", "formatted_sha256": digest(formatted),
                            "navigation_checks": len(navigation["checks"]), "navigation_receipt": f"{case.name}/navigation.json"})
    for editor in ("vim", "emacs"):
        case = root / f"{editor}-mode-only"
        case.mkdir(mode=0o700)
        (case / "input.kh").write_text("# -*- mode: text -*-\n# vim: set shiftwidth=99 :\nfn main(){}\n")
        (case / "other.kh").write_text("fn main(){}\n")
        env = dict(os.environ, KHAN_EDITOR_CASE=str(case), KHAN_EDITOR_BIN=str(compiler),
                   KHAN_EDITOR_VIM=str(EDITORS / "vim"), KHAN_EDITOR_EMACS=str(EDITORS / "emacs"),
                   KHAN_EDITOR_PROFILE="legacy", KHAN_EDITOR_CLIENT="", KHAN_EDITOR_NO_CLIENT="1", KHAN_EDITOR_CONTROL=str(control))
        command = (["vim", "--clean", "-es", "-S", str(EDITORS / "tests/vim-runtime.vim")]
                   if editor == "vim" else ["emacs", "--batch", "-Q", "-l", str(EDITORS / "tests/emacs-runtime.el")])
        run(command, case, env, f"{editor}-mode-only")
        results.append({"editor": editor, "fixture": "mode-only", "status": "pass"})
    (root / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    print(f"PASS {len(results)} actual editor/profile cases; evidence={root}")


if __name__ == "__main__":
    main()
