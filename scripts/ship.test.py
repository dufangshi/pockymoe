#!/usr/bin/env python3
import importlib.util
import json
import pathlib
import unittest
from types import SimpleNamespace
from unittest import mock

spec = importlib.util.spec_from_file_location("ship", pathlib.Path(__file__).with_name("ship.py"))
ship = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ship)


class VersionTests(unittest.TestCase):
    def test_next_version_is_the_patch_after_the_published_one(self):
        self.assertEqual(ship.next_version("0.14.12"), "0.14.13")
        self.assertEqual(ship.next_version("0.14.9"), "0.14.10")
        self.assertEqual(ship.next_version("0.14.12", "0.15.0"), "0.15.0")
        for bad in ("0.14.12", "0.14.3", "0.15", "v0.15.0"):
            with self.assertRaises(ship.Stop):
                ship.next_version("0.14.12", bad)

    def test_version_is_written_only_to_the_workspace_s_own_fields(self):
        package = ship.with_version("package.json", '{\n  "name": "x",\n  "version": "0.1.0",\n  "dependencies": {"a": "0.1.0"}\n}\n', "0.2.0")
        self.assertEqual(json.loads(package), {"name": "x", "version": "0.2.0", "dependencies": {"a": "0.1.0"}})
        cargo = '[workspace]\nmembers = []\n\n[workspace.package]\nedition = "2021"\nversion = "0.1.0"\n\n[workspace.dependencies]\nserde = { version = "0.1.0" }\n'
        self.assertEqual(ship.with_version("Cargo.toml", cargo, "0.2.0"), cargo.replace('\nversion = "0.1.0"\n\n[workspace.dep', '\nversion = "0.2.0"\n\n[workspace.dep'))
        lock = ('[[package]]\nname = "pockymoe"\nversion = "0.1.0"\n\n[[package]]\nname = "pockymoe-relay"\nversion = "0.1.0"\n\n'
                '[[package]]\nname = "pockymoelike"\nversion = "0.1.0"\n\n[[package]]\nname = "serde"\nversion = "0.1.0"\n')
        updated = ship.with_version("Cargo.lock", lock, "0.2.0")
        self.assertEqual(updated.count('version = "0.2.0"'), 2)
        self.assertIn('name = "pockymoelike"\nversion = "0.1.0"', updated)
        self.assertIn('name = "serde"\nversion = "0.1.0"', updated)
        with self.assertRaises(ship.Stop):
            ship.with_version("Cargo.lock", '[[package]]\nname = "serde"\nversion = "1.0.0"\n', "0.2.0")

    def test_the_real_files_keep_everything_but_the_version(self):
        for name in ("package.json", "Cargo.toml", "Cargo.lock"):
            text = (ship.ROOT / name).read_text()
            current = json.loads((ship.ROOT / "package.json").read_text())["version"]
            self.assertEqual(ship.with_version(name, text, current), text, name)
            self.assertNotEqual(ship.with_version(name, text, "99.0.0"), text, name)


class NotesTests(unittest.TestCase):
    def test_fragments_become_sections_in_order_with_one_headline(self):
        notes = ship.assemble_notes([
            "Summary: Schedules move into the dock\nNew: **Dock.** One entry\n  for three views.\nFixed: Checkboxes were invisible.\n",
            "# a comment\nSummary: environments need only a name.\nFixed: Images load.\nKnown limits: No quotas on overlayfs.\nChanged: Hooks run.\n",
        ])
        self.assertEqual(notes, "\n".join([
            "Schedules move into the dock; environments need only a name.", "",
            "**New**", "", "- **Dock.** One entry for three views.", "",
            "**Changed**", "", "- Hooks run.", "",
            "**Fixed**", "", "- Checkboxes were invisible.", "- Images load.", "",
            "**Known limits**", "", "- No quotas on overlayfs.", "",
            ship.CLOSING, ""]))
        self.assertTrue(ship.assemble_notes(["Fixed: One thing."], "A fix.").startswith("A fix.\n\n**Fixed**"))

    def test_unusable_fragments_stop_the_release(self):
        for fragments, summary in [(["Fixed: x"], None), (["Summary: nothing else"], None), (["stray text\nFixed: x"], "s"), (["Fixed:\n"], "s")]:
            with self.assertRaises(ship.Stop):
                ship.assemble_notes(fragments, summary)


class ScopeTests(unittest.TestCase):
    def test_web_only_changes_need_no_release(self):
        self.assertEqual(ship.device_changes(["apps/supervisor-web/src/a.tsx", "thread-ui.sha", "docs/x.md",
                                              ".github/workflows/ci.yml", "changes/a.md", "themes/x.css", ""]), [])

    def test_device_side_changes_are_listed_and_relay_only_code_is_not(self):
        self.assertEqual(ship.device_changes(["crates/runtime/src/a.rs", "config/codex-model-pricing.json",
                                              "skills/thread-interaction/SKILL.md", "scripts/setup.sh",
                                              "crates/relay/src/route_acl.rs", "Cargo.lock"]),
                         ["Cargo.lock", "config/codex-model-pricing.json", "crates/runtime/src/a.rs",
                          "scripts/setup.sh", "skills/thread-interaction/SKILL.md"])


class VersionDiffTests(unittest.TestCase):
    def test_a_version_bump_alone_is_not_a_change(self):
        bump = '--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1 +1 @@\n-version = "0.14.21"\n+version = "0.14.22"\n'
        self.assertTrue(ship.only_version_lines(bump))
        self.assertFalse(ship.only_version_lines(bump + '+checksum = "abc"\n'))
        self.assertFalse(ship.only_version_lines(""))


class WindowsTests(unittest.TestCase):
    def test_windows_is_built_only_when_asked_once_devices_tolerate_a_release_without_it(self):
        self.assertTrue(ship.build_windows("0.14.28", True))
        self.assertFalse(ship.build_windows("0.14.28", False))
        self.assertFalse(ship.build_windows("0.15.0", False))
        # Devices on an older latest refuse a release without every platform.
        for latest in ("0.14.27", "0.9.99"):
            self.assertTrue(ship.build_windows(latest, True))
            with self.assertRaisesRegex(ship.Stop, "--windows"):
                ship.build_windows(latest, False)

    def test_the_published_assets_include_windows_only_when_it_was_built(self):
        self.assertNotIn(ship.WINDOWS_ASSET, ship.expected_assets(False))
        self.assertEqual(ship.expected_assets(True) - ship.expected_assets(False), {ship.WINDOWS_ASSET})
        self.assertIn("remote-codex-linux-x64-gnu", ship.expected_assets(False))
        self.assertEqual(ship.ASSETS, ship.expected_assets(False))

    def test_skipping_windows_needs_the_first_tolerant_release_to_have_the_tolerant_updater(self):
        tag = f"v{ship.FIRST_WINDOWS_OPTIONAL}"
        shown = {}
        def run(*command, check=True, cwd=None):
            if command[:2] == ("git", "show"):
                shown["command"] = command
            return SimpleNamespace(stdout=shown["source"] if command[1] == "show" else "", returncode=0)
        with mock.patch.object(ship, "run", run):
            shown["source"] = f'FIRST_WINDOWS_OPTIONAL = "{ship.FIRST_WINDOWS_OPTIONAL}"\n'
            ship.require_tolerant_updater()
            self.assertEqual(shown["command"], ("git", "show", f"{tag}:scripts/ship.py"))
            # Another release took that version first.
            shown["source"] = "ASSETS = {}\n"
            with self.assertRaisesRegex(ship.Stop, "FIRST_WINDOWS_OPTIONAL"):
                ship.require_tolerant_updater()


class CheckTests(unittest.TestCase):
    def test_failed_checks_are_named_and_running_ones_are_not(self):
        rollup = [dict(name="Web unit tests (1/2)", conclusion="FAILURE"), dict(name="Rust check", conclusion="SUCCESS"),
                  dict(name="Web typecheck", conclusion="", status="IN_PROGRESS"), dict(name="Skipped", conclusion="SKIPPED"),
                  dict(context="legacy/status", state="ERROR")]
        self.assertEqual(ship.failed_checks(rollup), ["Web unit tests (1/2)", "legacy/status"])
        self.assertEqual(ship.failed_checks(None), [])


class ReleasedUiTests(unittest.TestCase):
    """The release must build the shared UI pinned by the commit it releases."""

    def test_reads_the_pin_of_the_merged_commit_and_checks_it_is_published(self):
        pin = "2661a2d3883bc7ab379ccbf6a23e9047cfb77371"
        calls = []

        def git(*args):
            calls.append(args)
            return pin + "\n" if args[0] == "show" else ""

        with mock.patch.object(ship, "git", git), \
                mock.patch.object(ship, "gh_json", return_value={"status": "ahead"}) as compare:
            self.assertEqual(ship.released_ui("c4c27fb0"), pin)
        self.assertIn(("show", "c4c27fb0:thread-ui.sha"), calls)
        self.assertIn(pin, compare.call_args.args[1])

    def test_refuses_a_pin_that_is_not_on_the_shared_ui_main(self):
        with mock.patch.object(ship, "git", lambda *a: "a" * 40), \
                mock.patch.object(ship, "gh_json", return_value={"status": "diverged"}):
            with self.assertRaises(ship.Stop):
                ship.released_ui("c4c27fb0")


if __name__ == "__main__":
    unittest.main()
