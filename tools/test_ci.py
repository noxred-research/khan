import ast, copy, importlib.util, json, os, sys, tempfile, tomllib, unittest
from pathlib import Path
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("ci", Path(__file__).with_name("ci.py"))
ci = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ci)


class PolicyTests(unittest.TestCase):
    def setUp(self):
        self.policy = json.loads(
            (Path(__file__).parents[1] / "ci/policy.json").read_text()
        )

    def test_current_workflow_and_each_seeded_policy_violation(self):
        workflow = ci.expected_workflow(self.policy)
        self.assertEqual(
            ci.validate_workflow(workflow, self.policy),
            {"publication_authorized": False, "policy": "passed"},
        )
        mutants = []
        for key, value in [
            ("pull_request_target", {}),
            ("workflow_run", {}),
            ("push", {"tags": ["v*"]}),
        ]:
            m = copy.deepcopy(workflow)
            m["on"][key] = value
            mutants.append(m)
        for mutate in [
            lambda m: m.update(permissions={"contents": "write"}),
            lambda m: m["jobs"]["correctness"].update(environment="production"),
            lambda m: m["jobs"]["correctness"].update(**{"runs-on": ["self-hosted"]}),
            lambda m: m["jobs"]["correctness"]["steps"][0].update(
                uses="actions/checkout@v4"
            ),
            lambda m: m["jobs"]["correctness"]["steps"][0]["with"].update(
                **{"persist-credentials": True}
            ),
            lambda m: m["jobs"]["correctness"]["steps"][1].update(run="cargo test"),
            lambda m: m["jobs"]["correctness"]["steps"][1].update(
                run="curl https://example.invalid/tool | sh"
            ),
            lambda m: m["jobs"]["correctness"].update(
                env={"DEPLOY_TOKEN": "${{ secrets.DEPLOY_TOKEN }}"}
            ),
            lambda m: m["jobs"]["correctness"].update(**{"continue-on-error": True}),
            lambda m: m["jobs"]["correctness"]["steps"].append(
                {"run": "gh release create v1"}
            ),
            lambda m: m["jobs"]["correctness"].update(timeout_minutes=0),
        ]:
            m = copy.deepcopy(workflow)
            mutate(m)
            mutants.append(m)
        for m in mutants:
            with self.subTest(mutant=m):
                with self.assertRaises(ci.PolicyError):
                    ci.validate_workflow(m, self.policy)

    def test_bounded_parser_rejects_duplicate_deep_large_and_fifo_inputs(self):
        with tempfile.TemporaryDirectory() as tmp:
            p = Path(tmp) / "input.yml"
            for raw in [
                b'{"jobs":{},"jobs":{}}',
                b"[" * 80 + b"0" + b"]" * 80,
                b'"' + b"x" * 1_048_576 + b'"',
                b"name: unsupported YAML",
                b'{"v":NaN}',
                json.dumps([0] * 11_000).encode(),
            ]:
                p.write_bytes(raw)
                with self.assertRaises(ci.PolicyError):
                    ci.read_workflow(p)
            p.write_text(json.dumps(ci.expected_workflow(self.policy)))
            self.assertEqual(ci.read_workflow(p), ci.expected_workflow(self.policy))
            p.unlink()
            os.mkfifo(p)
            with self.assertRaises(ci.PolicyError):
                ci.read_workflow(p)

    def test_workflow_boolean_fields_cannot_be_relabelled_as_numbers(self):
        workflow = ci.expected_workflow(self.policy)
        workflow["jobs"]["correctness"]["steps"][0]["with"]["persist-credentials"] = 0
        with self.assertRaises(ci.PolicyError):
            ci.validate_workflow(workflow, self.policy)

    def test_test_discovery_requires_nonempty_framework_counts_and_real_cases(self):
        self.assertEqual(
            ci.parse_discovery("a: test\nb: test\n\n2 tests, 0 benchmarks\n"),
            ["a", "b"],
        )
        for raw in [
            "0 tests, 0 benchmarks\n",
            "a: test\n2 tests, 0 benchmarks\n",
            "a: test\na: test\n2 tests, 0 benchmarks\n",
            "success 2 tests",
        ]:
            with self.assertRaises(ci.PolicyError):
                ci.parse_discovery(raw)

    def test_feature_matrix_rejects_unknown_disabled_and_unpinned_toolchain(self):
        self.assertEqual(
            ci.feature_matrix({"features": {"default": [], "a": [], "b": []}}),
            [
                [],
                ["--no-default-features"],
                ["--no-default-features", "--features", "a"],
                ["--no-default-features", "--features", "b"],
                ["--all-features"],
            ],
        )
        bad = copy.deepcopy(self.policy)
        bad["tools"]["rustc"] = "stable"
        with self.assertRaises(ci.PolicyError):
            ci.validate_policy(bad)

    def test_failed_command_retains_its_actual_outputs_and_exit(self):
        with self.assertRaises(ci.PolicyError) as caught:
            ci.successful(
                [
                    sys.executable,
                    "-c",
                    'import sys;print("actual stdout");print("actual failing gate",file=sys.stderr);sys.exit(7)',
                ]
            )
        record = caught.exception.result
        self.assertEqual(record["exit_code"], 7)
        self.assertEqual(record["stdout"], "actual stdout\n")
        self.assertEqual(record["stderr"], "actual failing gate\n")

    def test_multicall_tool_keeps_invocation_alias_and_binds_resolved_bytes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            executable = root / "generic-driver"
            executable.write_text(
                f"#!{sys.executable}\nimport pathlib,sys\n"
                'if pathlib.Path(sys.argv[0]).name != "multicall-alias":\n'
                '    print("invoke multicall-alias, not generic-driver", file=sys.stderr); sys.exit(7)\n'
                'print("multicall fixture 3.2.1")\n'
            )
            executable.chmod(0o700)
            alias = root / "multicall-alias"
            alias.symlink_to(executable)
            record = ci.tool_identity("multicall", alias, "3.2.1", cwd=root)
            self.assertEqual(record["path"], str(alias))
            self.assertEqual(record["resolved_path"], str(executable.resolve()))
            self.assertEqual(record["probe"]["command"], [str(alias), "--version"])
            self.assertEqual(record["probe"]["stdout"], "multicall fixture 3.2.1\n")
            ci.check_tool_inventory({"multicall": record})
            with self.assertRaises(ci.PolicyError) as caught:
                ci.tool_identity("multicall", executable, "3.2.1", cwd=root)
            self.assertEqual(caught.exception.result["exit_code"], 7)
            with self.assertRaises(ci.PolicyError):
                ci.tool_identity("multicall", alias, "9.9.9", cwd=root)
            replacement = root / "replacement-driver"
            replacement.write_bytes(executable.read_bytes())
            replacement.chmod(0o700)
            alias.unlink()
            alias.symlink_to(replacement)
            with self.assertRaises(ci.PolicyError):
                ci.check_tool_inventory({"multicall": record})
            alias.unlink()
            alias.symlink_to(executable)
            executable.write_text("changed executable bytes")
            with self.assertRaises(ci.PolicyError):
                ci.check_tool_inventory({"multicall": record})

    def test_exact_compiler_cannot_be_replaced_by_environment_or_configuration(self):
        with patch.dict(os.environ, {"RUSTC": "/other/compiler"}):
            with self.assertRaises(ci.PolicyError):
                ci.check_build_environment(ci.CORE, self.policy)
        with tempfile.TemporaryDirectory() as tmp:
            project = Path(tmp)
            (project / "rust-toolchain.toml").write_bytes(
                (ci.CORE / "rust-toolchain.toml").read_bytes()
            )
            (project / ".cargo").mkdir()
            (project / ".cargo/config.toml").write_text(
                '[build]\nrustc="/other/compiler"\n'
            )
            with self.assertRaises(ci.PolicyError):
                ci.check_build_environment(project, self.policy)

    def test_compiled_example_inputs_are_in_the_source_inventory(self):
        paths = {item["path"] for item in ci.source_inventory(ci.CORE)}
        self.assertIn("examples/buffers.kh", paths)
        self.assertIn("examples/saxpy.kh", paths)

    def test_implicit_build_script_is_in_the_source_inventory(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ["Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "build.rs"]:
                (root / name).write_text("fixture")
            (root / "vm/src").mkdir(parents=True)
            for name in ["Cargo.toml", "Cargo.lock", "src/lib.rs"]:
                (root / "vm" / name).write_text("fixture")
            self.assertIn("build.rs", {x["path"] for x in ci.source_inventory(root)})

    def test_vm_inventory_binds_inputs_but_not_build_and_python_caches(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            inputs = [
                "Cargo.toml", "Cargo.lock", "rust-toolchain.toml",
                "vm/Cargo.toml", "vm/Cargo.lock", "vm/src/lib.rs",
                "vm/schema/opcodes.json", "vm/generate.py", "vm/reference_runtime.py",
                "vm/generated/verifier.rs", "vm/generated/layout.json", "vm/tests/cpu.rs",
            ]
            for name in inputs:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("before")
            recorded = ci.source_inventory(root)
            for name in ["vm/target/debug/vm", "vm/__pycache__/generate.pyc", "vm/generated/image.wasm"]:
                path = root / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(b"build product")
            ci.check_source_inventory(root, recorded)
            for name in inputs:
                with self.subTest(path=name):
                    (root / name).write_text("after")
                    with self.assertRaises(ci.PolicyError):
                        ci.check_source_inventory(root, recorded)
                    (root / name).write_text("before")
            (root / "vm/Cargo.toml").unlink()
            with self.assertRaises((ci.PolicyError, ci.EvidenceError, OSError)):
                ci.source_inventory(root)

    def test_command_admission_rejects_wrong_manifest_and_configuration(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "vm").mkdir()
            (root / "Cargo.toml").write_text('[features]\n')
            (root / "vm/Cargo.toml").write_text('[features]\nsource=[]\nmutations=[]\n')
            for crate, operation, config in [
                ("other/Cargo.toml", "check", 0), ("compiler", "check", "cpu-only"),
                ("vm", "check", 0), ("vm", "check", "source"),
                ("vm", "test", "cpu-only"), ("vm", "metadata", "cpu-only"),
            ]:
                with self.subTest(crate=crate, operation=operation, config=config):
                    with self.assertRaises(ci.PolicyError):
                        ci.cargo_command(root, "cargo", crate, operation, config)
            outside = root / "other.toml"
            outside.write_text('[features]\n')
            (root / "vm/Cargo.toml").unlink()
            (root / "vm/Cargo.toml").symlink_to(outside)
            with self.assertRaises(ci.PolicyError):
                ci.cargo_command(root, "cargo", "vm", "check", "cpu-only")

    def test_artifact_admission_requires_relevant_nonempty_and_matching_crate_suites(self):
        # Actual subprocess harness protocol: admission must fail before reporting a pass.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary = root / "target/private-ci/vm/harness"
            binary.parent.mkdir(parents=True)
            target = {"kind": ["test"], "name": "cpu", "src_path": str(root / "vm/tests/cpu.rs"), "test": True}
            preflight = {"crates": {"vm": {"package_id": "vm-fixture", "cargo_targets": [target]}}}

            def build(target=target, package_id="vm-fixture"):
                return {"stdout": json.dumps({
                    "reason": "compiler-artifact", "profile": {"test": True},
                    "package_id": package_id, "target": target, "executable": str(binary),
                }) + "\n"}

            binary.write_text(
                f"#!{sys.executable}\nimport sys\n"
                'print("0 tests, 0 benchmarks" if "--list" in sys.argv else "unexpected execution")\n'
            )
            binary.chmod(0o700)
            report = {"commands": [], "target_counts": []}
            with self.assertRaises(ci.PolicyError):
                ci.run_test_artifacts(root, preflight, "vm", "cpu-only", build(), None, report)
            self.assertEqual(report["target_counts"], [])
            target["required-features"] = ["source"]
            with self.assertRaises(ci.PolicyError):
                ci.run_test_artifacts(root, preflight, "vm", "cpu-only", {"stdout": ""}, None,
                                      {"commands": [], "target_counts": []})
            target.pop("required-features")
            target["name"] = "source"
            report = {"commands": [], "target_counts": []}
            ci.run_test_artifacts(root, preflight, "vm", "cpu-only", build(), None, report)
            self.assertEqual(report["target_counts"][0]["executed"], 0)
            self.assertIsNotNone(report["target_counts"][0]["skipped"])
            with self.assertRaises(ci.PolicyError):
                ci.run_test_artifacts(root, preflight, "vm", "source-mutations", build(), None,
                                      {"commands": [], "target_counts": []})
            for invalid in [build(package_id="compiler-fixture"), {"stdout": ""},
                            build(dict(target, src_path=str(root / "wrong.rs")))]:
                with self.assertRaises(ci.PolicyError):
                    ci.run_test_artifacts(root, preflight, "vm", "cpu-only", invalid, None,
                                          {"commands": [], "target_counts": []})

    def test_target_redirection_and_non_directory_parents_fail_before_dispatch(self):
        for crate in ci.CRATES:
            for relative in ["target", "target/private-ci", f"target/private-ci/{crate}"]:
                for kind in ["symlink", "dangling-symlink", "file", "fifo"]:
                    with self.subTest(crate=crate, relative=relative, kind=kind), tempfile.TemporaryDirectory() as tmp:
                        root = Path(tmp) / "checkout"
                        root.mkdir()
                        manifest = root / ci.CRATES[crate]
                        manifest.parent.mkdir(parents=True, exist_ok=True)
                        manifest.write_text('[features]\n')
                        blocked = root / relative
                        blocked.parent.mkdir(parents=True, exist_ok=True)
                        outside = Path(tmp) / "outside"
                        if kind == "symlink":
                            outside.mkdir()
                            blocked.symlink_to(outside, target_is_directory=True)
                        elif kind == "dangling-symlink":
                            blocked.symlink_to(outside, target_is_directory=True)
                        elif kind == "file":
                            blocked.write_text("not a directory")
                        else:
                            os.mkfifo(blocked)
                        config = "cpu-only" if crate == "vm" else 0
                        with self.assertRaises(ci.PolicyError):
                            ci.cargo_command(root, "cargo", crate, "check", config)
                        report = {"commands": [], "target_counts": []}
                        with self.assertRaises(ci.PolicyError):
                            ci.run_test_artifacts(root, {}, crate, config, {"stdout": ""}, None, report)
                        self.assertEqual(report["commands"], [])

    def test_target_admission_rejects_symlinked_checkout_ancestor(self):
        with tempfile.TemporaryDirectory() as tmp:
            real = Path(tmp) / "real"
            real.mkdir()
            (real / "Cargo.toml").write_text('[features]\n')
            alias = Path(tmp) / "alias"
            alias.symlink_to(real, target_is_directory=True)
            with self.assertRaises(ci.PolicyError):
                ci.cargo_command(alias, "cargo", "compiler", "check", 0)

    def test_applicable_vm_suite_cannot_pass_with_only_ignored_tests(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary = root / "target/private-ci/vm/harness"
            binary.parent.mkdir(parents=True)
            binary.write_text(
                f"#!{sys.executable}\nimport sys\n"
                'if "--list" in sys.argv: print("ignored_case: test\\n\\n1 test, 0 benchmarks")\n'
                'else: print("test result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out;")\n'
            )
            binary.chmod(0o700)
            for config, name in [("cpu-only", "cpu"), ("source-mutations", "cpu"),
                                 ("source-mutations", "source"), ("source-mutations", "mutations")]:
                with self.subTest(config=config, target=name):
                    target = {"kind": ["test"], "name": name, "src_path": str(root / "suite.rs"), "test": True}
                    preflight = {"crates": {"vm": {"package_id": "vm-fixture", "cargo_targets": [target]}}}
                    build = {"stdout": json.dumps({
                        "reason": "compiler-artifact", "profile": {"test": True},
                        "package_id": "vm-fixture", "target": target, "executable": str(binary),
                    })}
                    report = {"commands": [], "target_counts": []}
                    with self.assertRaises(ci.PolicyError):
                        ci.run_test_artifacts(root, preflight, "vm", config, build, None, report)
                    count = report["target_counts"][0]
                    self.assertEqual(count["discovered"], 1)
                    self.assertEqual(count["executed"], 0)
                    self.assertEqual(count["passed"], 0)
                    self.assertEqual(count["ignored"], 1)
                    self.assertIsNone(count["skipped"])
            binary.write_text(
                f"#!{sys.executable}\nimport sys\n"
                'if "--list" in sys.argv: print("passing_case: test\\nignored_case: test\\n\\n2 tests, 0 benchmarks")\n'
                'else: print("test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out;")\n'
            )
            report = {"commands": [], "target_counts": []}
            ci.run_test_artifacts(root, preflight, "vm", "source-mutations", build, None, report)
            self.assertEqual(report["target_counts"][0]["discovered"], 2)
            self.assertEqual(report["target_counts"][0]["executed"], 1)
            self.assertEqual(report["target_counts"][0]["passed"], 1)
            self.assertEqual(report["target_counts"][0]["ignored"], 1)

    def test_discovered_suite_nonzero_exit_cannot_be_recorded_as_passed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary = root / "target/private-ci/vm/harness"
            binary.parent.mkdir(parents=True)
            binary.write_text(
                f"#!{sys.executable}\nimport sys\n"
                'if "--list" in sys.argv: print("real_case: test\\n\\n1 test, 0 benchmarks")\n'
                'else: print("failing test execution"); sys.exit(7)\n'
            )
            binary.chmod(0o700)
            target = {"kind": ["test"], "name": "cpu", "src_path": str(root / "cpu.rs"), "test": True}
            preflight = {"crates": {"vm": {"package_id": "vm-fixture", "cargo_targets": [target]}}}
            build = {"stdout": json.dumps({"reason": "compiler-artifact", "profile": {"test": True},
                                          "package_id": "vm-fixture", "target": target, "executable": str(binary)})}
            report = {"commands": [], "target_counts": []}
            with self.assertRaises(ci.PolicyError) as caught:
                ci.run_test_artifacts(root, preflight, "vm", "cpu-only", build, None, report)
            self.assertEqual(caught.exception.result["exit_code"], 7)
            self.assertEqual(caught.exception.result["stdout"], "failing test execution\n")
            self.assertEqual(caught.exception.result["crate"], "vm")
            self.assertEqual(caught.exception.result["config"], "cpu-only")
            self.assertEqual(caught.exception.result["phase"], "execution")
            self.assertEqual(report["target_counts"][0]["discovered"], 1)
            self.assertEqual(report["target_counts"][0]["passed"], 0)

    def test_failed_output_budget_retains_a_truncated_process_record(self):
        with self.assertRaises(ci.PolicyError) as caught:
            ci.successful(
                [
                    sys.executable,
                    "-c",
                    'import sys;sys.stdout.write("x"*1_100_000);sys.exit(7)',
                ]
            )
        record = caught.exception.result
        self.assertIsNotNone(record)
        self.assertEqual(record["termination"], "output-limit")
        self.assertTrue(record["stdout_truncated"])
        self.assertEqual(len(record["stdout"]), ci.MAX_BYTES)

    def test_cargo_child_uses_the_pinned_compiler_despite_path_substitution(self):
        import subprocess

        rustc = subprocess.check_output(["rustup", "which", "rustc"], text=True).strip()
        cargo = subprocess.check_output(["rustup", "which", "cargo"], text=True).strip()
        rustdoc = subprocess.check_output(
            ["rustup", "which", "rustdoc"], text=True
        ).strip()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "src").mkdir()
            (root / "Cargo.toml").write_text(
                '[package]\nname="compiler-pin-fixture"\nversion="0.1.0"\nedition="2024"\n[workspace]\n'
            )
            (root / "src/lib.rs").write_text(
                '#[cfg(review_injected)] compile_error!("wrong compiler executed");\npub fn answer()->u32 {42}\n'
            )
            wrapper = root / "rustc"
            import shlex

            wrapper.write_text(
                "#!/bin/sh\nexec "
                + shlex.quote(rustc)
                + ' --cfg review_injected "$@"\n'
            )
            wrapper.chmod(0o700)
            with patch.dict(
                os.environ, {"PATH": str(root) + os.pathsep + os.environ["PATH"]}
            ):
                environment = ci.compiler_environment(
                    {"tools": {"rustc": {"path": rustc}, "rustdoc": {"path": rustdoc}}}
                )
                result = ci.successful(
                    [cargo, "check", "--offline"], cwd=root, env=environment
                )
            self.assertEqual(result["exit_code"], 0)


class RepositoryLayoutTests(unittest.TestCase):
    ROOT = Path(__file__).resolve().parents[1]

    def setUp(self):
        self.policy = json.loads((self.ROOT / "ci/policy.json").read_text())
        repo_map = self.ROOT.parent / "infrastructure/repo-map.json"
        if not repo_map.is_file():
            self.skipTest(
                "needs the integrated workspace repository map (infrastructure/repo-map.json from noxred-research/khan-internal); "
                "run these tests from the khan/ directory of a workspace assembled by khan-internal/scripts/assemble_workspace.py"
            )
        self.repo_map = json.loads(repo_map.read_text())

    def violations(self, repository, mutate):
        workflow = ci.expected_workflow(self.policy, repository)
        mutate(workflow)
        with self.assertRaises(ci.PolicyError) as caught:
            ci.validate_workflow(workflow, self.policy, repository)
        return str(caught.exception)

    def test_committed_workflows_equal_the_closed_graph_of_each_planned_layout(self):
        self.assertEqual(
            sorted(self.policy["repository_layouts"]), sorted(ci.LAYOUT_REPOSITORIES)
        )
        sources = set()
        for repository, layout in self.policy["repository_layouts"].items():
            path = self.ROOT / layout["workflow_source"]
            sources.add(path)
            workflow = ci.read_workflow(path)
            self.assertEqual(ci.workflow_violations(workflow, self.policy), [])
            self.assertEqual(
                workflow, ci.expected_workflow(self.policy, repository), repository
            )
            self.assertEqual(
                ci.validate_workflow(workflow, self.policy, repository),
                {"publication_authorized": False, "policy": "passed"},
            )
        self.assertEqual(len(sources), 4)
        self.assertEqual(
            {p.name for p in (self.ROOT / "ci/workflows").iterdir()},
            {Path(layout["workflow_source"]).name for layout in self.policy["repository_layouts"].values()},
        )

    def test_layout_workflow_cannot_be_admitted_for_another_repository(self):
        for repository in ci.LAYOUT_REPOSITORIES:
            for other in ci.LAYOUT_REPOSITORIES:
                if other == repository:
                    continue
                with self.assertRaises(ci.PolicyError):
                    ci.validate_workflow(
                        ci.expected_workflow(self.policy, other), self.policy, repository
                    )

    def test_real_repository_map_and_paths_match_the_policy_layouts(self):
        result = ci.validate_repository_map(
            self.policy, self.repo_map, self.ROOT.parent
        )
        self.assertEqual(result["paths"], "checked")
        self.assertEqual(result["repositories"], sorted(ci.LAYOUT_REPOSITORIES))
        report = ci.layout_report(self.ROOT, require_repo_map=True)
        self.assertEqual(report["qualification"], "not-evaluated")
        self.assertEqual(report["remote_qualification"], "not-performed")
        self.assertIs(report["publication_authorized"], False)

    def test_repository_map_drift_fails_closed(self):
        def mutated(change):
            value = copy.deepcopy(self.repo_map)
            change(value)
            return value

        for change in [
            lambda m: m["repositories"].pop(),
            lambda m: m["repositories"].append(dict(m["repositories"][0])),
            lambda m: m.update(publication_authorized=True),
            lambda m: m.update(worktrees_allowed=True),
            lambda m: m.update(nested_git_allowed=True),
            lambda m: m.update(current_branch_only=False),
            lambda m: m["repositories"][2].update(planned_visibility="public"),
            lambda m: m["repositories"][2].update(local_paths=["elsewhere/"]),
            lambda m: m["repositories"][1].update(name="khan-language/designs"),
        ]:
            with self.subTest(change=change):
                with self.assertRaises(ci.PolicyError):
                    ci.validate_repository_map(self.policy, mutated(change))

    def test_missing_or_symlinked_layout_path_fails_in_an_integrated_workspace(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for layout in self.policy["repository_layouts"].values():
                for relative in layout["required_paths"]:
                    path = root / (layout["integrated_prefix"] + relative)
                    if relative.endswith("/"):
                        path.mkdir(parents=True, exist_ok=True)
                    else:
                        path.parent.mkdir(parents=True, exist_ok=True)
                        path.write_text("x")
            self.assertEqual(
                ci.validate_repository_map(self.policy, self.repo_map, root)["paths"],
                "checked",
            )
            (root / "website/package.json").unlink()
            with self.assertRaises(ci.PolicyError):
                ci.validate_repository_map(self.policy, self.repo_map, root)
            (root / "website/package.json").symlink_to(root / "website/wrangler.jsonc")
            with self.assertRaises(ci.PolicyError):
                ci.validate_repository_map(self.policy, self.repo_map, root)

    def test_layout_report_without_a_repository_map_reports_not_checked(self):
        with tempfile.TemporaryDirectory() as tmp:
            standalone = Path(tmp) / "khan"
            (standalone / "ci").mkdir(parents=True)
            (standalone / "ci/policy.json").write_bytes(
                (self.ROOT / "ci/policy.json").read_bytes()
            )
            (standalone / "ci/workflows").mkdir()
            for path in (self.ROOT / "ci/workflows").iterdir():
                (standalone / "ci/workflows" / path.name).write_bytes(path.read_bytes())
            report = ci.layout_report(standalone)
            self.assertEqual(report["repository_map"], "not-checked")
            with self.assertRaises(ci.PolicyError):
                ci.layout_report(standalone, require_repo_map=True)

    def test_missing_qualification_report_dependency_is_rejected(self):
        for repository in ci.LAYOUT_REPOSITORIES:
            for mutate in [
                lambda w: w["jobs"].pop("qualification-report"),
                lambda w: w["jobs"]["qualification-report"].pop("needs"),
                lambda w: w["jobs"]["qualification-report"].update(needs=["other"]),
                lambda w: w["jobs"]["qualification-report"].update(
                    **{"if": "always()"}
                ),
                lambda w: w["jobs"].update(
                    summary={"runs-on": "ubuntu-24.04", "needs": ["correctness"], "steps": []}
                ),
            ]:
                with self.subTest(repository=repository):
                    self.assertIn(
                        "missing-qualification-report",
                        self.violations(repository, mutate),
                    )

    def test_unprotected_refs_are_rejected(self):
        for repository in ci.LAYOUT_REPOSITORIES:
            for mutate in [
                lambda w: w["on"].update(push={}),
                lambda w: w["on"].update(push={"branches": ["**"]}),
                lambda w: w["on"].update(push={"branches": ["main", "feature/*"]}),
                lambda w: w["on"].update(push={"branches": ["develop"]}),
                lambda w: w["on"].update(push={"branches-ignore": ["gh-pages"]}),
                lambda w: w["on"].update(pull_request={"branches": ["*"]}),
            ]:
                with self.subTest(repository=repository):
                    self.assertIn("unprotected-ref", self.violations(repository, mutate))
        self.assertIn(
            "privileged-trigger",
            self.violations(
                "khan-language/khan", lambda w: w["on"].update(pull_request_target={})
            ),
        )

    def test_non_sha_pinned_actions_are_rejected(self):
        for action in [
            "actions/checkout@v7",
            "actions/checkout@main",
            "actions/checkout@3d3c42e",
            "actions/checkout@" + "A" * 40,
            "actions/checkout",
            "./local-action",
            "docker://alpine:3.21",
            "actions/checkout@" + "0" * 39,
        ]:
            for repository in ci.LAYOUT_REPOSITORIES:
                with self.subTest(action=action, repository=repository):
                    self.assertIn(
                        "unpinned-action",
                        self.violations(
                            repository,
                            lambda w: w["jobs"]["qualification-report"]["steps"][0].update(
                                uses=action
                            ),
                        ),
                    )
        self.assertIn(
            "unpinned-action",
            self.violations(
                "khan-language/website",
                lambda w: w["jobs"]["correctness"]["steps"].append(
                    {"uses": "actions/setup-node@v6"}
                ),
            ),
        )
        self.assertIn(
            "unpinned-action",
            self.violations(
                "khan-language/website",
                lambda w: w["jobs"].update(
                    reuse={"uses": "owner/repo/.github/workflows/x.yml@main", "needs": ["qualification-report"]}
                ),
            ),
        )

    def test_credential_exposure_is_rejected_everywhere(self):
        for repository in ci.LAYOUT_REPOSITORIES:
            for mutate in [
                lambda w: w.update(permissions={"contents": "read", "id-token": "write"}),
                lambda w: w["jobs"]["correctness"].update(permissions={"contents": "write"}),
                lambda w: w["jobs"]["correctness"]["steps"][0]["with"].update(
                    **{"persist-credentials": True}
                ),
                lambda w: w["jobs"]["correctness"]["steps"][0]["with"].pop(
                    "persist-credentials"
                ),
                lambda w: w["jobs"]["correctness"]["steps"][0]["with"].update(
                    token="${{ github.token }}"
                ),
                lambda w: w["jobs"]["correctness"]["steps"][-1].update(
                    env={"API_KEY": "x"}
                ),
                lambda w: w["jobs"]["correctness"].update(
                    env={"NODE_AUTH_TOKEN": "${{ secrets.NPM }}"}
                ),
                lambda w: w["jobs"]["correctness"].update(secrets="inherit"),
                lambda w: w["jobs"]["correctness"]["steps"][-1].update(
                    run="echo ${{ secrets.DEPLOY_KEY }}"
                ),
                lambda w: w["jobs"]["correctness"]["steps"][-1].update(
                    run="git clone https://user:hunter2@example.invalid/x.git"
                ),
                lambda w: w["jobs"]["correctness"]["steps"][-1].update(
                    run="echo $GITHUB_TOKEN"
                ),
            ]:
                with self.subTest(repository=repository):
                    self.assertIn(
                        "credential-exposure", self.violations(repository, mutate)
                    )

    def test_premature_tag_publication_is_rejected(self):
        for repository in ci.LAYOUT_REPOSITORIES:
            for mutate in [
                lambda w: w["on"].update(push={"branches": ["main"], "tags": ["v*"]}),
                lambda w: w["on"].update(push={"tags-ignore": ["x"]}),
                lambda w: w["on"].update(release={"types": ["published"]}),
                lambda w: w["on"].update(create={}),
                lambda w: w["jobs"].update(
                    publish={
                        "needs": ["qualification-report"],
                        "runs-on": "ubuntu-24.04",
                        "steps": [],
                    }
                ),
                lambda w: w["jobs"]["correctness"].update(environment="production"),
                lambda w: w["jobs"]["correctness"]["steps"].append(
                    {"run": "gh release create v1"}
                ),
                lambda w: w["jobs"]["correctness"]["steps"].append({"run": "git push origin v1"}),
                lambda w: w["jobs"]["correctness"]["steps"].append(
                    {"run": "cargo publish"}
                ),
                lambda w: w["jobs"]["correctness"]["steps"].append(
                    {"run": "npx wrangler deploy"}
                ),
                lambda w: w["jobs"]["correctness"]["steps"].append(
                    {"run": "echo ok", "if": "startsWith(github.ref, 'refs/tags/')"}
                ),
                lambda w: w["jobs"]["correctness"]["steps"].append(
                    {"uses": "softprops/action-gh-release@" + "a" * 40}
                ),
            ]:
                with self.subTest(repository=repository):
                    self.assertIn(
                        "premature-tag-publication", self.violations(repository, mutate)
                    )

    def test_publication_job_depending_on_the_report_is_still_not_admitted(self):
        message = self.violations(
            "khan-language/khan",
            lambda w: w["jobs"].update(
                publish={
                    "needs": ["qualification-report"],
                    "runs-on": "ubuntu-24.04",
                    "steps": [],
                }
            ),
        )
        self.assertNotIn("missing-qualification-report", message)
        self.assertIn("premature-tag-publication", message)

    def test_extra_or_altered_commands_fail_the_closed_graph(self):
        for repository in ci.LAYOUT_REPOSITORIES:
            for mutate in [
                lambda w: w["jobs"]["correctness"]["steps"].append({"run": "true"}),
                lambda w: w["jobs"]["correctness"]["steps"][-1].update(run="true"),
                lambda w: w["jobs"]["correctness"].update(**{"runs-on": "self-hosted"}),
                lambda w: w["jobs"]["correctness"].update(**{"continue-on-error": True}),
            ]:
                with self.subTest(repository=repository):
                    self.violations(repository, mutate)

    def test_policy_layouts_are_closed_and_cannot_smuggle_violations(self):
        for change in [
            lambda p: p["repository_layouts"].pop("khan-language/design"),
            lambda p: p["repository_layouts"].update(extra={}),
            lambda p: p.update(protected_refs=["*"]),
            lambda p: p.update(protected_refs=[]),
            lambda p: p.update(checkout="actions/checkout@v7"),
            lambda p: p["repository_layouts"]["khan-language/khan"]["commands"][0].update(
                run="cargo test"
            ),
            lambda p: p["repository_layouts"]["khan-language/website"].update(
                commands=[{"name": "ship", "run": "gh release create v1"}]
            ),
            lambda p: p["repository_layouts"]["khan-language/website"].update(
                commands=[{"name": "ship", "run": "echo ${{ secrets.TOKEN }}"}]
            ),
            lambda p: p["repository_layouts"]["khan-language/design"].update(
                report_command="true"
            ),
            lambda p: p["repository_layouts"]["khan-language/design"].update(
                workflow_source="ci/workflows/correctness.yml"
            ),
            lambda p: p["repository_layouts"]["khan-language/design"].update(
                required_paths=["../outside"]
            ),
            lambda p: p["repository_layouts"]["khan-language/design"].update(tools=["curl"]),
            lambda p: p["repository_layouts"]["khan-language/design"].update(extra=1),
            lambda p: p.update(workflow_command="python3 tools/ci.py run --out target/ci-run"),
        ]:
            policy = copy.deepcopy(self.policy)
            change(policy)
            with self.subTest(change=change):
                with self.assertRaises(ci.PolicyError):
                    ci.validate_policy(policy)

    def test_tool_probe_steps_use_the_exact_policy_versions(self):
        website = ci.expected_workflow(self.policy, "khan-language/website")
        self.assertEqual(
            website["jobs"]["correctness"]["steps"][1]["run"],
            'test "$(node --version)" = "v26.15.0"',
        )
        design = ci.expected_workflow(self.policy, "khan-language/design")
        self.assertEqual(
            design["jobs"]["correctness"]["steps"][1]["run"],
            'test "$(python3 --version)" = "Python 3.14.11"',
        )


def _steps(w):
    return w["jobs"]["correctness"]["steps"]


# One seeded violating mutation per workflow rule.
WORKFLOW_CANARIES = {
    "unreviewed-structure": lambda w: w["jobs"]["correctness"].update(steps="not a list"),
    "unreviewed-trigger": lambda w: w["on"].update(watch={}),
    "privileged-trigger": lambda w: w["on"].update(pull_request_target={}),
    "unprotected-ref": lambda w: w["on"].update(push={"branches": ["develop"]}),
    "premature-tag-publication": lambda w: w["on"].update(
        push={"branches": ["main"], "tags": ["v*"]}
    ),
    "credential-exposure": lambda w: w.update(permissions={"contents": "write"}),
    "untrusted-input-credentials": lambda w: w["jobs"]["correctness"].update(
        env={"DEPLOY_TOKEN": "x"}
    ),
    "error-suppression": lambda w: w["jobs"]["correctness"].update(
        **{"continue-on-error": True}
    ),
    "unpinned-action": lambda w: _steps(w)[0].update(uses="actions/checkout@v4"),
    "missing-qualification-report": lambda w: w["jobs"].pop("qualification-report"),
    "self-hosted-runner": lambda w: w["jobs"]["correctness"].update(
        **{"runs-on": ["self-hosted", "linux"]}
    ),
    "unpinned-runner": lambda w: w["jobs"]["correctness"].update(
        **{"runs-on": "ubuntu-latest"}
    ),
    "unlocked-cargo": lambda w: _steps(w).append({"run": "cargo test --all-targets"}),
    "unpinned-install": lambda w: _steps(w).append(
        {"run": "cargo install --locked cargo-audit"}
    ),
    "floating-toolchain": lambda w: _steps(w).append({"run": "rustup default stable"}),
    "unpinned-download": lambda w: _steps(w).append(
        {"run": "curl -L https://example.invalid/tool -o /usr/local/bin/tool"}
    ),
}


def _tree(files):
    root = Path(tempfile.mkdtemp(prefix="khan-ci-reach-"))
    for name in files:
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("fn main() {}\n")
    return root


def _targets(root, kind, *names):
    return [
        {"kind": [kind], "name": name, "src_path": str(root / path)} for name, path in names
    ]


class PolicyCanaryTests(unittest.TestCase):
    """Every locally enforced rule has a killed violating fixture and a passing control."""

    def setUp(self):
        self.policy = json.loads(
            (Path(__file__).parents[1] / "ci/policy.json").read_text()
        )

    def policy_canaries(self):
        def mutated(change):
            def run():
                policy = copy.deepcopy(self.policy)
                change(policy)
                ci.validate_policy(policy)

            return run

        def layout(policy):
            return policy["repository_layouts"][ci.KHAN_REPOSITORY]

        good_tree = _tree(["tests/a.rs", "tests/b.rs"])
        both = _targets(good_tree, "test", ("a", "tests/a.rs"), ("b", "tests/b.rs"))
        orphan_tree = _tree(["tests/a.rs", "tests/b.rs"])
        no_tests = _tree(["src/lib.rs"])
        no_lock = _tree(["src/lib.rs"])
        lock = _tree(["Cargo.lock"])
        toolchain = lambda channel: {
            "toolchain": {
                "channel": channel,
                "profile": "minimal",
                "components": ["rustfmt", "clippy"],
            }
        }
        package = lambda publish: {
            "package": {"rust-version": self.policy["minimum_toolchain"], "publish": publish}
        }
        return {
            "minimum-toolchain": (
                mutated(lambda p: p.update(minimum_toolchain="1.90.0")),
                mutated(lambda p: None),
            ),
            "exact-tool-versions": (
                mutated(lambda p: p["tools"].update(node="v24")),
                mutated(lambda p: None),
            ),
            "toolchain-file": (
                lambda: ci.check_toolchain_file(toolchain("stable"), self.policy),
                lambda: ci.check_toolchain_file(
                    toolchain(self.policy["minimum_toolchain"]), self.policy
                ),
            ),
            "manifest-pins": (
                lambda: ci.check_manifest_pins(package(True), self.policy),
                lambda: ci.check_manifest_pins(package(False), self.policy),
            ),
            "lockfile": (
                lambda: ci.check_lockfile(no_lock),
                lambda: ci.check_lockfile(lock),
            ),
            "required-targets": (
                mutated(lambda p: layout(p).update(required_paths=[])),
                mutated(lambda p: None),
            ),
            "required-commands": (
                mutated(lambda p: layout(p).update(commands=[])),
                mutated(lambda p: None),
            ),
            "reachability": (
                lambda: ci.check_reachability(
                    ci.reachability_accounting(
                        orphan_tree,
                        _targets(orphan_tree, "test", ("a", "tests/a.rs")),
                    )
                ),
                lambda: ci.check_reachability(ci.reachability_accounting(good_tree, both)),
            ),
            "zero-test-target": (
                lambda: ci.check_reachability(ci.reachability_accounting(no_tests, [])),
                lambda: ci.check_reachability(ci.reachability_accounting(good_tree, both)),
            ),
            "test-counts": (
                lambda: ci.parse_discovery("0 tests, 0 benchmarks\n"),
                lambda: ci.parse_discovery("a: test\n1 test, 0 benchmarks\n"),
            ),
            "feature-matrix": (
                lambda: ci.feature_matrix({"features": {"bad name": []}}),
                lambda: ci.feature_matrix({"features": {"good": []}}),
            ),
            "vacuous-assertions": (
                lambda: ci.check_vacuous("assert!(true);", "x.rs"),
                lambda: ci.check_vacuous("assert_eq!(value(), 3);", "x.rs"),
            ),
        }

    def test_the_registry_and_the_canaries_name_exactly_the_same_rules(self):
        policy_rules = {c for c, e in ci.POLICY_RULES.items() if e[0] == "policy"}
        workflow_rules = {c for c, e in ci.POLICY_RULES.items() if e[0] == "workflow"}
        self.assertEqual(workflow_rules, set(WORKFLOW_CANARIES))
        self.assertEqual(policy_rules, set(self.policy_canaries()))
        self.assertFalse(workflow_rules & set(ci.EXTERNAL_RULES))

    def test_every_code_the_workflow_rules_can_emit_is_registered(self):
        tree = ast.parse((Path(__file__).with_name("ci.py")).read_text())
        emitted = {
            node.args[0].value
            for node in ast.walk(tree)
            if isinstance(node, ast.Call)
            and isinstance(node.func, ast.Name)
            and node.func.id == "flag"
            and node.args
            and isinstance(node.args[0], ast.Constant)
        }
        self.assertTrue(emitted)
        self.assertEqual(emitted, {c for c, e in ci.POLICY_RULES.items() if e[0] == "workflow"})

    def test_each_workflow_rule_is_killed_by_its_own_fixture_and_not_by_the_clean_graph(self):
        for repository in ci.LAYOUT_REPOSITORIES:
            clean = ci.expected_workflow(self.policy, repository)
            self.assertEqual(ci.workflow_violations(clean, self.policy), [])
            for code, mutate in WORKFLOW_CANARIES.items():
                with self.subTest(repository=repository, rule=code):
                    workflow = copy.deepcopy(clean)
                    mutate(workflow)
                    found = ci.workflow_violations(workflow, self.policy)
                    self.assertTrue(any(v.startswith(code + ":") for v in found), found)
                    with self.assertRaises(ci.PolicyError):
                        ci.validate_workflow(workflow, self.policy, repository)

    def test_each_policy_rule_is_killed_by_its_own_fixture_and_passes_its_control(self):
        for code, (violating, control) in self.policy_canaries().items():
            with self.subTest(rule=code):
                control()
                with self.assertRaises(ci.PolicyError) as caught:
                    violating()
                self.assertIn(ci.POLICY_RULES[code][2], str(caught.exception))

    def test_external_rules_are_declared_not_silently_passed(self):
        report = ci.policy_rules_report()
        self.assertEqual(set(report["local"]), set(ci.POLICY_RULES))
        self.assertTrue(report["external"])
        self.assertTrue(all(reason.strip() for reason in report["external"].values()))
        self.assertIs(report["publication_authorized"], False)
        self.assertEqual(report["remote_qualification"], "not-performed")
        for required in (
            "protected-ref-enforcement",
            "blocking-lint-green-default-branch",
            "clean-checkout-run",
        ):
            self.assertIn(required, report["external"])

    def test_exclusive_profile_rule_stays_inapplicable_only_while_no_features_exist(self):
        core = Path(__file__).parents[1]
        for relative in ("Cargo.toml",):
            manifest = tomllib.loads((core / relative).read_text())
            self.assertNotIn(
                "features",
                manifest,
                "a crate gained features: decide mutually exclusive profiles and register the rule",
            )

    def test_reachability_accounts_for_shadowed_and_foreign_sources(self):
        root = _tree(["tests/a.rs", "tests/a/main.rs", "benches/speed.rs", "examples/e.rs"])
        report = ci.reachability_accounting(
            root,
            _targets(root, "test", ("a", "tests/a.rs"))
            + _targets(root, "example", ("e", "examples/e.rs")),
        )
        self.assertEqual(report["test"]["shadowed_ids"], ["a"])
        self.assertEqual(report["test"]["orphans"], ["tests/a/main.rs"])
        self.assertEqual(report["bench"]["orphans"], ["benches/speed.rs"])
        self.assertEqual(report["example"]["orphans"], [])
        with self.assertRaises(ci.PolicyError):
            ci.check_reachability(report)
        outside = _tree(["tests/a.rs", "elsewhere/b.rs"])
        report = ci.reachability_accounting(
            outside,
            _targets(outside, "test", ("a", "tests/a.rs"), ("b", "elsewhere/b.rs")),
        )
        self.assertEqual(report["test"]["foreign_targets"], ["b"])
        with self.assertRaises(ci.PolicyError) as caught:
            ci.check_reachability(report)
        self.assertIn("conventional source layout", str(caught.exception))

    def test_untrusted_input_reachability_lists_credentials_per_trigger(self):
        clean = ci.expected_workflow(self.policy)
        reach = ci.untrusted_input_reachability(clean)
        self.assertEqual(set(reach), {"pull_request", "push", "workflow_dispatch"})
        self.assertTrue(all(not r["credential_refs"] for r in reach.values()))
        self.assertTrue(
            all(r["jobs"] == ["correctness", "qualification-report"] for r in reach.values())
        )
        workflow = copy.deepcopy(clean)
        workflow["jobs"]["correctness"]["env"] = {"DEPLOY_TOKEN": "x"}
        workflow["jobs"]["qualification-report"]["steps"][0]["with"].pop(
            "persist-credentials"
        )
        reach = ci.untrusted_input_reachability(workflow)
        for trigger, entry in reach.items():
            with self.subTest(trigger=trigger):
                self.assertIn("correctness: job env", entry["credential_refs"])
                self.assertIn(
                    "qualification-report: step 0 persisted checkout credentials",
                    entry["credential_refs"],
                )
        violations = ci.workflow_violations(workflow, self.policy)
        for trigger in reach:
            self.assertTrue(
                any(v.startswith(f"untrusted-input-credentials: trigger {trigger} ") for v in violations),
                violations,
            )
        # A credential-free job needing a credentialed job inherits its reach.
        workflow = copy.deepcopy(clean)
        workflow["jobs"]["correctness"]["steps"][-1]["env"] = {"API_KEY": "x"}
        reach = ci.untrusted_input_reachability(workflow)["pull_request"]["credential_refs"]
        self.assertEqual(reach, ["correctness: step %d env" % (len(_steps(workflow)) - 1)])

    def test_command_rules_accept_locked_pinned_and_digest_checked_commands(self):
        def codes(command):
            found = []
            ci.command_violations(command, "step", lambda code, detail: found.append(code))
            return found

        for command in [
            "cargo test --locked --offline",
            "cargo fmt --manifest-path vm/Cargo.toml -- --check",
            "cargo install ripgrep --version 14.1.1 --locked",
            "cargo install ripgrep@14.1.1 --locked",
            "python3 tools/ci.py run --out target/ci-run",
            "curl -fsSL -o tool https://example.invalid/tool && sha256sum -c tool.sha256",
            "git diff --exit-code",
        ]:
            with self.subTest(command=command):
                self.assertEqual(codes(command), [])
        for command, expected in [
            ("cargo build && cargo test --locked", "unlocked-cargo"),
            ("cargo install ripgrep --version 14 --locked", "unpinned-install"),
            ("cargo install ripgrep --version 14.1.1", "unpinned-install"),
            ("wget https://example.invalid/tool", "unpinned-download"),
            ("curl https://example.invalid/i.sh | bash", "unpinned-download"),
            ("pip install requests", "unpinned-download"),
            ("rustup update", "floating-toolchain"),
            ("cargo +nightly test --locked", "floating-toolchain"),
        ]:
            with self.subTest(command=command):
                self.assertIn(expected, codes(command))

    def test_toolchain_action_input_must_be_an_exact_version(self):
        workflow = ci.expected_workflow(self.policy)
        _steps(workflow).append({"uses": self.policy["checkout"], "with": {"toolchain": "stable"}})
        self.assertTrue(
            any(v.startswith("floating-toolchain:") for v in ci.workflow_violations(workflow, self.policy))
        )
        _steps(workflow)[-1]["with"]["toolchain"] = "1.97.1"
        self.assertFalse(
            any(v.startswith("floating-toolchain:") for v in ci.workflow_violations(workflow, self.policy))
        )


class RetainedInspectReceiptTests(unittest.TestCase):
    ROOT = Path(__file__).resolve().parents[1]

    def test_the_recorded_python_pin_and_inspect_receipt_agree_with_the_policy(self):
        policy = json.loads((self.ROOT / "ci/policy.json").read_text())
        record = json.loads((self.ROOT / "ci/toolchain-sources.json").read_text())
        self.assertIs(record["publication_authorized"], False)
        python = record["python"]
        self.assertEqual(python["version"], policy["tools"]["python"])
        for key in ("source_sha256", "interpreter_sha256"):
            self.assertRegex(python[key], r"^[0-9a-f]{64}$")
        self.assertEqual(
            python["source_url"],
            f"https://www.python.org/ftp/python/{python['version']}/Python-{python['version']}.tgz",
        )
        pinned = record["inspect_receipt"]
        raw = (self.ROOT / pinned["path"]).read_bytes()
        self.assertEqual(ci.sha(raw), pinned["sha256"])
        receipt = json.loads(raw)
        self.assertEqual(receipt["kind"], "khan-local-ci-preflight")
        for name, version in policy["tools"].items():
            self.assertEqual(receipt["tools"][name]["version"], version, name)
        self.assertEqual(receipt["policy_sha256"], ci.sha((self.ROOT / "ci/policy.json").read_bytes()))
        self.assertEqual(receipt["qualification"], "not-evaluated")
        self.assertEqual(receipt["remote_qualification"], "not-performed")
        for crate, entry in receipt["crates"].items():
            for kind, accounting in entry["reachability"].items():
                with self.subTest(crate=crate, kind=kind):
                    self.assertEqual(accounting["orphans"], [])
                    self.assertEqual(accounting["foreign_targets"], [])
                    self.assertEqual(accounting["shadowed_ids"], [])
            self.assertGreater(entry["reachability"]["test"]["targets"], 0)


class PublicWorkflowTests(unittest.TestCase):
    ROOT = Path(__file__).resolve().parents[1]

    def setUp(self):
        self.policy = json.loads((self.ROOT / "ci/policy.json").read_text())

    def test_committed_public_workflows_obey_every_workflow_rule(self):
        directory = self.ROOT / ".github/workflows"
        names = sorted(p.name for p in directory.iterdir()) if directory.exists() else []
        self.assertTrue(set(names) <= {"correctness.yml", *ci.PUBLIC_WORKFLOWS}, names)
        for name in ci.PUBLIC_WORKFLOWS:
            with self.subTest(workflow=name):
                workflow = ci.read_workflow(directory / name)
                self.assertEqual(ci.workflow_violations(workflow, self.policy), [])

    def test_a_public_workflow_cannot_use_a_self_hosted_runner_or_an_unpinned_action(self):
        workflow = ci.read_workflow(self.ROOT / ".github/workflows/ci.yml")
        for mutate, code in [
            (lambda w: w["jobs"]["correctness"].update(**{"runs-on": ["self-hosted", "noxred"]}), "self-hosted-runner"),
            (lambda w: w["jobs"]["correctness"]["steps"][0].update(uses="actions/checkout@v7"), "unpinned-action"),
            (lambda w: w["on"].update(pull_request_target={}), "privileged-trigger"),
        ]:
            mutant = copy.deepcopy(workflow)
            mutate(mutant)
            with self.subTest(code=code):
                self.assertTrue(any(v.startswith(code + ":") for v in ci.workflow_violations(mutant, self.policy)))


if __name__ == "__main__":
    unittest.main()
