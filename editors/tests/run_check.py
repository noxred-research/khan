#!/usr/bin/env python3
"""Run actual Vim and Emacs against the explicit saved-file `khan check` fallback.

No downloads or builds: only the real editors, the adapters in this directory and an
already built compiler (plus, optionally, the reviewed vim-lsp source tree, which
enables the LSP-owner refusal case in Vim; Emacs uses its bundled Eglot). Expected
diagnostic positions are derived from the editor buffers inside the editor scripts,
never from compiler output.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import stat
import subprocess
import tempfile


EDITORS = Path(__file__).resolve().parents[1]
CLEAN = {
    "legacy": "fn main(){21 21 + println}\n",
    "row-effects-experiment-0": "fn main() effects [host-io trap]{21 21 + println}\n",
    "annotated-generics-experiment-0": "fn main() effects [host-io trap]{21 21 + println}\n",
}
STUBS = {
    "stub-marker": 'touch "$(dirname "$0")/marker-ran"\nexit 0',
    "stub-exit3": "exit 3",
    "stub-garbage": 'echo "not json"\nexit 0',
    "stub-wrongkind": 'echo \'{"kind":"other","diagnostics":[],"span_encoding":"utf-8-bytes"}\'\nexit 0',
    "stub-clean-with-diagnostics": (
        'echo \'{"kind":"khan-diagnostic-report","span_encoding":"utf-8-bytes","diagnostics":'
        '[{"code":"E0000","message":"x","span":{"start":0,"end":1}}]}\'\nexit 0'),
    "stub-empty-with-exit1": 'echo \'{"kind":"khan-diagnostic-report","span_encoding":"utf-8-bytes","diagnostics":[]}\'\nexit 1',
    "stub-wrong-encoding": 'echo \'{"kind":"khan-diagnostic-report","span_encoding":"utf-16-units","diagnostics":[]}\'\nexit 0',
    "stub-huge": "yes xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx | head -c 3000000\nexit 0",
    "stub-hang": 'echo $$ > "$(dirname "$0")/hang.pid"\nexec sleep 60',
}


def digest(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def pid_alive(pid: int) -> bool:
    stat_file = Path(f"/proc/{pid}/stat")
    return stat_file.exists() and stat_file.read_text().rsplit(")", 1)[1].split()[0] != "Z"


def fixtures(case: Path, profile: str) -> None:
    header = "fn main()" if profile == "legacy" else "fn main() effects [trap]"
    bad = header + "{\n1 true +\ndrop\n}\n"
    (case / "clean.kh").write_text(CLEAN[profile])
    (case / "bad.kh").write_text(bad)
    (case / "bad-unicode.kh").write_text("# \U0001F600 \u00e9 unicode comment\n" + bad)
    (case / "bad-crlf.kh").write_bytes(bad.replace("\n", "\r\n").encode())
    for name, body in STUBS.items():
        path = case / name
        path.write_text("#!/bin/sh\n" + body + "\n")
        path.chmod(path.stat().st_mode | stat.S_IXUSR)
    (case / ".dir-locals.el").write_text(
        f'((nil . ((eval . (write-region "UNREVIEWED" nil "{case / "dir-executed"}")))))\n')


def run(command: list[str], case: Path, env: dict[str, str], name: str) -> None:
    result = subprocess.run(command, env=env, cwd=case, capture_output=True, timeout=180)
    (case / f"{name}.stdout").write_bytes(result.stdout)
    (case / f"{name}.stderr").write_bytes(result.stderr)
    if result.returncode:
        detail = (case / "check.json").read_text() if (case / "check.json").exists() else result.stderr.decode(errors="replace")
        raise RuntimeError(f"{name} failed ({result.returncode}): {detail}; logs={case}")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--khan", required=True, type=Path, help="Already built, trusted compiler executable")
    parser.add_argument("--vim-lsp", type=Path, help="Reviewed vim-lsp runtime; enables the LSP-owner refusal case in Vim")
    parser.add_argument("--output", type=Path, help="New local evidence directory; default private /tmp directory")
    args = parser.parse_args()
    compiler = args.khan.resolve(strict=True)
    client = str(args.vim_lsp.resolve(strict=True)) if args.vim_lsp else ""
    root = args.output.resolve() if args.output else Path(tempfile.mkdtemp(prefix="khan-check-"))
    if args.output:
        root.mkdir(mode=0o700, parents=True, exist_ok=False)
    os.chmod(root, 0o700)
    (root / "identities.json").write_text(json.dumps({
        "compiler_sha256": digest(compiler),
        "vim": subprocess.check_output(["vim", "--version"], text=True),
        "emacs": subprocess.check_output(["emacs", "--version"], text=True),
        "clients": ("Vim job_start with vim-lsp (LSP-owner case only); " if client else "Vim job_start only, LSP-owner case in Vim not run; ")
                   + "Emacs make-process/Flymake with bundled Eglot (LSP-owner case only); no downloads",
        "vim_lsp": client or None,
        "qualification": "bounded saved-file CLI fallback smoke tests, not full P007/editor qualification",
    }, indent=2) + "\n")
    results = []
    for profile in CLEAN:
        for editor in ("vim", "emacs"):
            case = root / f"{editor}-{profile}"
            case.mkdir(mode=0o700)
            fixtures(case, profile)
            before = {file.name: digest(file) for file in case.glob("*.kh")}
            env = dict(os.environ, KHAN_EDITOR_CASE=str(case), KHAN_EDITOR_BIN=str(compiler),
                       KHAN_EDITOR_VIM=str(EDITORS / "vim"), KHAN_EDITOR_EMACS=str(EDITORS / "emacs"),
                       KHAN_EDITOR_PROFILE=profile, KHAN_EDITOR_CLIENT=client)
            if editor == "vim":
                command = ["vim", "--clean", "-es", "-S", str(EDITORS / "tests/vim-check-runtime.vim")]
            else:
                command = ["emacs", "--batch", "-Q", "-l", str(EDITORS / "tests/emacs-check-runtime.el")]
            run(command, case, env, editor)
            receipt = json.loads((case / "check.json").read_text())
            if receipt.get("status") != "pass" or not receipt.get("checks"):
                raise RuntimeError(f"Check receipt missing or failing: {case / 'check.json'}")
            failed = [check for check in receipt["checks"] if not check["pass"]]
            if failed:
                raise RuntimeError(f"Failed checks: {failed}")
            for file, sha in before.items():
                if digest(case / file) != sha:
                    raise RuntimeError(f"Editor mutated disk source: {case / file}")
            if (case / "marker-ran").exists() or (case / "dir-executed").exists():
                raise RuntimeError(f"Refusal started a process or a directory-local ran: {case}")
            stray = [f.name for f in case.iterdir() if f.name.startswith("#") or f.name.endswith(("~", ".swp"))]
            if stray:
                raise RuntimeError(f"Autosave/swap artifacts: {stray}")
            pid = int((case / "hang.pid").read_text())
            if pid_alive(pid):
                raise RuntimeError(f"Timed-out checker was not terminated: pid {pid}")
            results.append({"editor": editor, "profile": profile, "status": "pass",
                            "checks": len(receipt["checks"]), "receipt": f"{case.name}/check.json"})
    (root / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    print(f"PASS {len(results)} actual editor/profile cases; evidence={root}")


if __name__ == "__main__":
    main()
