"""Behavioral tests for Captain crew delegation, Capy-style subagent prompt, and model='router'."""

from __future__ import annotations

import importlib.util
import sys
import types
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
ROUTER_PY = ROOT / "crates/radiata-cli/src/captain_router.py"
JOBS_PY = ROOT / "crates/radiata-cli/src/captain_jobs.py"


def _load_captain_router():
    spec = importlib.util.spec_from_file_location("captain_router_test_mod", ROUTER_PY)
    mod = importlib.util.module_from_spec(spec)
    assert spec and spec.loader
    spec.loader.exec_module(mod)
    return mod


class CaptainDelegateAndRouterTests(unittest.TestCase):
    def test_captain_route_model_handles_router_sentinel_dynamically(self):
        mod = _load_captain_router()
        fake_decision = types.SimpleNamespace(
            model="anthropic/claude-opus-5-5",
            thinking="high",
            reason="selected for complex task",
            exhausted=False,
        )
        fake_router = types.SimpleNamespace(
            routed_step_decision=mock.Mock(return_value=fake_decision),
            admission_decision=mock.Mock(side_effect=AssertionError("should not call admission_decision for router")),
        )
        with mock.patch.object(mod, "_router_module", return_value=fake_router):
            chosen, thinking, note = mod.captain_route_model(
                "router",
                "",
                prompt="audit the training script",
                role="reviewer",
                state_id="delegate",
            )
        self.assertEqual(chosen, "anthropic/claude-opus-5-5")
        self.assertEqual(thinking, "high")
        self.assertIn("router -> anthropic/claude-opus-5-5", note or "")
        fake_router.routed_step_decision.assert_called_once()

    def test_captain_route_model_router_returns_empty_when_disabled_or_exhausted(self):
        mod = _load_captain_router()
        fake_router = types.SimpleNamespace(routed_step_decision=mock.Mock(return_value=None))
        with mock.patch.object(mod, "_router_module", return_value=fake_router):
            chosen, thinking, note = mod.captain_route_model("router", "medium", prompt="hi")
        self.assertEqual(chosen, "")
        self.assertEqual(thinking, "medium")
        self.assertIsNone(note)

    def test_leader_prompt_has_capy_crew_subagent_rule_and_shell_instructions(self):
        text = JOBS_PY.read_text(encoding="utf-8")
        self.assertIn("via your shell tool (Bash, run_command, or similar)", text)
        self.assertIn("never spawn an ephemeral internal subagent", text)
        self.assertIn("delegate(provider,task,write,request_id,title?,model?,thinking?,specialist?)", text)
        self.assertIn("model == ROUTER_MODEL", text)
        self.assertIn("captain_route_model(\n                        ROUTER_MODEL", text)
        self.assertIn("sanitize-diff -> lint-gate -> validate -> unslop -> review-triad", text)
        self.assertIn("Use installed read-only machines proactively by default", text)

    def test_bundled_quality_modules_and_machines_have_valid_manifests_and_no_xhigh(self):
        import tomllib

        modules_root = ROOT / "prime-agent-runtime/src/rlm/modules"
        expected_modules = {
            "web-research",
            "sanitize-diff",
            "lint-gate",
            "validate",
            "unslop",
            "review-triad",
            "pr-checks",
        }
        found_modules = {p.parent.name for p in modules_root.glob("*/module.toml")}
        self.assertTrue(expected_modules <= found_modules, f"missing modules: {expected_modules - found_modules}")

        for manifest in modules_root.glob("*/module.toml"):
            raw = manifest.read_text(encoding="utf-8")
            self.assertNotIn("xhigh", raw, f"xhigh forbidden in {manifest}")
            parsed = tomllib.loads(raw)
            self.assertEqual(parsed["name"], manifest.parent.name)
            self.assertGreaterEqual(parsed["version"], 1)

        machines_root = ROOT / "prime-agent-runtime/src/rlm/machines"
        for name in ("builder", "dual-consensus", "prove-it", "review-sweep", "unslop-sweep", "web-research"):
            cap = machines_root / name / "captain.toml"
            self.assertTrue(cap.is_file(), f"{name} missing captain.toml")
            self.assertEqual(tomllib.loads(cap.read_text(encoding="utf-8")).get("access"), "read")
            toml_path = machines_root / name / "machine.toml"
            if toml_path.is_file():
                self.assertNotIn("xhigh", toml_path.read_text(encoding="utf-8"))

    def test_lint_gate_and_slop_scan_nodes_execute_deterministically(self):
        lint_path = ROOT / "prime-agent-runtime/src/rlm/modules/lint-gate/nodes/lint.py"
        spec = importlib.util.spec_from_file_location("lint_gate_node", lint_path)
        lint_mod = importlib.util.module_from_spec(spec)
        assert spec and spec.loader
        spec.loader.exec_module(lint_mod)
        ok = lint_mod.run({"lint_command": "true"})
        self.assertTrue(ok["passed"])
        bad = lint_mod.run({"lint_command": "false"})
        self.assertFalse(bad["passed"])

        slop_path = ROOT / "prime-agent-runtime/src/rlm/modules/unslop/nodes/slop_scan.py"
        spec2 = importlib.util.spec_from_file_location("slop_scan_node", slop_path)
        slop_mod = importlib.util.module_from_spec(spec2)
        assert spec2 and spec2.loader
        spec2.loader.exec_module(slop_mod)
        res = slop_mod.scan({"subject": "+// Step 1: delve into seamless tapestry"})
        self.assertIn("signals", res)

    def test_factory_approve_and_deny_wake_captain(self):
        factories_text = (ROOT / "crates/radiata-cli/src/captain_factories.py").read_text(encoding="utf-8")
        jobs_text = JOBS_PY.read_text(encoding="utf-8")
        backend_text = (ROOT / "crates/radiata-cli/src/captain_backend.py").read_text(encoding="utf-8")
        self.assertIn("CREATE TABLE IF NOT EXISTS factory_denials", backend_text)
        self.assertIn("def wake_captain_for_decision(p, origin, body):", factories_text)
        self.assertIn('if op == "factory-deny":', factories_text)
        self.assertIn("if actor == \"user\" and not already_approved:", factories_text)
        self.assertIn('f"grant-decline/{gid}"', jobs_text)

    def test_post_mortem_fixes_digest_sync_failover_dedupe_and_design_verify(self):
        import re

        backend_text = (ROOT / "crates/radiata-cli/src/captain_backend.py").read_text(encoding="utf-8")
        jobs_text = JOBS_PY.read_text(encoding="utf-8")

        # Execute the pure helper functions directly to verify runtime behavior.
        ns = {"re": re}
        start = backend_text.index("_NEEDS_NONE_INLINE =")
        end = backend_text.index("def needs_you_list(")
        exec(backend_text[start:end], ns)
        reconciled = ns["reconcile_digest_needs_you"](
            "Needs you - None.\n\nIn progress\n- Working on build",
            [{"kind": "draft_factory", "factory": "my-pipe", "label": "factory my-pipe"}],
        )
        self.assertNotIn("None.", reconciled)
        self.assertIn("my-pipe", reconciled)

        ns2 = {"re": re}
        s2 = jobs_text.index("def result_state(")
        e2 = jobs_text.index("def work(")
        exec(jobs_text[s2:e2], ns2)
        self.assertEqual(ns2["result_state"]("All good.\nNEEDS CAPTAIN: pick next step", is_lead=False), "waiting")
        self.assertEqual(ns2["result_state"]("All good.\nNEEDS YOU: approve deploy", is_lead=False), "needs_you")
        deduped = ns2["_dedupe_failover_prefix"](
            "I will design a cohesive factory for this repository. Now writing machine.toml.",
            ["I will design a cohesive factory for this repository."],
        )
        self.assertEqual(deduped, "Now writing machine.toml.")

        self.assertIn("MEMORY.md", backend_text)
        self.assertIn("verified_factories", jobs_text)
        self.assertIn("factory-list", jobs_text)
        self.assertIn("def _lease_owner_socket(", jobs_text)


if __name__ == "__main__":
    unittest.main()
