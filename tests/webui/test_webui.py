"""Public WebUI seams: token generation, Make build/help, and API fixtures.

No browser internals are mocked. These checks protect the build artifact and the
wire shapes consumed by the CSR client; Rust unit tests cover their decoders.
"""
from __future__ import annotations

import importlib.util
import json
from pathlib import Path
import re
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
TOKENS = ROOT / "webui/design-tokens.json"
GENERATOR = ROOT / "webui/build_tokens.py"
CSS = ROOT / "webui/design-tokens.css"
INDEX = ROOT / "webui/index.html"

import report  # noqa: E402  (sibling module in tests/webui)


def load_generator():
    spec = importlib.util.spec_from_file_location("webui_tokens", GENERATOR)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class TokenContractTest(unittest.TestCase):
    def test_generated_css_is_deterministic_and_tracks_json(self):
        module = load_generator()
        first = module.generate(TOKENS.read_text())
        self.assertEqual(first, module.generate(TOKENS.read_text()))
        self.assertIn("light-dark(#F5F7FA, #141619)", first)
        self.assertIn("--semantic-color-surface-card: light-dark(#FFFFFF, #1D2024)", first)
        self.assertEqual(CSS.read_text(), first)

    def test_token_constraints(self):
        module = load_generator()
        document = json.loads(TOKENS.read_text())
        module.validate(document)
        self.assertEqual(document["loimi"]["constraints"]["typography"]["allowedFontSizesPx"],
                         [24, 15, 13, 12, 22])

    def test_component_css_uses_only_token_colors_and_allowed_font_sizes(self):
        css = (ROOT / "webui/style.css").read_text()
        self.assertNotRegex(css, r"#[0-9a-fA-F]{3,8}\b")
        sizes = {int(value) for value in re.findall(r"font-size:\s*(\d+)px", css)}
        self.assertLessEqual(sizes, {24, 15, 13, 12, 22})
        self.assertIn("prefers-reduced-motion", css)
        self.assertIn("@media (max-width: 1023px)", css)
        self.assertIn(".svg-focus", css)


class PublicBuildTest(unittest.TestCase):
    def test_help_lists_build_test_and_browser_checks(self):
        result = subprocess.run(["make", "webui-help"], cwd=ROOT, text=True,
                                capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        for target in ("webui-build", "webui-test", "webui-fmt", "webui-clippy",
                       "webui-browser-test"):
            self.assertIn(target, result.stdout)

    def test_clippy_gate_covers_the_host_workspace_and_the_wasm_target(self):
        """The host and wasm builds compile disjoint code; one gate must run both."""
        recipe = subprocess.run(["make", "-n", "webui-clippy"], cwd=ROOT, text=True,
                                capture_output=True, check=False)
        self.assertEqual(recipe.returncode, 0, recipe.stderr)
        self.assertIn("clippy --locked --workspace --all-targets -- -D warnings", recipe.stdout)
        self.assertIn("clippy --locked -p loimi-webui --target wasm32-unknown-unknown -- -D warnings",
                      recipe.stdout)

    def test_fmt_gate_checks_the_whole_workspace(self):
        recipe = subprocess.run(["make", "-n", "webui-fmt"], cwd=ROOT, text=True,
                                capture_output=True, check=False)
        self.assertEqual(recipe.returncode, 0, recipe.stderr)
        self.assertIn("fmt --all -- --check", recipe.stdout)

    def test_webui_verify_runs_fmt_clippy_and_both_test_layers(self):
        recipe = subprocess.run(["make", "-n", "webui-verify"], cwd=ROOT, text=True,
                                capture_output=True, check=False)
        self.assertEqual(recipe.returncode, 0, recipe.stderr)
        self.assertIn("fmt --all -- --check", recipe.stdout)
        self.assertIn("clippy --locked -p loimi-webui --target wasm32-unknown-unknown", recipe.stdout)
        self.assertIn("unittest discover -s tests/webui", recipe.stdout)
        self.assertIn("tests/webui/browser_test.py", recipe.stdout)

    def test_make_build_invokes_trunk_and_tokens(self):
        result = subprocess.run(["make", "-n", "webui-build"], cwd=ROOT, text=True,
                                capture_output=True, check=False)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("build_tokens.py", result.stdout)
        self.assertIn("trunk build", result.stdout)
        self.assertIn("wasm32-unknown-unknown", result.stdout)

    def test_cargo_workspace_contains_csr_crate(self):
        manifest = json.loads(subprocess.check_output(
            ["/usr/bin/cargo", "metadata", "--offline", "--no-deps", "--format-version", "1"],
            cwd=ROOT, text=True))
        names = {package["name"] for package in manifest["packages"]}
        self.assertIn("loimi-webui", names)


class SingleMainTest(unittest.TestCase):
    def test_index_html_does_not_ship_a_second_static_main(self):
        # The CSR app mounts its own <main id="main">; a static one in the shell
        # would leave two main landmarks and an empty one before hydration.
        html = INDEX.read_text()
        self.assertNotIn("<main", html)
        self.assertIn("<body", html)


class StorageSlotTest(unittest.TestCase):
    """The probe slot's length is load-bearing, so fixture and source must agree.

    `sessionStorage` charges an entry its name and its value. The health probe asks
    "can you take a value this long?" by writing to its own slot, and the page reads
    the answer as an answer about the lock. That inference holds only while the two
    slot names are the same length; a shorter probe name is cheaper than the write
    it stands for, so a store with exactly that much room left answers Ready and
    then refuses the lock an unaccounted submit needs. The browser fixture models a
    store that charges names, so these constants decide whether the gate can see the
    difference at all — hence one test that pins both sides to each other.
    """

    SOURCE = ROOT / "webui/src/write.rs"
    # Mirrors browser_test.py, which cannot import this module's Rust constants.
    FIXTURE_PROBE_SLOT = "loimi.storage-canary"
    FIXTURE_LOCK_SLOT = "loimi.unresolved_key"

    def source_constant(self, name):
        match = re.search(rf'pub const {name}: &str = "([^"]+)";', self.SOURCE.read_text())
        self.assertIsNotNone(match, f"{name} must be a plain string constant in webui/src/write.rs")
        return match.group(1)

    def test_probe_and_lock_slots_cost_the_same(self):
        probe = self.source_constant("STORAGE_PROBE_SLOT")
        lock = self.source_constant("UNRESOLVED_KEY_SLOT")
        self.assertEqual(len(probe), len(lock), "a cheaper probe slot measures the wrong store")
        self.assertEqual(len(probe), 20)
        self.assertNotEqual(probe, lock, "the probe must not write, or clean up, the lock's slot")
        self.assertEqual(lock, "loimi.unresolved_key", "the stored lock's name is a restore contract")

    def test_browser_fixture_binds_the_same_slots(self):
        # A fixture that named a different slot would model a store the page never
        # uses, and its `partial` mode would pass whether or not the page is right.
        self.assertEqual(self.FIXTURE_PROBE_SLOT, self.source_constant("STORAGE_PROBE_SLOT"))
        self.assertEqual(self.FIXTURE_LOCK_SLOT, self.source_constant("UNRESOLVED_KEY_SLOT"))


class LanSurfaceTest(unittest.TestCase):
    """The LAN view may only call the verbs `crates/loimi/src/lan_api.rs` publishes.

    `lan_api` is deliberately asymmetric: `GET` status/config/leases and `POST`
    start/stop, and **no write verb for configuration** — `[lan]` is file-owned,
    and a `PUT` here would create a second, unvalidated configuration owner. A view
    that invented one would pass a browser test against a permissive fixture, so
    the request set is pinned at the source instead.
    """

    SOURCE = ROOT / "webui/src/lan.rs"

    def requests(self):
        return re.findall(r'Request::(get|post|put|patch|delete)\("([^"]+)"', self.SOURCE.read_text())

    def test_the_view_uses_only_the_published_lan_endpoints(self):
        requests = self.requests()
        self.assertTrue(requests, "lan.rs must reach the LAN surface")
        published = {
            ("get", "/api/v1/lan/status"),
            ("get", "/api/v1/lan/config"),
            ("get", "/api/v1/lan/leases"),
            ("post", "/api/v1/lan/start"),
            ("post", "/api/v1/lan/stop"),
        }
        self.assertEqual(set(requests), published)
        # Nothing but the two lifecycle verbs may be a write.
        self.assertEqual({verb for verb, _ in requests if verb != "get"}, {"post"})
        for verb, path in requests:
            if verb == "post":
                self.assertIn(path, ("/api/v1/lan/start", "/api/v1/lan/stop"),
                              "the only LAN writes are the two lifecycle verbs")

    def test_the_lifecycle_post_carries_no_body_so_no_field_can_be_ignored(self):
        # `lan_api::empty_body` refuses any field on these endpoints. A client that
        # sent `{"force":true}` would be refused, so the request must carry nothing.
        source = self.SOURCE.read_text()
        start = source.index('pub async fn start(')
        stop = source.index('pub async fn stop(')
        for method in (start, stop):
            body = source[method:method + 600]
            self.assertNotIn(".json(", body, "a lifecycle verb must not send a body")

    def test_a_recovery_slice_is_never_offered_a_retry_entry(self):
        # The design requirement lives in the pure policy, so it is checked there
        # too: a browser test can pass a fixture that never enters 需恢复.
        lan = self.SOURCE.read_text()
        self.assertIn('LAN_RECOVERY => LanPolicy', lan)
        self.assertIn("重试不是修复路径", lan)

    def test_the_below_1024_band_derives_its_command_from_the_policy(self):
        """The band may not hardcode a verb; it must read the same policy the buttons do.

        The `start` this band used to print is the "retry and it will work" path the
        design forbids in 需恢复, and a no-op `stop` for 已停用. Both are decisions
        `policy()` already makes, so the CLI alternative is a projection of it.
        """
        lan = self.SOURCE.read_text()
        self.assertIn("pub fn cli_alternative(policy: &LanPolicy) -> &'static str", lan)
        # One branch per lifecycle outcome, and the two no-lifecycle cases read only.
        self.assertIn("LAN_CLI_STATUS", lan)
        self.assertIn("LAN_CLI_STOP", lan)
        self.assertIn("LAN_CLI_START", lan)
        view = (ROOT / "webui/src/lan_ui.rs").read_text()
        self.assertIn("cli_alternative(", view, "the band must call the derived alternative")
        self.assertNotIn("loimi lan start --config loimi.toml", view,
                         "the band's command belongs in lan.rs, not hardcoded in the view")

    def test_the_band_names_the_verb_the_cli_actually_publishes(self):
        # A local alternative is only honest if `loimi lan <verb>` exists; the
        # commands are pinned against the CLI's own subcommand list.
        cli = (ROOT / "crates/loimi/src/cli.rs").read_text()
        published = set(re.findall(r"(?m)^    (Start|Stop|Status),$", cli))
        self.assertEqual(published, {"Start", "Stop", "Status"}, cli[:400])
        lan = self.SOURCE.read_text()
        for command in re.findall(r"pub const LAN_CLI_[A-Z]+: &str = \"loimi lan (\w+)", lan):
            self.assertIn(command.capitalize(), published, command)

    def test_a_refused_control_labels_itself_and_names_both_causes(self):
        """Label and reason are two channels carrying one verdict.

        A disabled button whose label still reads "停止 LAN" is announced as an
        offered action; and under `<1024` the reason must state the width rule
        *and* the gateway's own refusal rather than letting one hide the other.
        """
        lan = self.SOURCE.read_text()
        self.assertIn("pub fn control_label(", lan)
        self.assertIn("（不可用）", lan)
        self.assertIn("pub fn control_reason(", lan)
        self.assertIn("BELOW_BAND_REFUSED", lan)
        self.assertIn("UNNAMED_REFUSAL", lan)

    def test_the_band_copy_is_decided_by_whether_an_answer_is_still_owed(self):
        """m-A: the `<1024` band may only claim what that render actually withholds.

        With no lock the band sits beside two disabled lifecycle buttons, so "this
        view offers no lifecycle operation" is true — but "no usable button is
        rendered" was not (see `test_the_unlocked_band_never_denies_the_refresh`,
        m-C). Under the unknown-outcome lock the card renders one *usable* control —
        the status read, the only exit from an unanswered call — so borrowing the
        unlocked headline would contradict the one thing the operator must press.
        The two states therefore get two sentences, chosen by one pure rule rather
        than by which copy happened to be pasted in.
        """
        lan = self.SOURCE.read_text()
        view = (ROOT / "webui/src/lan_ui.rs").read_text()
        # One rule, in the pure module, with both sentences named.
        self.assertIn("pub fn band_headline(locked: bool) -> &'static str", lan)
        self.assertIn("pub fn band_detail(locked: bool) -> &'static str", lan)
        self.assertIn("BELOW_BAND_HEADLINE", lan)
        self.assertIn("BELOW_BAND_HEADLINE_LOCKED", lan)
        self.assertIn("BELOW_BAND_DETAIL", lan)
        self.assertIn("BELOW_BAND_DETAIL_LOCKED", lan)
        # The view reads the rule; it does not spell either sentence itself. A
        # literal in the view is how the band drifted from the lock in the first
        # place: the copy was correct for the unlocked page only.
        self.assertIn("band_headline(", view)
        self.assertIn("band_detail(", view)
        self.assertNotIn("不提供生命周期操作", view, view)
        self.assertNotIn("不渲染可用按钮", view, view)
        # And the band decides from the same lock signal its neighbours read, not
        # from a second notion of "locked" that could disagree with the card.
        self.assertIn("let answer_owed = locked();", view)
        self.assertIn("band_headline(answer_owed)", view)
        self.assertIn("band_detail(answer_owed)", view)
        # A band that hard-coded either branch would pass the browser check for one
        # state and fail it for the other, so the signal is read once, by name.
        band = view.split('<div class="notice warn" role="status" id="lan-readonly-below-1024"', 1)
        self.assertEqual(len(band), 2, "the band still renders")
        self.assertNotIn("locked_policy", band[1].split("<code", 1)[0],
                         "the band's copy is not a policy projection")

    def test_the_unlocked_band_never_denies_the_refresh_it_renders_beside(self):
        """m-C: the unlocked `<1024` detail may not claim that no button is usable.

        The narrowed <1024 view still renders the toolbar's `重新查询` and leaves it
        enabled: it is a *read*, and the same read the band's own CLI alternative
        substitutes for. A detail that said "此宽度下不渲染可用按钮" therefore
        contradicted the control next to it, and made the band's substitute look
        like the only path. The true claim is about the lifecycle verbs only, and
        both the pure copy and the browser gate are pinned to that narrower fact.
        """
        lan = self.SOURCE.read_text()
        view = (ROOT / "webui/src/lan_ui.rs").read_text()
        detail = re.search(
            r"pub const BELOW_BAND_DETAIL: &str = \"([^\"]+)\"", lan)
        self.assertIsNotNone(detail, "the unlocked detail is a named constant")
        detail = detail.group(1)
        self.assertIn("不渲染生命周期按钮", detail)
        # The two phrases that made the false claim, in every form they appeared.
        for denied in ("不渲染可用按钮", "没有任何可用控件", "不渲染任何控件"):
            self.assertNotIn(denied, detail)
        # It names the control the width keeps, so the operator can find it.
        self.assertIn("刷新 status", detail)
        # And the refresh really is rendered and enabled at that width: the copy is
        # a claim about the view, so the view's own button is the ground truth.
        self.assertIn('id="lan-refresh"', view)
        refresh = view.split('id="lan-refresh"', 1)[1].split(">", 1)[0]
        self.assertNotIn("disabled", refresh,
                         "the toolbar refresh carries no disable condition")
        # The band renders inside the same unlocked branch as that toolbar button,
        # so "beside it" is a fact about one render, not two different pages.
        self.assertIn("let answer_owed = locked();", view)

    def test_the_enabled_control_set_is_derived_from_the_page_not_the_copy(self):
        """The browser gate measures pressability; it does not restate the premise.

        A gate that re-typed the band's own claim would agree with a wrong band.
        `enabled_control_ids` reads `disabled`, an inherited disabled fieldset and
        `aria-disabled` from the live DOM, so the assertion "the only enabled
        control is `lan-refresh`" fails on any control the page starts offering,
        including one no copy mentions.
        """
        browser = (ROOT / "tests/webui/browser_test.py").read_text()
        self.assertIn("def enabled_control_ids(", browser)
        for measured in ("e.disabled === true", "aria-disabled", "fieldset[disabled]"):
            self.assertIn(measured, browser)
        # The <1024 unlock step asserts the set is a subset of the one read-only
        # control — not equality to a list the copy supplied.
        self.assertIn('set(enabled_control_ids("main")) <= {"lan-refresh"}', browser)
        # And it proves the refresh is enabled, so the copy's "still usable" clause
        # is checked against the page rather than trusted.
        self.assertIn('driver.find_element(By.ID, "lan-refresh").is_enabled()', browser)


    def test_every_lifecycle_word_sighting_carries_its_own_id(self):
        # The lifecycle card and the NAT card both render a word; a shared id makes
        # `getElementById` (and every IDREF that resolves to either) ambiguous.
        view = (ROOT / "webui/src/lan_ui.rs").read_text()
        ids = re.findall(r'pub\(crate\) const (LAN_\w*STATE_ID): &str = "([^"]+)"', view)
        self.assertEqual(
            ids, [("LAN_STATE_ID", "lan-state"), ("LAN_NAT_STATE_ID", "lan-nat-state")])
        self.assertEqual(len({value for _, value in ids}), len(ids), "two sightings, one id")
        self.assertIn("id=LAN_STATE_ID", view)
        self.assertIn("id=LAN_NAT_STATE_ID", view)
        self.assertNotIn('id="lan-state"', view, "the word's id is a prop, not a constant")

    def test_the_restored_count_is_presented_and_named(self):
        # A required wire field the page never shows is a field the operator cannot
        # audit; `restored` is the only number that says a restart kept leases.
        view = (ROOT / "webui/src/lan_ui.rs").read_text()
        self.assertIn("restored（最近一次启动从租约账本恢复的租约数）", view)
        self.assertIn("value.restored.to_string()", view)


def struct_fields(source: str, name: str) -> list[str]:
    """The declared field names of one Rust struct, in declaration order.

    A regex over the `pub struct <name> { … }` body, so the field set can be
    compared with the gateway's without compiling anything.
    """
    body = source.split(f"pub struct {name} {{", 1)[1].split("}", 1)[0]
    return [line.strip()[len("pub "):].split(":", 1)[0].strip()
            for line in body.splitlines() if line.strip().startswith("pub ")]


class NatBackendDimensionTest(unittest.TestCase):
    """Two capabilities, two facts: forwarding and address rewriting.

    The default build's backend is `none`, which forwards and rewrites nothing.
    Its `table`/`chain` are empty and `nft_available` is false **by design**, so a
    view that branched on those strings would report a capability gap where a
    supported "forward without NAT" profile runs, or a lost rule where nothing was
    ever created. The gateway therefore reports `backend` and
    `available_backends`, and the page must branch on the backend word.

    Every check here is pinned against the sources on both sides: the core's own
    field sets, the client's decoders, the branch rule, and the browser fixture.
    """

    CLIENT = ROOT / "webui/src/lan.rs"
    VIEW = ROOT / "webui/src/lan_ui.rs"
    BACKEND = ROOT / "crates/loimi-core/src/lan/backend.rs"
    PLAN = ROOT / "crates/loimi-core/src/lan/plan.rs"
    FIXTURE = ROOT / "tests/webui/browser_test.py"

    def test_the_client_decoder_carries_the_backend_dimension_the_gateway_emits(self):
        core = struct_fields(self.BACKEND.read_text(), "NatStatus")
        for field in ("backend", "available_backends"):
            self.assertIn(field, core, "the gateway reports the backend dimension")
        client = struct_fields(self.CLIENT.read_text(), "NatStatus")
        self.assertEqual(sorted(client), sorted(core),
                         "the view's NatStatus must be exactly the gateway's field set")
        for field in ("backend", "available_backends"):
            self.assertIn(f"pub {field}:", self.CLIENT.read_text())

    def test_a_status_without_the_backend_dimension_fails_to_decode(self):
        # Neither field may be `#[serde(default)]`: a defaulted backend would let the
        # page guess one from an empty table, which is the reading this dimension
        # exists to forbid. The unit tests in `webui/src/lan.rs` prove the decode
        # failure; this pins that the client declares no default for them.
        source = self.CLIENT.read_text()
        body = source.split("pub struct NatStatus {", 1)[1].split("}", 1)[0]
        self.assertNotIn("default", body, "no NAT field may be defaulted")
        self.assertNotIn("Option<Vec<String>>", body)
        self.assertIn("pub backend: String,", body)
        self.assertIn("pub available_backends: Vec<String>,", body)

    def test_the_plan_view_carries_the_configured_backend_as_its_own_field(self):
        core = struct_fields(self.PLAN.read_text(), "LanPlanView")
        self.assertIn("nat_backend", core)
        client = struct_fields(self.CLIENT.read_text(), "LanPlanView")
        self.assertEqual(client, core, "the plan projection is the gateway's, field for field")

    def test_the_branch_reads_the_backend_word_and_never_an_empty_string(self):
        lan = self.CLIENT.read_text()
        self.assertIn("pub enum NatBackend {", lan)
        for variant in ("NoneForwardOnly", "NoneMasqueradeRefused", "Netfilter", "Foreign"):
            self.assertIn(variant, lan, f"the branch {variant} is missing")
        branch = lan.split("pub fn nat_backend(", 1)[1].split("\n}\n", 1)[0]
        # The decision is on `backend`, not on `table`/`chain`/`nft_available`.
        self.assertIn("nat.backend.as_str()", branch)
        for nft_word in ("nat.table", "nat.chain", "nat.nft_available"):
            self.assertNotIn(nft_word, branch,
                             f"{nft_word} is a netfilter word, not the branch key")
        # `none` splits on the plan's masquerade declaration; absent is not "off".
        self.assertIn("Some(true) => NatBackend::NoneMasqueradeRefused", branch)
        self.assertIn("_ => NatBackend::NoneForwardOnly", branch)
        # An unknown word is its own branch, so no capability is invented for it.
        self.assertIn("_ => NatBackend::Foreign", branch)

    def test_the_none_branch_states_design_rather_than_a_capability_gap(self):
        lan = self.CLIENT.read_text()
        # The forward-only note says both halves: what the backend does, and what the
        # empty words do *not* mean.
        note = lan.split("pub const NAT_NONE_FORWARD_ONLY_NOTE: &str = \"", 1)[1].split('";', 1)[0]
        self.assertIn("只转发", note)
        self.assertIn("不是「不支持 NAT」", note)
        self.assertIn("规则丢了", note)
        # The masquerade-refused note is a different fact (a configuration
        # verdict), so it may not reuse the forward-only copy.
        refused = lan.split("pub const NAT_NONE_MASQUERADE_NOTE: &str = \"", 1)[1].split('";', 1)[0]
        self.assertNotEqual(note, refused)
        self.assertIn("nat_unavailable", refused)
        self.assertIn("lan.masquerade", refused)
        # The escape hatch is named as an escape hatch, never as the default.
        hatch = lan.split("pub const NAT_NETFILTER_NOTE: &str = \"", 1)[1].split('";', 1)[0]
        self.assertIn("逃生舱", hatch)
        self.assertIn("不是生产默认", hatch)
        # An unknown backend word gets no gloss at all.
        self.assertIn("NatBackend::Foreign => None", lan.split("pub fn nat_backend_note(", 1)[1])

    def test_the_card_title_names_forwarding_as_well_as_nat(self):
        lan = self.CLIENT.read_text()
        title = lan.split('pub const NAT_CARD_TITLE: &str = "', 1)[1].split('";', 1)[0]
        self.assertEqual(title, "NAT 与转发")
        view = self.VIEW.read_text()
        self.assertIn("{NAT_CARD_TITLE}", view, "the title is the pure constant, not a literal")
        self.assertNotIn('"NAT 与转发（nftables 所有权）"', view,
                         "the old netfilter-only title would mislabel a none profile")

    def test_the_card_branches_on_the_backend_and_renders_the_build_list(self):
        view = self.VIEW.read_text()
        card = view.split("fn Nat(", 1)[1].split("#[component]", 1)[0]
        self.assertIn("nat_backend(&nat, masquerade)", card)
        self.assertIn("available_backends_text(&nat.available_backends)", card)
        self.assertIn("nat_backend_note(branch)", card)
        # Each branch decides which nftables words exist at all: a `none` card may
        # not print `table`/`chain`/`nft_available` rows, and a foreign backend may
        # not print a table row either.
        self.assertIn("NatBackend::Netfilter =>", card)
        self.assertIn("lan-nat-nft-not-applicable", card)
        self.assertIn("lan-nat-nft-unknown", card)
        netfilter_branch = card.split("NatBackend::Netfilter =>", 1)[1].split(".into_view()", 1)[0]
        self.assertIn("nat.table.clone()", netfilter_branch)
        self.assertIn("nat.nft_available.to_string()", netfilter_branch)
        none_branch = card.split("NatBackend::NoneForwardOnly", 1)[1].split("NatBackend::Netfilter", 1)[0]
        self.assertNotIn("nat.table.clone()", none_branch,
                         "a none card must not print an empty table as evidence")
        self.assertNotIn("nat.nft_available", none_branch)
        # And the card is handed the plan's masquerade declaration separately, so an
        # absent plan cannot be read as `false`.
        self.assertIn("masquerade=value.plan.clone().map(|plan| plan.masquerade)", view)

    def test_plan_rows_name_the_backend_and_scope_masquerade_to_it(self):
        lan = self.CLIENT.read_text()
        rows = lan.split("pub fn plan_rows(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn('("nat_backend（配置的后端）", nat_backend_row(plan))', rows)
        self.assertIn("由 nat_backend 决定", rows,
                      "the masquerade row must say the rewriting is the backend's decision")
        self.assertIn("masquerade（是否要求地址改写）", rows)
        # The old copy claimed a table from a declaration; that is the config/observation
        # conflation the projection exists to avoid.
        self.assertNotIn("出网转发需本网关持有 ip loimi 表", rows)

    def test_the_browser_fixture_serves_both_profiles_from_the_same_builder(self):
        fixture = self.FIXTURE.read_text()
        # The build facts are the two documented lists, named once.
        self.assertIn('DEFAULT_BACKENDS = ["none"]', fixture)
        self.assertIn('ESCAPE_BACKENDS = ["none", "netfilter"]', fixture)
        # The nftables words are derived from the served backend, so a fixture can
        # never hand a `none` status a netfilter table a page could print blindly.
        status = fixture.split("def lan_status(", 1)[1].split("\ndef ", 1)[0]
        self.assertIn("netfilter = nat_backend == \"netfilter\"", status)
        self.assertIn('"table": "loimi" if netfilter else ""', status)
        self.assertIn('"chain": "lan_postrouting" if netfilter else ""', status)
        self.assertIn('"nft_available": netfilter', status)
        self.assertIn('"backend": nat_backend', status)
        self.assertIn('"available_backends": list(available_backends)', status)
        # Both profiles are reachable from the fixture's own switches.
        self.assertIn("def use_backend_profile(", fixture)
        self.assertIn('Api.use_backend_profile("none")', fixture)
        self.assertIn('Api.use_backend_profile("none", masquerade=True)', fixture)
        # The plan and the build list are separate parameters, not one knob.
        plan = fixture.split("def lan_plan(", 1)[1].split("\ndef ", 1)[0]
        self.assertIn('"masquerade": masquerade', plan)
        self.assertIn('"nat_backend": nat_backend', plan)
        # The record path is served as configuration and is *not* the lease book.
        self.assertIn('"forwarding_state_path": FORWARDING_STATE_PATH', plan)
        # The served record name is the shape the gateway derives: both the nsfs
        # inode *and* the incarnation cookie are in the file name, because the inode
        # alone is reused inside one boot. A fixture serving the pre-B7 spelling
        # would let a page print it and still pass.
        self.assertIn('NETNS_INODE = "', fixture)
        self.assertIn('NETNS_COOKIE = "', fixture)
        self.assertIn(
            'FORWARDING_STATE_PATH = f"/run/loimi/forwarding-{NETNS_INODE}-{NETNS_COOKIE}.toml"',
            fixture)
        self.assertIn(
            'f"/run/loimi/source-validation-{NETNS_INODE}-{NETNS_COOKIE}.toml")', fixture)
        self.assertIn('FORWARDING_OWNER = "', fixture)
        # The owner is derived from the reason when the scenario does not say
        # otherwise, so a record fault is served with no owner and a healthy slice
        # with one — the pairing the card is checked against.
        self.assertIn('if forwarding_owner == "auto":', status)
        self.assertIn('None if nat_reason.startswith("forwarding_") else FORWARDING_OWNER',
                      status)
        self.assertIn('"forwarding_owner": forwarding_owner', status)

    def test_the_browser_gate_checks_the_backend_dimension_on_both_profiles(self):
        fixture = self.FIXTURE.read_text()
        readings = ("def lan_nat_backend(", "def lan_nat_available_backends(")
        for reading in readings:
            self.assertIn(reading, fixture)
        # One named check per fact, on each profile. A renamed or dropped check
        # fails here instead of shrinking the gate silently.
        checks = (
            "the NAT card is titled for forwarding as well as rewriting",
            "the NAT card names the backend that produced this observation",
            "the NAT card names every backend this build contains",
            "the netfilter branch keeps the nftables words as readback evidence",
            "the netfilter branch says it is the escape hatch and not the default",
            "the default build serves exactly one compiled backend",
            "a none slice never prints the netfilter words as its own evidence",
            "a none slice states that its empty nftables words are design, not a gap",
            "a none slice is not read as 'NAT unsupported' or as a lost rule",
            "a none slice still shows the forwarding switch it does own",
            "a none slice with masquerade names the configuration refusal by kind",
            "a none+masquerade card still claims no nftables ownership",
            "the plan projection names the configured backend as configuration",
            "the masquerade row states that the rewriting is the backend's decision",
            "the netfilter profile's card is the one that carries nftables readback",
            # The NAT card's own reason gloss, including its two honest fallbacks.
            "an unglossed NAT reason kind is named as unglossed, not silently bare",
            "the netfilter card names its unglossed reason as unglossed",
            # The forwarding record: a third fact beside the sysctl and `owned`.
            "the NAT card shows the owner the forwarding record names",
            "the owner row is not the instance's own ownership claim",
            "the plan projection names the namespace's forwarding record",
            "the plan does not present the lease book as the forwarding record",
            "a none slice still shows the record's owner beside owned=false",
            "the none profile's plan names the namespace record too",
            "an absent owner is stated, never rendered as an empty cell",
            "a non-record reason does not borrow the record note",
        )
        for name in checks:
            self.assertIn(f'check("{name}"', fixture, f"missing browser check: {name}")
        # The per-kind forwarding checks are named by parameter, so they are pinned
        # as the template plus the four reasons the default backend emits; a dropped
        # loop entry would otherwise shrink the gate without renaming any check.
        self.assertIn('check(f"the none card explains the forwarding reason it was handed '
                      '({kind})"', fixture)
        for kind in ("nat_forwarding_owned", "nat_forwarding_drift",
                     "nat_forwarding_enabled_elsewhere", "nat_forwarding_disabled"):
            self.assertIn(f'("{kind}", ', fixture,
                          f"the forwarding reason loop no longer covers {kind}")
        # The record's own faults are walked the same way, and each entry names the
        # absence and the note it expects, so a dropped loop entry fails here.
        for kind in ("forwarding_foreign", "forwarding_legacy_baseline",
                     "forwarding_state_unreadable"):
            self.assertIn(f'("{kind}", ', fixture,
                          f"the record-fault loop no longer covers {kind}")
        self.assertIn('check(f"a record fault leaves no owner and says which absence '
                      'it is ({kind})"', fixture)
        self.assertIn('check(f"the record fault is glossed on the card, not left bare '
                      '({kind})"', fixture)
        # And the two readings the record checks are built on really exist.
        self.assertIn("def lan_forwarding_owner(", fixture)
        self.assertIn("def lan_forwarding_note(", fixture)
        self.assertIn("lan_forwarding_owner() ==", fixture)
        self.assertIn("lan_forwarding_note()", fixture)
        # The profile switch really runs mid-flow, so the checks above are reached.
        self.assertIn("Api.use_backend_profile(", fixture.split("def main(", 1)[1])
        # And the two readings are actually asserted, not just defined.
        self.assertIn("lan_nat_backend() ==", fixture)
        self.assertIn("lan_nat_available_backends() ==", fixture)


class ForwardingRecordShapeTest(unittest.TestCase):
    """The forwarding record is the *third* fact, and it is required on both sides.

    `net.ipv4.ip_forward` is one sysctl for the whole network namespace, so
    `forwarding == "1"` says nothing about *who* set it. Core keeps one ownership
    record per namespace (`lan.forwarding_state_path`) and reports the owner it
    names as `NatStatus.forwarding_owner`; the plan projects the record's path as
    `LanPlanView.forwarding_state_path`. Both are new wire fields, and both are
    checked here against the gateway's own declarations so the client, the view
    and the fixture cannot drift.

    `forwarding_owner` is `Option` on the Rust side but **not optional on the
    wire**: an absent key is a shape this client refuses, while `null` is the
    gateway saying "this observation produced no owner". A `#[serde(default)]`
    would collapse the two, which is the reading this class exists to forbid.
    """

    CLIENT = ROOT / "webui/src/lan.rs"
    VIEW = ROOT / "webui/src/lan_ui.rs"
    BACKEND = ROOT / "crates/loimi-core/src/lan/backend.rs"
    PLAN = ROOT / "crates/loimi-core/src/lan/plan.rs"
    FORWARDING = ROOT / "crates/loimi-core/src/lan/forwarding.rs"
    NETNS = ROOT / "crates/loimi-core/src/lan/netns.rs"
    FIXTURE = ROOT / "tests/webui/browser_test.py"

    def test_the_client_carries_both_new_fields_and_core_declares_them(self):
        # Core is the authority: the field names come from the gateway's structs.
        self.assertIn("pub forwarding_owner: Option<String>", self.BACKEND.read_text())
        self.assertIn("pub forwarding_state_path: String", self.PLAN.read_text())
        # The client is the same field set, verified by the shared struct helper.
        client = struct_fields(self.CLIENT.read_text(), "NatStatus")
        core = struct_fields(self.BACKEND.read_text(), "NatStatus")
        self.assertEqual(sorted(client), sorted(core),
                         "the view's NatStatus must be exactly the gateway's field set")
        plan_client = struct_fields(self.CLIENT.read_text(), "LanPlanView")
        plan_core = struct_fields(self.PLAN.read_text(), "LanPlanView")
        self.assertEqual(plan_client, plan_core,
                         "the plan projection is the gateway's, field for field")

    def test_the_owner_key_is_required_even_though_its_value_may_be_null(self):
        # Plain `Option<T>` maps a *missing* key to `None`, which would make a
        # gateway that cannot read the record indistinguishable from one with no
        # record. Routing the field through `Option::<T>::deserialize` is what
        # makes the key required while `null` still decodes.
        source = self.CLIENT.read_text()
        body = source.split("pub struct NatStatus {", 1)[1].split("}", 1)[0]
        self.assertIn('#[serde(deserialize_with = "required_option")]', body,
                      "the owner key must be required, not defaulted")
        owner_line = next(line for line in body.splitlines() if "forwarding_owner" in line)
        self.assertIn("Option<String>", owner_line,
                      "the *value* is optional: null is the gateway's own absence")
        self.assertNotIn("default", owner_line,
                         "no default: an absent key is a shape this client refuses")
        # The helper really is `Option::<T>::deserialize`, which is what makes an
        # absent key a `missing field` error.
        helper = source.split("fn required_option", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("Option::<T>::deserialize", helper)
        for other in ("forwarding_state_path",):
            self.assertNotIn(other, body,
                             f"{other} is the plan's field, not the NAT observation's")
        # The plan's path is a plain required string: a projection without it is an
        # unknown shape, so it carries no default either.
        plan_body = source.split("pub struct LanPlanView {", 1)[1].split("}", 1)[0]
        self.assertIn("pub forwarding_state_path: String,", plan_body)
        # Doc comments may say "default" about a *value* (the `none` backend is the
        # documented default); what may not appear is a serde default on a field.
        for line in plan_body.splitlines():
            if line.strip().startswith("pub "):
                self.assertNotIn("default", line, f"no plan field may be defaulted: {line}")

    def test_the_owner_is_presented_as_the_record_s_owner_not_the_instance_s_claim(self):
        lan = self.CLIENT.read_text()
        self.assertIn("pub fn forwarding_owner_text(", lan)
        # Three answers, and the two `None` shapes stay apart: "no record names an
        # owner" is the clean absent case, while a `forwarding_*` reason is a read
        # that produced no owner. The helper takes the reason for exactly that.
        helper = lan.split("pub fn forwarding_owner_text(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("reason: &str", helper)
        self.assertIn('reason.starts_with("forwarding_")', helper)
        self.assertIn("owner.clone()", helper,
                      "a readable owner is printed verbatim, not paraphrased")
        self.assertIn("没有得出 owner", helper)
        self.assertIn("不是本实例写的", helper)
        # The card renders it as its own row with its own id in every branch: the
        # record belongs to the forwarding half, so a `none` slice has one too.
        view = self.VIEW.read_text()
        card = view.split("fn Nat(", 1)[1].split("#[component]", 1)[0]
        self.assertIn("forwarding_owner_text(", card)
        self.assertEqual(card.count('id="lan-nat-forwarding-owner"'), 3,
                         "each backend branch renders the owner row exactly once")
        self.assertIn('dt>"forwarding_owner（记录指向的 owner）"', card)
        # The card's own gloss for the record is keyed to the record's reason kinds,
        # so an unrelated reason cannot borrow it.
        self.assertIn("lan-nat-forwarding-note", card)
        self.assertIn('owner_reason.starts_with("forwarding_")', card)

    def test_the_plan_row_names_the_namespace_record_and_never_the_lease_book(self):
        lan = self.CLIENT.read_text()
        rows = lan.split("pub fn plan_rows(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn('"forwarding_state_path（命名空间转发记录，配置文件所有）"', rows)
        self.assertIn("forwarding_state_path_row(plan)", rows)
        row = lan.split("pub fn forwarding_state_path_row(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("未报告", row, "an empty path is named, not an empty cell")
        # The pre-global per-slice spelling is called out as *not* the record, since
        # that file is what core refuses with `forwarding_legacy_baseline`.
        self.assertIn("plan.forwarding_state_path == plan.lease_path", row)
        self.assertIn("不是转发记录", row)
        # One record per namespace *incarnation*: the default name carries both the
        # nsfs inode and the `SO_NETNS_COOKIE` incarnation, because the inode alone
        # is reused inside a boot (B8) and `/run` outlives the namespace.
        self.assertIn("每个网络命名空间化身一份", row)
        self.assertIn("inode", row)
        self.assertIn("cookie", row)
        # And the record's path really is one per namespace, not per slice: core's
        # default lives in `/run`, derived from the identity, and the config field
        # is optional there. The default *name* is `forwarding-<inode>-<cookie>`;
        # `DEFAULT_STATE_PATH` stays the pre-B7 spelling core keeps only to name
        # the collision in a refusal, and the plan never falls back to it.
        forwarding = self.FORWARDING.read_text()
        self.assertIn('DEFAULT_STATE_PATH: &str = "/run/loimi/forwarding.toml"', forwarding)
        netns = self.NETNS.read_text()
        self.assertIn('pub const FORWARDING_PREFIX: &str = "forwarding-";', netns)
        self.assertIn('format!("{}-{}", self.netns_id, self.cookie)', netns)
        self.assertIn("cookie: String,", netns)
        config = (ROOT / "crates/loimi-core/src/config.rs").read_text()
        self.assertIn("pub forwarding_state_path: Option<std::path::PathBuf>", config)

    def test_the_plan_card_copy_names_the_incarnation_triple(self):
        """The plan card is a *sighting* too, and the identity is three-dimensional.

        `forwarding_state_path` is configuration, and the card already says so.
        What B8 changed is the identity behind the default both halves derive: a
        triple, not the B7 pair. A card that still called it "the namespace's
        record" would leave a reader with the pair the reused-inode measurement
        refuted, and with no field to compare a v2 record against.
        """
        view = self.VIEW.read_text()
        assert 'netns_id、boot_id、netns_cookie' in view
        assert '三元组' in view
        # Still configuration, still not this slice's ledger: the added dimension
        # may not turn a path into a claim about the file.
        assert '不是本切片的账本' in view
        assert '不代表记录存在' in view

    def test_the_browser_fixture_serves_the_record_on_both_profiles(self):
        fixture = self.FIXTURE.read_text()
        status = fixture.split("def lan_status(", 1)[1].split("\ndef ", 1)[0]
        # Served, not derived from the backend: the record belongs to forwarding,
        # which every backend has, so a `none` slice carries an owner too.
        self.assertIn('"forwarding_owner": forwarding_owner', status)
        self.assertIn("lan_forwarding_owner = FORWARDING_OWNER", fixture)
        # A record fault is served with no owner, because the read that failed is
        # the read that would have produced it.
        self.assertIn('nat_reason.startswith("forwarding_")', status)
        # The plan's path is served and is deliberately not the lease path.
        self.assertIn('"forwarding_state_path": FORWARDING_STATE_PATH', fixture)
        # The served record name is the shape the gateway derives: both the nsfs
        # inode *and* the incarnation cookie are in the file name, because the inode
        # alone is reused inside one boot. A fixture serving the pre-B7 spelling
        # would let a page print it and still pass.
        self.assertIn('NETNS_INODE = "', fixture)
        self.assertIn('NETNS_COOKIE = "', fixture)
        self.assertIn(
            'FORWARDING_STATE_PATH = f"/run/loimi/forwarding-{NETNS_INODE}-{NETNS_COOKIE}.toml"',
            fixture)
        self.assertIn(
            'f"/run/loimi/source-validation-{NETNS_INODE}-{NETNS_COOKIE}.toml")', fixture)
        self.assertIn('"lease_path": "/var/lib/loimi/leases.toml"', fixture)
        # `use_backend_profile` serves the owner on both profiles, and keeps
        # `owned` false on `none` so a card that merged the two fields fails.
        profile = fixture.split("def use_backend_profile(", 1)[1].split("\n    @classmethod", 1)[0]
        self.assertEqual(profile.count("cls.lan_forwarding_owner = FORWARDING_OWNER"), 2,
                         "both profiles carry a record owner")
        self.assertIn('cls.lan_nat_owned = False', profile)


class SourceValidationShapeTest(unittest.TestCase):
    """The third capability: source-address validation for forwarded traffic.

    Core gained six fields (four on `NatStatus`, two on `LanPlanView`) for the
    public-standard audit's `P0-A`: the default `nat-none` profile forwarded an
    inbound frame carrying a forged LAN source verbatim. The remedy is `rp_filter`,
    and its wire shape rests on one distinction this class exists to protect:

    * the **policy word** (`source_validation`) says what was *asked for*;
    * the **strict bit** (`source_validation_strict`) says what is *in place*.

    The kernel's effective value is `max(conf.<if>, conf.all)`, so a per-interface
    `1` under a namespace-wide `2` protects nothing — measured, and the reason the
    gateway refuses to start over an override. A view that branched on the policy
    word would print "protected" over exactly that shape, so the branch rule is
    pinned here as well as in `webui/src/lan.rs`'s unit tests.

    `off` is the shipped default and names the gap **on purpose**: it is a chosen
    policy, not missing data, so the row must be stated with a reason rather than
    omitted or rendered as unknown.
    """

    CLIENT = ROOT / "webui/src/lan.rs"
    VIEW = ROOT / "webui/src/lan_ui.rs"
    BACKEND = ROOT / "crates/loimi-core/src/lan/backend.rs"
    PLAN = ROOT / "crates/loimi-core/src/lan/plan.rs"
    SOURCE = ROOT / "crates/loimi-core/src/lan/source_validation.rs"
    FIXTURE = ROOT / "tests/webui/browser_test.py"

    def test_the_client_carries_all_six_fields_and_core_declares_them(self):
        backend = self.BACKEND.read_text()
        for field, ty in (("source_validation", "&'static str"),
                          ("source_validation_interfaces", "Vec<String>"),
                          ("source_validation_strict", "bool"),
                          ("source_validation_reason", "String")):
            self.assertIn(f"pub {field}: {ty}", backend,
                          f"core declares {field} on NatStatus")
        plan_core = self.PLAN.read_text()
        for field in ("source_validation", "source_validation_resolved"):
            self.assertIn(f"pub {field}: &'static str", plan_core)
        self.assertIn("pub wan_interfaces: Vec<String>", plan_core)
        # The client is the same field set, verified by the shared struct helper.
        self.assertEqual(sorted(struct_fields(self.CLIENT.read_text(), "NatStatus")),
                         sorted(struct_fields(backend, "NatStatus")))
        self.assertEqual(struct_fields(self.CLIENT.read_text(), "LanPlanView"),
                         struct_fields(plan_core, "LanPlanView"))
        # No new field may be defaulted: a defaulted `strict` would make a status
        # without the bit read as "not strict" — a verdict the gateway never gave —
        # and a defaulted policy word would invent a configured policy.
        source = self.CLIENT.read_text()
        for name, body_anchor in (("NatStatus", "pub struct NatStatus {"),
                                  ("LanPlanView", "pub struct LanPlanView {")):
            body = source.split(body_anchor, 1)[1].split("}", 1)[0]
            for line in body.splitlines():
                if line.strip().startswith("pub ") and "source_validation" in line:
                    self.assertNotIn("default", line, f"{name}: {line} may not be defaulted")

    def test_the_branch_reads_the_strict_bit_and_never_the_policy_word(self):
        lan = self.CLIENT.read_text()
        self.assertIn("pub enum SourceValidation {", lan)
        for variant in ("Off", "Strict", "Unenforced", "Foreign"):
            self.assertIn(variant, lan, f"the branch {variant} is missing")
        branch = lan.split("pub fn source_validation(", 1)[1].split("\n}\n", 1)[0]
        # The decision is on the **strict bit** inside the rp_filter arm.
        self.assertIn("SOURCE_VALIDATION_RP_FILTER =>", branch)
        self.assertIn("nat.source_validation_strict", branch)
        self.assertIn("SourceValidation::Strict", branch)
        self.assertIn("SourceValidation::Unenforced", branch)
        # `off` is its own branch, not "unknown" and not "unenforced": they are
        # different facts and the card's verdict word may not collapse them.
        # `auto` is a third *configured* word, recognised as known rather than
        # foreign — and never a fourth state, because it resolves inside core.
        self.assertIn("SOURCE_VALIDATION_AUTO", branch)
        self.assertIn("| SOURCE_VALIDATION_OFF", branch)
        self.assertIn("| SOURCE_VALIDATION_RP_FILTER =>", branch)
        # The `off` verdict is recognised by the gateway's own reason word, not by
        # the policy word: an `auto` slice resolved to off reports the same state.
        # Written over the branch with whitespace collapsed, because rustfmt is free
        # to break `nat.source_validation_reason.starts_with(…)` across lines.
        flat = "".join(branch.split())
        self.assertIn(
            "nat.source_validation_reason.starts_with(SOURCE_VALIDATION_OFF_KIND)", flat,
            "the off verdict is read from the reason kind, not from the policy word")
        # All six of the module's reason kinds are `source_validation_<kind>` shaped,
        # and `off` is no exception — so the view needs no special case for "the
        # policy word is the kind", and the table key is the same shape as its peers.
        self.assertIn('pub const SOURCE_VALIDATION_OFF_KIND: &str = "source_validation_off"',
                      lan)
        self.assertIn("_ => SourceValidation::Foreign", branch)
        # Four branches, four verdict words: no pair shares one.
        labels = lan.split("pub fn source_validation_label(", 1)[1].split("\n}\n", 1)[0]
        words = re.findall(r'=> "([^"]+)"', labels)
        self.assertEqual(len(words), 4, "one verdict word per branch")
        self.assertEqual(len(set(words)), 4, "two branches share one verdict word")
        for word, expected in zip(words, ("未启用", "已生效", "未生效", "未知")):
            self.assertIn(expected, word)

    def test_off_is_stated_and_not_read_as_unknown_or_as_protection(self):
        lan = self.CLIENT.read_text()
        # The `off` note must say all four things an operator needs: it is the
        # default, it is a chosen policy, it is the P0-A gap, and it is not
        # protection.
        note = lan.split("pub const SOURCE_VALIDATION_OFF_NOTE: &str = \"", 1)[1].split('";', 1)[0]
        # The default is `auto`, not `off`: the note must say how a slice arrives in
        # this state, or it would claim to be the only default policy word. Core is
        # the authority for which word is the default.
        for phrase in ("默认", "auto", "wan_interface", "P0-A", "不是「没有数据」",
                       "不把它读成受保护"):
            self.assertIn(phrase, note, phrase)
        # The unenforced note must not pick one cause: which one it is, is the
        # reason's job, and the view names all four candidates.
        unenforced = lan.split(
            "pub const SOURCE_VALIDATION_UNENFORCED_NOTE: &str = \"", 1)[1].split('";', 1)[0]
        for cause in ("drift", "override", "unconfigured", "unreadable"):
            self.assertIn(cause, unenforced, cause)
        self.assertIn("不要读成受保护", unenforced)
        # The strict note states the evidence boundary the measurements forced: a
        # strict drop is invisible in the counters, so the sysctl readback is the
        # only evidence, and the LAN ingress is deliberately never written.
        strict = lan.split(
            "pub const SOURCE_VALIDATION_STRICT_NOTE: &str = \"", 1)[1].split('";', 1)[0]
        for phrase in ("InReceives", "计数器", "LAN 入口", "lo"):
            self.assertIn(phrase, strict, phrase)
        # A word this view does not know gets no gloss at all.
        self.assertIn("SourceValidation::Foreign => None",
                      lan.split("pub fn source_validation_note(", 1)[1])

    def test_the_card_renders_the_branch_with_its_own_ids(self):
        view = self.VIEW.read_text()
        card = view.split("fn Nat(", 1)[1].split("#[component]", 1)[0]
        self.assertIn("source_validation(&nat)", card,
                      "the card branches through the pure rule, not inline")
        for anchor in ('id="lan-nat-source-policy"', 'id="lan-nat-source-strict"',
                       'id="lan-nat-source-interfaces"',
                       'value=source_reason.clone()' if False else
                       'label="source_validation_reason"',
                       'id="lan-nat-source-label"', 'id="lan-nat-source-note"',
                       'id="lan-nat-source-unknown"'):
            self.assertIn(anchor, card, f"the card renders {anchor}")
        # `off` may not be rendered as a bare policy word with no verdict: the
        # verdict element is what says which state the gateway is in.
        self.assertIn("data-strict=source_strict.to_string()", card)
        # The reason row's label is the wire field, so a reader can match it to
        # `GET /api/v1/lan/status` without guessing.
        self.assertIn('"source_validation_reason"', card)

    def test_the_plan_row_is_configuration_and_flags_the_named_gap(self):
        lan = self.CLIENT.read_text()
        rows = lan.split("pub fn plan_rows(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn('"source_validation（配置的源地址校验策略）"', rows)
        self.assertIn("source_validation_row(plan)", rows)
        row = lan.split("pub fn source_validation_row(", 1)[1].split("\n}\n", 1)[0]
        # `rp_filter` with no ingress is the named gap `apply` refuses, so the row
        # may not present it as a working policy.
        self.assertIn("SOURCE_VALIDATION_RP_FILTER", row)
        self.assertIn("source_validation_unconfigured", row)
        self.assertIn("未报告", row)
        # Core's own constants are the authority for both words and the gap name.
        source = self.SOURCE.read_text()
        self.assertIn('pub const OFF: &str = "off"', source)
        self.assertIn('pub const RP_FILTER: &str = "rp_filter"', source)
        self.assertIn('pub const UNCONFIGURED: &str = "source_validation_unconfigured"', source)
        # The plan carries the configured word *and* its resolution, and the row
        # shows both: `auto` alone cannot say whether a check will be attempted.
        plan_core = self.PLAN.read_text()
        self.assertIn('pub const AUTO: &str = "auto"', source)
        self.assertIn("fn resolve(self, usable_ingress: usize)", source)
        config = (ROOT / "crates/loimi-core/src/config.rs").read_text()
        # Core's configuration default is `auto`, resolved against the ingress list —
        # so a view that called `off` the default would be describing itself.
        self.assertIn("unwrap_or(crate::lan::source_validation::AUTO)", config)
        # And no view source may still call `off` the shipped default: the claim
        # moved to `auto` when the third word landed.
        # Read as a *comment block*, not a line: a comment wraps, so `auto` may sit
        # on the next line while still being the thing the sentence calls the
        # default. Consecutive `//`/`///` lines are one block.
        for path in (self.CLIENT, self.VIEW):
            block: list[str] = []
            for line in path.read_text().splitlines() + [""]:
                stripped = line.strip()
                if stripped.startswith("//"):
                    block.append(stripped)
                    continue
                if block:
                    joined = " ".join(block)
                    if "shipped default" in joined and "auto" not in joined:
                        self.fail(f"{path.name} calls something the default without "
                                  f"naming auto in the same comment block: {joined}")
                    block = []
        resolved_row = lan.split("pub fn source_validation_row(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("source_validation_resolved", resolved_row)
        self.assertIn("解析为", resolved_row)
        # `auto` with no ingress resolves to off, which is supported — so the gap
        # marker may not fire on it.
        self.assertIn('plan.source_validation == SOURCE_VALIDATION_RP_FILTER', resolved_row)
        # And the effective-strictness rule really is `max(interface, all)`: the
        # branch depends on it, so its statement is pinned, not paraphrased.
        self.assertIn("max(conf.<if>, conf.all)", self.BACKEND.read_text())

    def test_the_browser_fixture_serves_the_policy_and_the_bit_apart(self):
        fixture = self.FIXTURE.read_text()
        status = fixture.split("def lan_status(", 1)[1].split("\ndef ", 1)[0]
        # Served, not derived: a fixture that computed `strict` from the policy word
        # would let a page branch on the word and still pass.
        for key in ('"source_validation": source_validation',
                    '"source_validation_interfaces": list(source_validation_interfaces)',
                    '"source_validation_strict": source_validation_strict',
                    '"source_validation_reason": source_validation_reason'):
            self.assertIn(key, status, key)
        self.assertIn("SOURCE_VALIDATION_RP_FILTER = \"rp_filter\"", fixture)
        self.assertIn("SOURCE_VALIDATION_OFF = \"off\"", fixture)
        # `off` has no epoch interfaces, and `rp_filter` with no usable ingress is
        # the named gap — both are servable through the same builder.
        self.assertIn("if source_validation_interfaces is None:", status)
        self.assertIn("source_validation != SOURCE_VALIDATION_OFF else []", status)
        # The reason follows the state when the scenario does not say otherwise, so
        # a served strict bit always has a coherent word beside it.
        self.assertIn('if source_validation_reason == "auto":', status)
        self.assertIn("source_validation_strict:", status)
        # The plan carries both configuration keys.
        plan = fixture.split("def lan_plan(", 1)[1].split("\ndef ", 1)[0]
        self.assertIn('"source_validation": source_validation', plan)
        self.assertIn('"wan_interfaces": list(wan_interfaces)', plan)

    def test_the_browser_gate_checks_the_strict_bit_on_both_profiles(self):
        fixture = self.FIXTURE.read_text()
        # One named check per fact. A renamed or dropped check fails here rather
        # than shrinking the gate silently.
        for name in (
            "the shipped default is auto resolving to off, not off as a policy word",
            "the NAT card shows the configured source-validation policy word",
            "the NAT card shows the strict bit as its own value, not the policy word",
            "the NAT card names the interfaces this epoch made strict",
            "the NAT card names the word that produced the source-validation verdict",
            "a strict rp_filter slice reads as protected, with the sysctl named",
            "the source-validation note says the evidence is the readback, not counters",
            "the plan's source-validation row is configuration, naming policy and ingress",
            "the plan row does not claim a source-validation gap it does not have",
            "an off outcome states the P0-A gap instead of hiding the row",
            "an off outcome is not read as 'no data' or as protected",
            "an off outcome names the module's own reason kind, not the policy word",
            "an off outcome states it made no interface strict",
            "the none profile's plan row shows auto and its resolution, not a gap",
            "an explicitly configured off reads the same verdict as auto's off",
            "the explicit-off plan row does not show a resolution arrow it does not need",
            "an unenforced slice still shows the policy it was asked for",
            "an unknown source-validation policy word is named, not interpreted",
            "auto is recognised rather than reported as an unknown policy word",
        ):
            self.assertIn(f'check("{name}"', fixture, f"missing browser check: {name}")
        # The decisive pair is walked per cause, named by parameter, so a dropped
        # loop entry fails here instead of quietly narrowing the gate.
        self.assertIn('check(f"a configured rp_filter that is not strict never reads as '
                      'protected ({kind})"', fixture)
        self.assertIn('check(f"the unenforced verdict names the cause rather than guessing '
                      '({kind})"', fixture)
        for cause in ("source_validation_override", "source_validation_drift",
                      "source_validation_unreadable", "source_validation_unconfigured"):
            self.assertIn(f'("{cause}",', fixture,
                          f"the unenforced loop no longer covers {cause}")
        # The two readings really exist and are asserted.
        self.assertIn("def lan_source(", fixture)
        self.assertIn("def lan_source_verdict(", fixture)
        self.assertIn('lan_source("strict") ==', fixture)
        self.assertIn("lan_source_verdict()", fixture)


class DhcpCounterShapeTest(unittest.TestCase):
    """The DHCP counter surface is the gateway's field set, not a subset of it.

    Two counters carry this: `quarantined` (m7) and `silent`. Both exist in
    `loimi-core`'s `DhcpCounters` and are serialized by `lan_api`; a view that did
    not decode one would either fail the whole status read (a required-field
    decode) or — worse, if it were `#[serde(default)]` — print 11 of 12 counters
    and let the operator read the missing one as zero. `silent` is the one that
    makes this matter: RFC 2131 §4.3.2 makes silence a **MUST** for an unknown
    INIT-REBOOT client, so a missing row would make a protocol duty look like a
    server that never received the frame. Both sides are pinned here so the
    fixture, the client model and the core cannot drift.
    """

    CLIENT = ROOT / "webui/src/lan.rs"
    FIXTURE = ROOT / "tests/webui/browser_test.py"
    CORE = ROOT / "crates/loimi-core/src/lan/dhcp.rs"

    # The counters this test exists for: each is its own fact in the core, and each
    # has a row, a fixture value and a browser check. Named here so a rename shows
    # up as this assertion rather than as a silently smaller counter set.
    SEPARATE_COUNTERS = ("quarantined", "silent")

    def core_fields(self):
        source = self.CORE.read_text()
        body = source.split("pub struct DhcpCounters {", 1)[1].split("}", 1)[0]
        fields = []
        for line in body.splitlines():
            line = line.strip()
            if line.startswith("pub "):
                fields.append(line[len("pub "):].split(":", 1)[0].strip())
        return fields

    def client_fields(self):
        client = self.CLIENT.read_text()
        body = client.split("pub struct DhcpCounters {", 1)[1].split("}", 1)[0]
        return [line.strip()[len("pub "):].split(":", 1)[0].strip()
                for line in body.splitlines()
                if line.strip().startswith("pub ")]

    def test_the_client_model_has_every_core_counter_and_no_extra_one(self):
        fields = self.core_fields()
        for counter in self.SEPARATE_COUNTERS:
            self.assertIn(counter, fields, f"the core counter the view was missing: {counter}")
        self.assertEqual(self.client_fields(), fields,
                         "the view's counters must be exactly the gateway's")

    def test_the_silent_counter_is_a_protocol_duty_and_reads_apart_from_its_neighbours(self):
        # RFC 2131 §4.3.2 makes silence a **MUST** for an unknown INIT-REBOOT client
        # and RFC 1542 §1.2 says the discard SHOULD be recorded. The core therefore
        # keeps `silent` as its own field; a view that merged it into `naks` would
        # report a rejection the client was never sent, and one that merged it into
        # `malformed` a server fault that did not happen. The client model has to
        # carry the same distinction, not just the same field count.
        core = self.CORE.read_text()
        body = core.split("pub struct DhcpCounters {", 1)[1].split("}", 1)[0]
        silent = body.split("pub silent: u64,", 1)
        self.assertEqual(len(silent), 2, "the core counts silent REQUESTs")
        self.assertIn("RFC 2131 §4.3.2", silent[0], "the core names the MUST it records")
        client = self.CLIENT.read_text()
        before_fields = client.split("pub struct DhcpCounters {", 1)[0]
        doc = before_fields.rsplit("/// DHCP frame counters", 1)[-1]
        # The client's doc comment names the same distinction: silence is neither a
        # NAK nor a malformed frame, and the doc says so before the fields do.
        self.assertIn("`silent`", doc)
        for other in ("`naks`", "`malformed`"):
            self.assertIn(other, doc)

    def test_no_counter_is_defaulted_so_a_missing_field_cannot_read_as_zero(self):
        # A counter reached through `#[serde(default)]` would decode a status the
        # gateway never sent and print a number nobody observed. The client model
        # must therefore carry no serde field attribute at all on these counters.
        body = self.CLIENT.read_text().split("pub struct DhcpCounters {", 1)[1].split("}", 1)[0]
        self.assertNotIn("default", body, "no DHCP counter may be defaulted")
        self.assertNotIn("Option<", body, "no DHCP counter may be absent")
        for counter in self.SEPARATE_COUNTERS:
            self.assertIn(f"pub {counter}: u64,", body,
                          f"{counter} is a required u64, not an optional or defaulted value")

    def test_every_core_counter_has_a_row_and_a_row_count(self):
        # The row array's length is a literal, so a field added without a row fails
        # to compile only if the length is updated; this pins both to the core.
        client = self.CLIENT.read_text()
        rows = re.search(r"pub fn dhcp_rows\(counters: &DhcpCounters\)"
                         r" -> \[\(&'static str, &'static str, u64\); (\d+)\]", client)
        self.assertIsNotNone(rows, "dhcp_rows returns a fixed-size array")
        self.assertEqual(int(rows.group(1)), len(self.core_fields()))
        body = client.split("pub fn dhcp_rows(", 1)[1]
        # Skip the return type (it is an array of the same tuple) to the body itself.
        body = body.split(") -> [", 1)[1].split("] {", 1)[1].split("\n}", 1)[0]
        wires = re.findall(r'"([a-z_]+)", "', body)
        self.assertEqual(wires, self.core_fields(), "one row per counter, in wire order")
        for counter in self.SEPARATE_COUNTERS:
            self.assertIn(counter, wires)
        # The row reads the counter it is named after, never a neighbour's value.
        for counter in self.SEPARATE_COUNTERS:
            self.assertIn(f'("{counter}", ', body)
        self.assertIn('counters.silent)', body, "the silent row prints its own value")

    def test_the_silent_row_is_neither_a_nak_nor_a_malformed_frame(self):
        # Three different duties, three different counts: `naks` means the client
        # was told, `malformed` means the server faulted, `silent` means the server
        # had nothing to say by RFC 2131 §4.3.2's own MUST. The label has to name
        # that difference, because a row labelled only "silent" would read as a
        # malfunction to an operator who never saw the RFC.
        client = self.CLIENT.read_text()
        body = client.split("pub fn dhcp_rows(", 1)[1].split("\n}", 1)[0]
        rows = re.findall(r'\("([a-z_]+)", "([^"]*)", counters\.([a-z_]+)\)', body)
        self.assertIn(("silent", "静默不回应（REQUEST）", "silent"), rows,
                      "the silent row is labelled by the duty it records")
        by_wire = {wire: (label, member) for wire, label, member in rows}
        for counter in self.SEPARATE_COUNTERS:
            self.assertEqual(by_wire[counter][1], counter, f"{counter} reads its own field")
        self.assertNotEqual(by_wire["silent"][0], by_wire["naks"][0])
        self.assertNotEqual(by_wire["silent"][0], by_wire["malformed"][0])
        self.assertNotEqual(by_wire["silent"][1], by_wire["naks"][1])
        self.assertNotEqual(by_wire["silent"][1], by_wire["malformed"][1])

    def test_the_browser_fixture_serves_every_core_counter(self):
        # A fixture missing a required field would make every LAN check pass against
        # a status the gateway never sends.
        fixture = self.FIXTURE.read_text()
        body = fixture.split('"dhcp": {', 1)[1].split("}", 1)[0]
        keys = set(re.findall(r'"([a-z_]+)":', body))
        self.assertLessEqual(set(self.core_fields()), keys,
                             "the fixture must serve every core counter field")
        self.assertIn('"quarantined": quarantined', body,
                      "the fixture's value is a parameter, not a constant a page could match")
        self.assertIn('"silent": silent', body,
                      "the fixture's silent value is a parameter, not a constant")
        # A parameter that no call site passes would be a constant in disguise.
        self.assertIn("silent=3", fixture, "lan_status takes the silent count as a parameter")
        self.assertIn("silent=Api.lan_silent", fixture,
                      "the served status passes the API's silent count")
        self.assertIn("lan_counter_row(\"silent\")", fixture,
                      "the browser gate reads the silent row")


class UnknownLifecycleOutcomeTest(unittest.TestCase):
    """M5: `503 lan_outcome_unknown` is a state, and it has exactly one exit.

    The gateway names the state in its envelope (`stage`, `kind`, `outcome`), the
    CLI already routes it to the status read, and the WebUI must agree with both —
    a client that treats it as a failure invites the retry that turns one unanswered
    `start` into two. Each of these pins one side of that agreement.
    """

    LAN = ROOT / "webui/src/lan.rs"
    VIEW = ROOT / "webui/src/lan_ui.rs"
    API = ROOT / "crates/loimi/src/lan_api.rs"

    def test_the_client_reads_the_gateways_own_stage_and_kind_words(self):
        api = self.API.read_text()
        self.assertIn('pub const LAN_OUTCOME_UNKNOWN: &str = "lan_outcome_unknown";', api)
        self.assertIn('pub const LAN_STATUS_PATH: &str = "/api/v1/lan/status";', api)
        lan = self.LAN.read_text()
        self.assertIn(
            'pub const LAN_OUTCOME_UNKNOWN_STAGE: &str = "lan_outcome_unknown";', lan)
        self.assertIn('pub const LAN_STATUS_PATH: &str = "/api/v1/lan/status";', lan)
        # Both unresolved kinds are keyed on `kind`, exactly as `ApiError::verdict`
        # and the CLI's `unresolved_lifecycle` do.
        self.assertIn('matches!(kind, "outcome_unknown" | "lifecycle_busy")', lan)

    def test_kind_decides_and_the_stage_is_only_the_fallback(self):
        """m-B: the stage may not outvote the kind.

        Every unresolved envelope the gateway sends carries
        `stage=lan_outcome_unknown`, so a rule that accepted the stage on its own
        would accept *any* kind written beside it — and a stored record whose kind is
        a known refusal (`already_started`) would restore as a lock for a call the
        gateway already answered. `kind` is the verdict; the stage only says where,
        and it may speak only when the kind is missing.
        """
        lan = self.LAN.read_text()
        rule = lan.split("fn is_unresolved_kind(", 1)[1].split("\n}", 1)[0]
        # The kind branch decides first, and it is a closed set of two words.
        self.assertIn("match kind {", rule, rule)
        self.assertIn('Some(kind) => matches!(kind, "outcome_unknown" | "lifecycle_busy")', rule)
        self.assertIn("None => stage == LAN_OUTCOME_UNKNOWN_STAGE", rule)
        # The stage may not be OR'd back in beside the kind: that is the shape the
        # fix removed, and it is what let a known refusal hold the lock.
        self.assertNotIn("|| stage == LAN_OUTCOME_UNKNOWN_STAGE", rule, rule)
        self.assertEqual(rule.count("stage =="), 1, rule)
        # The rule really is the one the wire decoder and the restorer use, so a
        # second copy cannot drift from it: one definition, and the only other
        # readers live in the test module below it.
        production = lan.split("#[cfg(test)]", 1)[0]
        self.assertEqual(lan.count("fn is_unresolved_kind("), 1, lan)
        self.assertEqual(production.count("is_unresolved_kind("), 4, production)
        # The rejection case the finding named is pinned in the sources themselves,
        # not only in this file: both the envelope and the record are refused.
        for fn, after in (("pub fn unknown_outcome(", "let kind = envelope.kind.as_deref();"),
                          ("pub fn decode_unknown_record(", "let record: UnknownRecord =")):
            body = lan.split(fn, 1)[1].split(after, 1)[1][:400]
            self.assertIn("is_unresolved_kind(", body, fn)
        # And the record-level case the review named is a named refusal under the
        # seam's own stage, so a stage-first rule would restore it.
        stored = lan.split("fn a_stored_record_is_refused_unless_", 1)[1]
        self.assertIn("a known refusal beside the unknown-outcome stage", stored)
        self.assertIn("LAN_OUTCOME_UNKNOWN_STAGE", stored.split("a known refusal beside", 1)[1][:600])

    def test_the_only_exit_is_the_published_status_read(self):
        lan = self.LAN.read_text()
        self.assertIn("pub fn unknown_outcome(failure: &ApiFailure)", lan)
        self.assertIn("pub fn after_status_read(", lan)
        # No retry entry may exist: every lifecycle control is refused under the lock.
        self.assertIn("pub fn with_unknown_lock(", lan)
        self.assertIn("UNKNOWN_OUTCOME_LOCKED", lan)
        self.assertIn("重试不是出口", lan)
        view = self.VIEW.read_text()
        # The card's one button is the read; the lifecycle verbs are only disabled.
        self.assertIn('id="lan-unknown-exit"', view)
        self.assertIn("after_status_read(", view)
        self.assertIn("unknown_outcome(", view)
        # The view must not re-send a verb to "check" an unknown outcome.
        act = view.split("let act = move |verb", 1)[1].split("};", 1)[0]
        self.assertIn("lan_unknown.get_untracked().is_some()", act,
                      "the verb closure must refuse to run under the lock")
        # A refused verb re-reads; an unknown outcome must not (it is not a refusal).
        self.assertIn("if let Some(unknown) = unknown_outcome(&failure)", view)
        self.assertLess(
            view.index("if let Some(unknown) = unknown_outcome(&failure)"),
            view.index("// A refused verb is not an observation of the new state"),
            "the unknown-outcome branch must come before the refusal re-read",
        )

    def test_the_unknown_lock_is_a_state_in_the_shell_not_a_local_note(self):
        # The lock has to outlive the re-render it causes: a component-local signal
        # would be wiped by exactly the render that must keep showing it.
        ui = (ROOT / "webui/src/ui.rs").read_text()
        self.assertIn("pub(crate) lan_unknown: RwSignal<Option<crate::lan::UnknownOutcome>>", ui)
        # The route entry must not clear it: entering a route is not an answer.
        route = ui.split('"/lan" => {', 1)[1].split("route if route.starts_with", 1)[0]
        self.assertIn("deliberately *not* cleared here", route)
        # The status read resolves it through one rule, and that rule decides.
        self.assertIn("crate::lan::after_status_read(", route)
        self.assertIn("resolved", route)


def operator_action_problems(api: str, lan_api: str, cli: str, lan: str, api_rs: str) -> list[str]:
    """Everything that would leave a wedged LAN worker without a named exit.

    A `start`/`stop` that never answers cannot be cancelled, and nothing in this
    slice notices and retries it. The one action left is `restart_process`, and it
    has to be *named* in the same word by the envelope, the CLI and the page — a
    page that said "retry" or waited for a self-heal that does not exist would be
    describing an exit the gateway never offered.

    Like the lock checker, this is a function over *text* so the same rule runs
    against a mutant: a check that survives its own revert proves nothing.
    """
    problems: list[str] = []

    def need(condition: bool, message: str) -> None:
        if not condition:
            problems.append(message)

    # ---- the constant: one word, published once ----
    need('pub const LAN_OPERATOR_ACTION: &str = "restart_process";' in lan_api,
         "the gateway does not publish a named operator action")
    need("pub const LAN_OPERATOR_ACTION_NOTE" in lan_api,
         "the action is named without the boundary that explains it")
    need("pub const LAN_OPERATOR_ACTION_NOTE_BUSY" in lan_api,
         "the busy refusal reuses the timeout note instead of its own condition")

    # ---- the envelopes: both unresolved kinds carry it, known refusals do not ----
    # The *field value* is checked, not just the field name: a name with a literal
    # next to it ("retry_now") would satisfy a substring check while naming an
    # action the gateway never published.
    for fn, note in (("fn unknown_outcome(", "LAN_OPERATOR_ACTION_NOTE"),
                     ("fn in_flight(", "LAN_OPERATOR_ACTION_NOTE_BUSY")):
        need(fn in api, f"the envelope constructor `{fn}` is missing")
        body = api.split(fn, 1)[-1].split("\n    }", 1)[0]
        need('"operator_action": crate::lan_api::LAN_OPERATOR_ACTION' in body,
             f"`{fn}` does not name the operator action")
        need(f'"operator_action_note": crate::lan_api::{note},' in body,
             f"`{fn}` names the wrong note for its cause")

    # ---- the CLI: the same word beside the status read ----
    # The CLI inserts the gateway's constant, not a literal: `LAN_OPERATOR_ACTION_NOTE`
    # already contains "LAN_OPERATOR_ACTION", so a bare substring check would pass on
    # a hard-coded "retry_now".
    need('serde_json::json!(loimi::lan_api::LAN_OPERATOR_ACTION)' in cli,
         "the CLI spells its own action instead of the gateway's")
    need('"operator_action_note".into()' in cli,
         "the CLI names the action without the note that explains it")
    unresolved = cli.split("fn unresolved_lifecycle(", 1)[-1].split("\n}", 1)[0]
    need('"outcome_unknown"' in unresolved and '"lifecycle_busy"' in unresolved,
         "the CLI does not treat both unresolved kinds as unresolved")
    need("LAN_STATUS_PATH" in unresolved,
         "the CLI's unresolved exit no longer names the status read")
    # ---- the page: the action is shown, and the limit is stated ----
    need("pub const LAN_OPERATOR_ACTION: &str =" in lan,
         "the page has no pinned copy of the gateway's action word")
    need("pub fn operator_action_label(" in lan,
         "the page cannot show the action it received")
    need("pub fn operator_action_note(" in lan,
         "the page cannot show the gateway's explanation")
    need("operator_action: Option<String>" in lan,
         "the unknown outcome does not carry the action the envelope named")
    need("pub const UNKNOWN_RESTART_NOT_OFFERED" in lan,
         "the page does not say that it cannot carry the action out")
    need("pub const UNKNOWN_SELF_HEAL_LIMIT" in lan,
         "the page does not state that nothing here cancels or self-heals the worker")
    need("pub const UNKNOWN_NO_OPERATOR_ACTION" in lan,
         "the page would invent an action for an envelope that named none")
    encode = lan.split("pub fn encode_unknown_record(", 1)[-1].split("\n    let (state, reason)", 1)[0]
    need("operator_action: unknown.operator_action.clone()" in lan,
         "the stored record drops the action across a refresh")
    need("let (state, reason) = unknown.baseline.as_ref()?;" in lan,
         "the record encoder changed shape")
    for field in ('"operator_action"', "operator_action:"):
        need(field in lan, f"the record's field {field} is missing")
    view = api_rs
    need('id="lan-unknown-operator-action-note"' in view,
         "the card never renders the gateway's action note")
    need('id="lan-unknown-restart-limit"' in view,
         "the card never states that it cannot carry the action out")
    need('id="lan-unknown-self-heal-limit"' in view,
         "the card never states the self-heal boundary")
    for forbidden in ('id="lan-unknown-restart"', 'id="lan-unknown-restart-button"'):
        need(forbidden not in view, f"the card offers a restart control it cannot honour: {forbidden}")
    return problems


class OperatorActionTest(unittest.TestCase):
    """M8: a wedged LAN worker has one named operator exit, and no retry.

    The envelope's `details` name `operator_action=restart_process` for both
    unresolved kinds, the CLI prints it beside the status read, and the page shows
    it as evidence — with the boundary that the worker cannot be cancelled and
    nothing self-heals — while offering no control it could not carry out.
    """

    API = ROOT / "crates/loimi/src/api.rs"
    LAN_API = ROOT / "crates/loimi/src/lan_api.rs"
    CLI = ROOT / "crates/loimi/src/main.rs"
    LAN = ROOT / "webui/src/lan.rs"
    VIEW = ROOT / "webui/src/lan_ui.rs"
    UI = ROOT / "webui/src/ui.rs"

    def sources(self):
        return (self.API.read_text(), self.LAN_API.read_text(), self.CLI.read_text(),
                self.LAN.read_text(), self.VIEW.read_text())

    def test_the_wedged_worker_has_one_named_action_and_no_retry(self):
        self.assertEqual(operator_action_problems(*self.sources()), [])

    def test_the_shell_notice_states_the_same_limit(self):
        ui = self.UI.read_text()
        self.assertIn('id="lan-unknown-shell-self-heal-limit"', ui)
        self.assertIn("crate::lan::UNKNOWN_SELF_HEAL_LIMIT", ui)
        self.assertIn('id="lan-unknown-shell-restart-limit"', ui)
        # The shell has no restart control either: it cannot reach the process.
        self.assertNotIn('id="lan-unknown-shell-restart"', ui)

    def test_every_reverted_decision_is_detected(self):
        api, lan_api, cli, lan, view = self.sources()
        mutants = {
            "action-not-published": (
                'pub const LAN_OPERATOR_ACTION: &str = "restart_process";',
                'pub const LAN_OPERATOR_ACTION: &str = "retry_now";', lan_api),
            "timeout-envelope-without-action": (
                '"operator_action": crate::lan_api::LAN_OPERATOR_ACTION,', "", api),
            "busy-envelope-uses-timeout-note": (
                '"operator_action_note": crate::lan_api::LAN_OPERATOR_ACTION_NOTE_BUSY,',
                '"operator_action_note": crate::lan_api::LAN_OPERATOR_ACTION_NOTE,', api),
            "cli-names-no-action": (
                "serde_json::json!(loimi::lan_api::LAN_OPERATOR_ACTION),",
                'serde_json::json!("retry_now"),', cli),
            "page-shows-no-action": (
                "pub fn operator_action_label(&self) -> Option<&'static str> {",
                "pub fn disabled_operator_action_label(&self) -> Option<&'static str> {", lan),
            "record-drops-the-action": (
                "operator_action: unknown.operator_action.clone(),", "", lan),
            "page-offers-a-restart-it-cannot-do": (
                'id="lan-unknown-exit"', 'id="lan-unknown-restart"', view),
        }
        for name, (original, mutant, target) in mutants.items():
            with self.subTest(mutant=name):
                self.assertIn(original, target, f"{name} no longer applies to the source")
                sources = [api, lan_api, cli, lan, view]
                index = sources.index(target)
                sources[index] = target.replace(original, mutant, 1)
                self.assertTrue(
                    operator_action_problems(*sources),
                    f"{name} was not detected: the check passes on its own revert")


def lan_lock_problems(lan: str, ui: str, view: str, fixture: str) -> list[str]:
    """Everything that would let the LAN unknown-outcome lock die with its document.

    It is a function over *text*, not over files, so the same rule can be applied
    to a mutant of the source: a check that passes on the fix and on its revert is
    not a check. Each branch names the failure it detected.
    """
    problems: list[str] = []

    def need(condition: bool, message: str) -> None:
        if not condition:
            problems.append(message)

    # ---- the record: schema, shape, and the whole baseline ----
    need('pub const LAN_UNKNOWN_SLOT: &str = "loimi.lan_unknown";' in lan,
         "the LAN lock has no named sessionStorage slot")
    need("pub const LAN_UNKNOWN_RECORD_SCHEMA: u32 = 1;" in lan,
         "the stored record is not versioned")
    need("pub fn encode_unknown_record(" in lan, "no record encoder")
    need("pub fn decode_unknown_record(" in lan, "no record decoder")
    need("deny_unknown_fields" in lan, "a record with foreign fields would decode")
    record = lan.split("struct UnknownRecord {", 1)[-1].split("}", 1)[0]
    for wire, member in (('"baseline_state"', "baseline_state: Option<String>"),
                         ('"baseline_reason"', "baseline_reason: Option<String>"),
                         ('"stage"', "stage: String"),
                         ('"kind"', "kind: Option<String>"),
                         ('"verb"', "verb: Option<String>"),
                         ('"schema_version"', "schema_version: u32")):
        need(wire in lan, f"the record's wire field {wire} is missing")
        need(member in record, f"the record's field {member} is missing")
    encode = lan.split("pub fn encode_unknown_record(", 1)[-1].split("\n}\n", 1)[0]
    # A record with no baseline could never be resolved by a read, so writing one
    # would create a lock nobody can clear.
    need("unknown.baseline.as_ref()?" in encode,
         "a lock with no observation is persisted and becomes a dead end")
    decode = lan.split("pub fn decode_unknown_record(", 1)[-1].split("\n}\n", 1)[0]
    # One rule with the wire decoder: a known refusal never becomes a lock.
    need("is_unresolved_kind(" in decode,
         "a stored record may claim a known refusal as an unknown outcome")
    need("bounded_text(" in decode,
         "a stored record may restore arbitrary text into the lock's evidence")
    need("LAN_UNKNOWN_RECORD_SCHEMA" in decode, "an unknown schema is not refused")

    # ---- the shell: restore on mount, persist on every change ----
    need("fn read_lan_unknown() -> StoredLanLock" in ui, "the shell never reads the record")
    need("restored_lan.unknown.clone()" in ui, "the lock is not restored at mount")
    need("pub(crate) fn set_lan_unknown(" in ui, "there is no single lock setter")
    stray = [line for line in ui.splitlines()
             if "lan_unknown.set(" in line and "app.lan_unknown.set(unknown)" not in line]
    need(not stray, f"the lock is written outside its setter: {stray}")
    route = ui.split('"/lan" => {', 1)[-1].split("route if route.starts_with", 1)[0]
    need("set_lan_unknown(app, None)" in route,
         "a resolving status read does not clear the stored record")
    need("app.lan_unknown.set(None)" not in ui,
         "something still clears the lock without clearing its record")
    # The store's own result decides, so the arm must *be* that result: a probe, a
    # constant, or a "true" that ignores the write would all claim the lock survives
    # a refresh the store has already refused.
    setter = ui.split("pub(crate) fn set_lan_unknown(", 1)
    need(len(setter) == 2, "the lock setter is missing")
    setter = setter[-1].split("\nfn ", 1)[0]
    write_arms = [line.strip() for line in setter.splitlines()
                  if "LAN_UNKNOWN_SLOT, record" in line]
    need(write_arms == ["(Some(record), Some(storage)) => storage.set_item(LAN_UNKNOWN_SLOT, record).is_ok(),"],
         f"the persisted flag is not the write's own result: {write_arms}")

    # ---- the guard: every hazard that only lives in this document ----
    # The guard is one block, so its checks are scoped to that block: a hazard that
    # is only mentioned by a *notice* elsewhere is not a hazard the document refuses
    # to be replaced over.
    guard = ui.split("let hazard = crate::lan::unload_hazard(", 1)
    need(len(guard) == 2, "the unload guard has no precedence rule")
    guard = guard[-1].split("unload_guard.update_value", 1)[0]
    need("crate::lan::lan_call_hazard(app.lan_in_flight.get())" in guard,
         "a lifecycle call in flight does not guard the document")
    need("crate::lan::lan_lock_hazard(" in guard,
         "an unpersisted LAN lock does not guard the document")
    need("pub fn unload_hazard(" in lan, "the precedence rule is not in one pure place")
    hazard = lan.split("pub fn unload_hazard(", 1)[-1].split("\n}", 1)[0]
    need("call.or(lock).or(storage)" in hazard,
         "the guard can name a milder hazard than the true one")
    need("pub const LAN_CALL_IN_FLIGHT" in lan, "the in-flight hazard is unnamed")
    # A refused record whose deletion the store also refuses comes back on the next
    # refresh, so the page may not claim it was dropped.
    need("pub const LAN_LOCK_RECORD_STUCK" in lan,
         "a record the store would not delete is reported as already dropped")
    need("storage.remove_item(LAN_UNKNOWN_SLOT).is_ok()" in ui,
         "the record's deletion result is assumed rather than read")
    need("pub const LAN_LOCK_UNPERSISTED" in lan, "the unpersisted lock is unnamed")
    need("app.lan_in_flight.set(true)" in view, "a sent verb is not marked in flight")
    need("app.lan_in_flight.set(false)" in view, "an answered verb stays in flight")

    # ---- one exit, wherever the lock is shown, from one implementation ----
    need("pub fn exit_owner(" in lan, "the exit has no ownership rule")
    need("crate::lan::exit_owner(" in ui, "the shell never decides who owns the exit")
    need("LanExitOwner::Card" in ui,
         "the shell can render a second exit next to the card's")
    need("pub(crate) fn exit_lan_unknown(" in view, "the exit read is not shared")
    need("crate::lan_ui::exit_lan_unknown(" in ui,
         "the shell notice does not use the one exit read")
    need("exit_lan_unknown(app, recorded, feedback)" in view,
         "the card does not use the one exit read")
    exits = [line for line in (ui + view).splitlines() if "正在刷新 status（唯一出口）" in line]
    need(len(exits) == 1, f"the exit read exists more than once: {exits}")

    # ---- the fixture: it must model the store the page really writes ----
    slot = re.search(r'pub const LAN_UNKNOWN_SLOT: &str = "([^"]+)";', lan)
    if slot is None:
        problems.append("the LAN lock slot is not a plain constant")
    else:
        need(f'LAN_UNKNOWN_SLOT = "{slot.group(1)}"' in fixture,
             "the fixture names another slot than the page writes")
    need("lan_call_delay: float = 0.0" in fixture,
         "the fixture cannot hold a lifecycle call open")
    need("if Api.lan_call_delay:" in fixture,
         "the fixture's delay is never applied")
    return problems


# Each mutant is a revert of one decision the fix makes. A source-contract check
# that survives its own revert proves nothing, so every mutant is required to be
# killed — by name, with the message it was expected to produce.
LAN_LOCK_MUTANTS = {
    "lock-not-restored-at-mount": (
        "lan_unknown: RwSignal::new(restored_lan.unknown.clone())", "lan_unknown: RwSignal::new(None)"),
    "record-without-baseline-persisted": (
        "let (state, reason) = unknown.baseline.as_ref()?;", "let (state, reason) = (String::new(), String::new());"),
    "known-refusal-restored-as-lock": ("is_unresolved_kind(record.kind.as_deref(), &record.stage)", "true"),
    "record-never-dropped-on-resolve": ("set_lan_unknown(app, None)", ""),
    "store-result-ignored": ("storage.set_item(LAN_UNKNOWN_SLOT, record).is_ok()", "storage.set_item(LAN_UNKNOWN_SLOT, record).is_ok() || true"),
    "no-call-hazard": ("crate::lan::lan_call_hazard(app.lan_in_flight.get())", "None"),
    "no-lock-hazard": ("crate::lan::lan_lock_hazard(&unknown, app.lan_unknown_persisted.get())", "None"),
    "milder-hazard-first": ("call.or(lock).or(storage)", "storage.or(lock).or(call)"),
    "second-exit-in-shell": ("if owner == crate::lan::LanExitOwner::Card { return view! {}.into_view(); }", ""),
    "call-not-marked-in-flight": ("app.lan_in_flight.set(true)", ""),
    "unversioned-record": ("pub const LAN_UNKNOWN_RECORD_SCHEMA: u32 = 1;", "pub const LAN_UNKNOWN_RECORD_SCHEMA: u32 = 0;"),
}


class LanUnknownLockPersistenceTest(unittest.TestCase):
    """The LAN unknown-outcome lock must outlive the document that set it.

    The lock used to live only in memory, so a refresh came back with both
    lifecycle verbs live again while the call it guards was still unanswered — a
    refresh was the way to get a second decision, which is exactly what
    `lan_outcome_unknown` exists to prevent. These checks pin the sides of the fix
    against each other without a browser: the pure codec, the shell that restores
    and persists it, the one exit, and the fixture the browser gate drives.
    """

    LAN = ROOT / "webui/src/lan.rs"
    UI = ROOT / "webui/src/ui.rs"
    VIEW = ROOT / "webui/src/lan_ui.rs"
    FIXTURE = ROOT / "tests/webui/browser_test.py"

    def sources(self):
        return (self.LAN.read_text(), self.UI.read_text(),
                self.VIEW.read_text(), self.FIXTURE.read_text())

    def test_the_contract_holds_the_lock_across_a_refresh(self):
        self.assertEqual(lan_lock_problems(*self.sources()), [])

    def test_every_reverted_decision_is_detected(self):
        lan, ui, view, fixture = self.sources()
        for name, (original, mutant) in LAN_LOCK_MUTANTS.items():
            with self.subTest(mutant=name):
                target = {"lan": lan, "ui": ui, "view": view}[
                    "ui" if original in ui else "view" if original in view else "lan"]
                self.assertIn(original, target, f"{name} no longer applies to the source")
                sources = {"ui" if original in ui else "view" if original in view else "lan": target}
                mutated = [lan, ui, view, fixture]
                index = {"lan": 0, "ui": 1, "view": 2}[next(iter(sources))]
                mutated[index] = target.replace(original, mutant, 1)
                self.assertTrue(
                    lan_lock_problems(*mutated),
                    f"{name} was not detected: the check passes on its own revert")


class LanReasonNoteContractTest(unittest.TestCase):
    """Every reason kind the view glosses must exist on the gateway's side.

    `REASON_NOTES` is the client's own commentary, so it can drift two ways: a
    note for a kind no gateway emits (an invented cause), or a gateway kind with
    no note while the page pretends it explained everything. The three kinds
    added for the residue / forwarding-baseline work are the newest ones and the
    ones a reader is most likely to meet in `需恢复`, so they are pinned here
    against `crates/loimi-core`. Lookup semantics and the "no note" answer stay
    in `webui/src/lan.rs`'s own unit tests.
    """

    LAN = ROOT / "webui/src/lan.rs"
    CORE = ROOT / "crates/loimi-core/src/lan"
    VIEW = ROOT / "webui/src/lan_ui.rs"

    NEW_KINDS = ("nat_residual", "nat_residual_locked")

    # The namespace forwarding record's own vocabulary, from
    # `crates/loimi-core/src/lan/forwarding.rs`. One record per network namespace
    # means these six kinds are what a record fault produces; the old per-slice
    # `forwarding_baseline` name is deliberately gone, because a note for a kind no
    # gateway emits is an invented cause.
    RECORD_KINDS = (
        "forwarding_foreign",
        "forwarding_legacy_baseline",
        "forwarding_state_unreadable",
        "forwarding_unreadable",
        "forwarding_write",
        "forwarding_readback",
        "forwarding_unavailable",
    )

    # B7's four words: one pair per namespace-scoped resource, each pair split by
    # *whose* the record is. The `_foreign` word is another slice **in this
    # namespace** (its holder can be stopped); the `_foreign_namespace` word is a
    # record that names another namespace or another boot (only the *path* can be
    # fixed); the `_state_no_namespace` word is a record that names no namespace at
    # all, so no namespace may claim it. Three remedies, six words, and the pages
    # must not merge any two of them.
    NAMESPACE_KINDS = (
        "forwarding_foreign_namespace",
        "source_validation_foreign_namespace",
        "forwarding_state_no_namespace",
        "source_validation_state_no_namespace",
    )

    # The default build's whole verdict is one `ip_forward` read plus this
    # instance's own `apply` claim, and it yields four words. They are pinned as a
    # group because their *distinction* is the point: `owned` and
    # `enabled_elsewhere` share the sysctl value `1`, `enabled_elsewhere` and
    # `disabled` share the state word `已停用`, and a single note for the group
    # would have to hedge exactly where the operator needs a decision.
    FORWARDING_KINDS = (
        "nat_forwarding_owned",
        "nat_forwarding_drift",
        "nat_forwarding_enabled_elsewhere",
        "nat_forwarding_disabled",
    )

    def table(self):
        """(declared length, prefixes, note per prefix) from the Rust literal."""
        source = self.LAN.read_text()
        literal = source.split("const REASON_NOTES: [(&str, &str); ", 1)[1]
        length = int(literal.split("]", 1)[0])
        entries = literal.split("= [", 1)[1].split("\n];", 1)[0]
        pairs = re.findall(r'\(\s*"([a-z0-9_]+)",\s*"([^"]*)"', entries)
        return length, [prefix for prefix, _ in pairs], dict(pairs)

    def test_the_declared_length_is_the_number_of_entries(self):
        length, prefixes, notes = self.table()
        self.assertEqual(length, len(prefixes),
                         "the array length literal must track the entries")
        self.assertEqual(len(notes), len(prefixes), "a duplicated prefix hides a lost note")
        self.assertTrue(all(prefix for prefix in prefixes))
        # A parse that silently found nothing would satisfy every check above
        # (`0 == 0`) and prove nothing: the table is the input of this whole class,
        # so an empty read is a failure of the test, not a pass.
        self.assertGreater(len(prefixes), 0, "the note table was not read at all")

    def test_the_residue_and_baseline_kinds_are_explained_separately(self):
        _, prefixes, notes = self.table()
        for kind in self.NEW_KINDS:
            self.assertIn(kind, prefixes, f"{kind} is emitted by the gateway but not explained")
        self.assertNotEqual(notes["nat_residual"], notes["nat_residual_locked"],
                            "residue this slice may release is not the locked case")
        self.assertNotIn("forwarding_baseline", prefixes,
                         "the per-slice baseline kind is gone: the record is per namespace")
        self.assertIn("需恢复", notes["nat_residual"])
        self.assertIn("last=", notes["nat_residual"],
                      "the stored-reason suffix is displayed, so the note must account for it")
        # `nat_residual` covers two observations, and the note must name both: the
        # table read (`nat_owned_table_present`) and the case where the table is
        # already gone and only the durable baseline is owed
        # (`forwarding_restore_pending`). A note naming only the table would say
        # "our table is still there" about the one shape with no table left.
        for source in ("nat_owned_table_present", "forwarding_restore_pending",
                       ".forwarding", "ip_forward", "0/1"):
            self.assertIn(source, notes["nat_residual"],
                          f"the residue note must name the {source} source it covers")
        self.assertIn("表可能已经不在", notes["nat_residual"],
                      "the baseline source is exactly the case with no table left")
        self.assertIn("旧原因", notes["nat_residual"],
                      "`last=` is the stored reason, not this observation")
        self.assertIn("不代表已恢复", notes["nat_residual"],
                      "needs-recovery is not a completed restore")
        # It is still not the locked note.
        self.assertNotEqual(notes["nat_residual"], notes["nat_residual_locked"])
        self.assertIn("零改动", notes["nat_residual_locked"])
        self.assertIn("租约锁", notes["nat_residual_locked"])
        # The residue note now names the *namespace record*, not the pre-global
        # per-slice file: one `ip_forward` per namespace means one record, and a
        # note pointing at `<lease_path>.forwarding` would send the operator to a
        # file this build refuses.
        self.assertIn("lan.forwarding_state_path", notes["nat_residual"])
        self.assertIn("每命名空间化身一份", notes["nat_residual"])
        # The record it names is the incarnation's, and the default name says so.
        self.assertIn("forwarding-<inode>-<cookie>.toml", notes["nat_residual"])
        self.assertNotIn("<lease_path>.forwarding", notes["nat_residual"])

    def test_the_namespace_record_kinds_are_explained_and_kept_apart(self):
        """The record's own vocabulary, one note per kind, named by core.

        The record moved from a per-slice `<lease_path>.forwarding` file to one
        file per network namespace (`lan.forwarding_state_path`), and its failures
        are named on the record's side: a foreign record, the pre-global file it
        refuses to adopt, an unreadable record, the sysctl itself, a failed write
        and a readback that disagreed. A slice that owns no nftables object at all
        still meets every one of them, so no note may read as a table fault.
        """
        _, prefixes, notes = self.table()
        for kind in self.RECORD_KINDS:
            with self.subTest(kind=kind):
                self.assertIn(kind, prefixes, f"{kind} is emitted but not explained")
                self.assertTrue(notes[kind], kind)
        # Seven kinds, seven notes: no pair may collapse. The nearest pair is
        # `forwarding_write` / `forwarding_readback` — a failed write and a readback
        # that disagreed are different debts, and one sentence for both would hide
        # which half failed.
        self.assertEqual(len({notes[kind] for kind in self.RECORD_KINDS}),
                         len(self.RECORD_KINDS), "two record kinds share one note")
        # The collision the record exists to expose. The note may not offer to
        # adopt, overwrite or restore another slice's pre-state.
        foreign = notes["forwarding_foreign"]
        for phrase in ("属于别的切片", "零 sysctl 写", "不接管", "owner"):
            self.assertIn(phrase, foreign)
        self.assertIn("lan.forwarding_state_path", foreign,
                      "the note names the namespace record, not the lease book")
        # The pre-global file is refused by name and is still readable evidence.
        legacy = notes["forwarding_legacy_baseline"]
        self.assertIn(".forwarding", legacy)
        self.assertIn("拒绝", legacy)
        self.assertIn("删除", legacy, "the operator's next step is to delete it")
        # An unreadable record is a debt, never an absence.
        unreadable = notes["forwarding_state_unreadable"]
        self.assertIn("需恢复", unreadable)
        self.assertIn("不猜", unreadable)
        self.assertIn("没有记录", unreadable,
                      '"cannot read" must not be read as "nothing recorded"')
        # The sysctl read failure is the one whose colon carries a read error.
        self.assertIn("ip_forward", notes["forwarding_unreadable"])
        self.assertIn("需恢复", notes["forwarding_unreadable"])

    def test_every_explained_kind_is_named_by_the_gateway(self):
        _, prefixes, _ = self.table()
        core = "\n".join(path.read_text() for path in sorted(self.CORE.glob("*.rs")))
        api = (ROOT / "crates/loimi/src/lan_api.rs").read_text()
        for prefix in prefixes:
            with self.subTest(kind=prefix):
                # The kind must *start a Rust string literal*, which is how the
                # gateway emits a wire reason: `"kind"`, `"kind: …"` or `"kind …"`.
                # A plain substring would accept an invented kind riding on a
                # longer word — `forwarding_baseline_clear` in `nat.rs` is exactly
                # that, and it is a rollback-problem key, never a wire kind. The
                # boundary is the same one `reason_note` applies to a wire reason
                # (`:` or ` ` after the kind), so both sides of the contract agree
                # on what "this kind exists" means.
                pattern = re.compile(r'"' + re.escape(prefix) + r'(?:"|:| )')
                self.assertTrue(pattern.search(core) or pattern.search(api),
                                f"the view explains {prefix}, which no gateway source names")

    def test_the_three_new_kinds_are_written_where_the_gateway_writes_them(self):
        service = (self.CORE / "service.rs").read_text()
        self.assertIn('"nat_residual_locked: {}: {}",', service,
                      "the locked reason is a prefix plus the lock's own kind and message")
        self.assertIn('"nat_residual: {}; last={stored_reason}"', service,
                      "the residue reason carries the stored reason as a suffix")
        # The record's kinds are not pinned to one file, for the same reason: the
        # protocol was extracted from `nat.rs` into `forwarding.rs`, so a filename
        # pin re-breaks on the next extraction while proving nothing extra. The
        # contract is that *some* gateway source names the kind the view explains,
        # and `test_every_explained_kind_is_named_by_the_gateway` already holds
        # every prefix to that rule. What is pinned here is that the record's kinds
        # really are the names it emits, and that the retired per-slice spelling is
        # gone from the gateway too — a view note is only "obsolete" if the wire
        # word is.
        lan = "\n".join(path.read_text() for path in sorted(self.CORE.glob("*.rs")))
        for kind in self.RECORD_KINDS:
            with self.subTest(kind=kind):
                pattern = re.compile(r'"' + re.escape(kind) + r'(?:"|:| )')
                self.assertTrue(pattern.search(lan), f"core emits {kind}")
        self.assertNotIn('with_kind("forwarding_baseline")', lan,
                         "the per-slice baseline kind was replaced by the record's own")

    def test_the_four_forwarding_kinds_are_explained_apart_and_named_by_core(self):
        """The default build's four words, and why one note for them would be wrong.

        `NoneNatBackend::status` decides on the pair (this instance applied,
        `ip_forward` reads `1`), so two words share `1` and two share the word
        `已停用`. A single gloss would have to say "forwarding is 1-or-not and
        maybe ours", which is the exact conflation the four words exist to
        prevent — and the operator's next action differs in each case: nothing
        (`owned`), release (`drift`), leave the other tool's switch alone
        (`enabled_elsewhere`), or nothing yet (`disabled`).
        """
        backend = (self.CORE / "backend.rs").read_text()
        # The four literals are the mangled tuple, so the note table is pinned to
        # the *decision* at the same time as to the names.
        for state, kind in (("true, true", "owned"), ("true, false", "drift"),
                            ("false, true", "enabled_elsewhere"),
                            ("false, false", "disabled")):
            with self.subTest(kind=kind):
                self.assertIn(f'({state}) => ("', backend)
                self.assertIn(f'"nat_forwarding_{kind}"', backend)
        _, prefixes, notes = self.table()
        for kind in self.FORWARDING_KINDS:
            self.assertIn(kind, prefixes,
                          f"{kind} is emitted by the default backend but not explained")
            self.assertIn("ip_forward", notes[kind],
                          f"the {kind} note must name the sysctl it reads")
        # Four words, four notes: no pair may collapse.
        self.assertEqual(len({notes[kind] for kind in self.FORWARDING_KINDS}), 4,
                         "two of the four forwarding words share one note")
        # `owned` is not "this gateway set the switch": `ip_forward` is
        # machine-global, and core keeps `owned = false` in all four branches.
        self.assertIn("owned 仍为 false", notes["nat_forwarding_owned"])
        self.assertIn("机器全局", notes["nat_forwarding_owned"])
        # `1` that is someone else's is not `0` that is nobody's, and the note may
        # not offer to turn off a switch this gateway never wrote.
        self.assertIn("不归本实例", notes["nat_forwarding_enabled_elsewhere"])
        # Restoring forwarding is the *namespace record's* job. A note pointing at
        # `<lease_path>.forwarding` would name the pre-global shape this build
        # refuses, so the record path is what it must name.
        self.assertIn("lan.forwarding_state_path",
                      notes["nat_forwarding_enabled_elsewhere"])
        self.assertIn("一个字节也不写",
                      notes["nat_forwarding_enabled_elsewhere"])
        self.assertNotIn("<lease_path>.forwarding",
                         notes["nat_forwarding_enabled_elsewhere"])
        # The off switch with no debt is the clean shape, not a failure.
        self.assertIn("干净状态", notes["nat_forwarding_disabled"])
        # Drift is the only one of the four that is recovery, and needs-recovery
        # is a debt rather than a completed restore or a retry that will work.
        self.assertIn("需恢复", notes["nat_forwarding_drift"])
        self.assertIn("不代表已恢复", notes["nat_forwarding_drift"])
        self.assertNotIn("需恢复", notes["nat_forwarding_owned"])
        # Forwarding is not rewriting: the default backend owns no table at all.
        self.assertIn("不改写", notes["nat_forwarding_owned"])

    def test_the_nat_card_states_that_it_has_no_note_for_an_unknown_kind(self):
        """The NAT reason is a second wire field, and it may be unexplained too.

        The lifecycle card already says "本视图没有该原因类别的说明" when
        `reason_note` answers `None`. The NAT card carries its own `reason`, and a
        reader who scrolls to it must be able to tell a missing gloss from a
        missing reason — so the fallback is rendered there as well, under its own
        id, and only when the reason is present to be shown verbatim.
        """
        view = self.VIEW.read_text()
        card = view.split("fn Nat(", 1)[1].split("#[component]", 1)[0]
        self.assertIn("reason_note(&reason)", card,
                      "the NAT card must explain its own reason, not its own kind")
        self.assertIn("lan-nat-reason-note", card)
        self.assertIn("lan-nat-reason-unknown", card)
        self.assertIn("本视图没有该原因类别的说明", card,
                      "the NAT card has the same honest fallback as the lifecycle card")
        self.assertIn("!reason.is_empty()", card,
                      "an empty reason is not a kind the view failed to explain")
        # Two cards, two paragraphs, two ids: a shared id would make an IDREF
        # resolve to whichever sighting rendered first.
        ids = re.findall(r'id="(lan-(?:nat-)?reason-[a-z]+)"', view)
        self.assertEqual(len(ids), len(set(ids)), "the two reason notes share one id")

    def test_the_residue_note_covers_all_three_sources_the_gateway_emits(self):
        """`nat_residual` is one kind with two writers, so the note has two sources.

        `crates/loimi-core/src/lan/service.rs` writes the kind in two shapes: the
        table/readback observation (`nat_residual: <NatStatus reason>; last=…`) and
        the durable baseline it can only get from the record
        (`nat_residual: forwarding_restore_pending; last=…`). A view note that
        named only the first would describe the second — the one where the table
        read sees nothing — as "our table is still there". This pins the note to
        both literals instead of to prose about them.
        """
        service = (self.CORE / "service.rs").read_text()
        _, _, notes = self.table()
        note = notes["nat_residual"]
        self.assertIn('"nat_residual: {}; last={stored_reason}"', service)
        self.assertIn('"nat_residual: forwarding_restore_pending; last={stored_reason}"', service,
                      "the baseline source is emitted by the service, not invented by the view")
        # Which observation produced the word is the reason after the colon, so the
        # note's job is to say what each of those two looks like on screen.
        self.assertIn("nat_owned_table_present", note)
        self.assertIn("forwarding_restore_pending", note)
        # And the baseline source is precisely the one whose table is already gone.
        self.assertIn("表可能已经不在", note)
        # The **third** source is the reverse-path record, which is a different
        # namespace-global resource from `ip_forward`. Folding it into the
        # forwarding debt would name the wrong sysctl to the operator, so the note
        # has to name it and say why it stays separate.
        self.assertIn('"nat_residual: source_validation_pending; last={stored_reason}"',
                      service, "the reverse-path debt is the service's own reason string")
        self.assertIn("source_validation_pending", note)
        self.assertIn("rp_filter", note)
        self.assertIn("报错一个 sysctl", note)
        # Three debts can be owed at once, and then the colon quotes the first of
        # them (`status` falls back in order). The note has to say so, or a reader
        # would read the colon as arbitrary.
        self.assertIn("三者可能同时成立", note)
        # The first source is not only "an owned table": a table without our chain
        # (`nat_foreign_table_present`) also reports `nat_residual` while the table
        # is someone else's. A note that called every table in this branch ours
        # would invite the operator to delete a live gateway's table.
        self.assertIn("nat_foreign_table_present", (self.CORE / "nat.rs").read_text())
        self.assertIn("他人所有", note)
        self.assertIn("不能当自己的删", note)
        # `last=` is the stored reason; it may name a fact this read cannot see, so
        # the note may not present it as part of the observation.
        self.assertIn("last=", note)
        self.assertIn("旧原因", note)
        self.assertIn("本轮观测", note)
        # `需恢复` states a debt, not a recovery, and not a retry that will work.
        self.assertIn("不代表已恢复", note)

    def test_the_namespace_kinds_are_pinned_to_the_constants_core_refuses_with(self):
        """B7's four words exist on core's side, as constants, one per file.

        A note for a kind no gateway emits is an invented cause, and the reverse —
        a gateway word with no note — leaves the operator with a raw kind in
        `需恢复`. So each word is pinned to the constant that produces it, and to
        the module it lives in: the forwarding pair in `forwarding.rs`, the
        reverse-path pair in `source_validation.rs`.
        """
        _, prefixes, notes = self.table()
        for kind, source in (
            ("forwarding_foreign_namespace", "forwarding.rs"),
            ("forwarding_state_no_namespace", "forwarding.rs"),
            ("source_validation_foreign_namespace", "source_validation.rs"),
            ("source_validation_state_no_namespace", "source_validation.rs"),
        ):
            with self.subTest(kind=kind):
                self.assertIn(kind, prefixes, f"{kind} is emitted by the gateway but not explained")
                self.assertTrue(notes[kind], kind)
                # The word starts a Rust string literal in its own module: that is
                # how core names a wire kind, and it is the same boundary the view
                # applies when it looks a kind up.
                text = (self.CORE / source).read_text()
                self.assertRegex(text, r'"' + re.escape(kind) + r'"',
                                 f"{source} does not name {kind}")
                # 需恢复, and never a completed restore: each of the four leaves a
                # real debt or a real collision for the operator.
                self.assertIn("需恢复", notes[kind])
                self.assertIn("不代表已恢复", notes[kind])
                self.assertIn("零 sysctl 写", notes[kind],
                              "all four refuse before the first sysctl write")

    def test_the_namespace_word_is_not_the_cross_slice_word(self):
        """Two collisions, two remedies — and the notes may not merge them."""
        _, _, notes = self.table()
        for cross_slice, across_namespaces in (
            ("forwarding_foreign", "forwarding_foreign_namespace"),
            ("source_validation_foreign", "source_validation_foreign_namespace"),
        ):
            with self.subTest(pair=cross_slice):
                self.assertNotEqual(notes[cross_slice], notes[across_namespaces],
                                    "one note for two remedies mislabels one of them")
                self.assertIn("属于别的切片", notes[cross_slice])
                self.assertIn("另一个网络命名空间", notes[across_namespaces])
                # The namespace note names the identity a reader has to compare and
                # the key that moves the record, because "another namespace" alone
                # is unactionable.
                self.assertIn("netns_id", notes[across_namespaces])
                self.assertIn("boot_id", notes[across_namespaces])
                self.assertIn("lan.forwarding_state_path", notes[across_namespaces])
        # The no-namespace word is neither of the other two: nothing in the file
        # names a namespace incarnation, so no incarnation can claim it, and the
        # next step is the file's deletion rather than a search for its holder.
        absent = notes["forwarding_state_no_namespace"]
        self.assertIn("没有任何命名空间能证明", absent)
        self.assertIn("删除", absent)
        self.assertNotEqual(absent, notes["forwarding_state_unreadable"])
        self.assertNotEqual(absent, notes["forwarding_foreign_namespace"])

    # The incarnation cookie: `SO_NETNS_COOKIE`, `net->net_cookie`, spelled as
    # decimal text. Written as one literal because it appears in the record field,
    # the record *name* and the refusal's own wording.
    COOKIE = "netns_cookie"

    def test_the_namespace_identity_is_three_dimensions_and_the_notes_name_all_three(self):
        """B8: an nsfs inode is reused *inside one boot*, so the pair was not an identity.

        `(netns_id, boot_id)` was B7's claim and it was measured false: nsfs inode
        numbers come from a low counter and are handed back when a namespace dies,
        so a second `unshare -n` reported the same inode with a different cookie.
        `/run` outlives the namespace, so the dead incarnation's record sat exactly
        at the live one's default path and was adopted. The third dimension is the
        kernel's own per-namespace incarnation number, and the pages that explain a
        refusal have to name it — a note that still says "netns_id and boot_id"
        would describe the identity B8 refuted.
        """
        _, _, notes = self.table()
        across = (
            "forwarding_foreign_namespace",
            "source_validation_foreign_namespace",
        )
        for kind in across:
            with self.subTest(kind=kind):
                note = notes[kind]
                for dimension in ("netns_id", "boot_id", self.COOKIE):
                    self.assertIn(dimension, note,
                                  f"{kind} must name every dimension of the identity")
                # The refusal's own reading order, because it is the order a
                # reader compares: inode, then boot, then cookie.
                self.assertLess(note.index("netns_id"), note.index(self.COOKIE))
                # Two incarnations of one inode are named as the case, not just
                # "another boot": that is the measured reuse B8 closed.
                self.assertIn("同一次启动", note,
                              "the reused-inode case is the one B7 could not see")
                # The remedy is still the path, and the record is still evidence.
                self.assertIn("lan.forwarding_state_path", note)
                self.assertIn("绝不接管", note)
        # The default *name* carries both numbers: that is what makes two
        # incarnations two paths rather than one path and a refusal. Each half
        # names its *own* record — the reverse-path file is the derived one.
        self.assertIn("forwarding-<inode>-<cookie>.toml",
                      notes["forwarding_foreign_namespace"])
        self.assertIn("source-validation-<inode>-<cookie>.toml",
                      notes["source_validation_foreign_namespace"])
        # The no-namespace side names the third field too, and it is the one that
        # tells the operator *which* part of a v2 record is missing.
        for kind in ("forwarding_state_no_namespace",
                     "source_validation_state_no_namespace"):
            with self.subTest(kind=kind):
                note = notes[kind]
                self.assertIn(self.COOKIE, note)
                self.assertIn("三元组", note,
                              "the identity is a triple, not the B7 pair")
                # The upgrade path: read it, delete it, correct the sysctl, start.
                for step in ("先读", "删除", "start"):
                    self.assertIn(step, note,
                                  f"{kind} must give the upgrade step '{step}'")
            self.assertNotIn("只有配上 boot_id 才能唯一", notes[kind],
                             "the B7-only uniqueness claim was measured false")
        # A cookie that cannot be read is a *host* fact with no two-dimension
        # fallback; no note here may offer to fall back to the pair.
        for kind in across + ("forwarding_state_no_namespace",
                              "source_validation_state_no_namespace"):
            self.assertNotIn("回退到 netns_id 与 boot_id", notes[kind], kind)

    def test_a_v2_record_is_refused_by_name_and_the_note_gives_the_upgrade(self):
        """The upgrade path is a refusal plus an instruction sheet, not an adoption.

        A v2 record (B7's shape: `netns_id` + `boot_id`, no cookie) parses, and it
        is real evidence of a pre-state. It is refused because the only namespace
        that could claim it is the one that happens to hold that inode now — which
        may be a *different* incarnation. The note therefore may not say "adopt" or
        "migrate"; it says read, delete, correct the sysctl, start.
        """
        forwarding = (self.CORE / "forwarding.rs").read_text()
        source = (self.CORE / "source_validation.rs").read_text()
        # The gateway's own text names the safe order, and core is where it is
        # decided — the note only has to agree with it.
        for text, label in ((forwarding, "forwarding.rs"), (source, "source_validation.rs")):
            with self.subTest(file=label):
                self.assertIn("version 2 cannot tell", text)
                self.assertIn("Safe upgrade, in this order", text)
                for step in ("read this file first", "delete it", "start again"):
                    self.assertIn(step, text)
                # A record of another version is a *codec* refusal, so the nested
                # lookup is what explains it on the page.
                self.assertIn(self.COOKIE, text)
        _, _, notes = self.table()
        for kind in ("forwarding_state_no_namespace",
                     "source_validation_state_no_namespace"):
            with self.subTest(kind=kind):
                note = notes[kind]
                # Both old shapes are named, and neither is called placeable.
                self.assertIn("v1", note)
                self.assertIn("v2", note)
                self.assertIn("3", note, "the current schema version is named")
                for forbidden in ("直接接管", "迁移", "认领它"):
                    self.assertNotIn(forbidden, note)
        # The record's field set, as the gateway writes it: a note that named a
        # field the record does not carry would be an invented cause.
        self.assertIn("pub netns_cookie: Option<String>", forwarding)
        self.assertIn("pub netns_cookie: Option<String>", source)
        self.assertIn("pub const SCHEMA_VERSION: u32 = 3;", forwarding)
        self.assertIn("pub const SCHEMA_VERSION: u32 = 3;", source)

    def test_the_namespace_kinds_reach_the_screen_through_a_nested_reason_too(self):
        """One of the four never arrives as a top-level kind.

        A record with no namespace identity is a codec-level failure, so core
        raises it through `forwarding_state` / `source_validation_state` and the
        wire text nests the specific word inside the message. The card therefore
        needs a second lookup, and it must be wired *and* rendered: a helper no
        card calls would explain nothing.
        """
        lan = self.LAN.read_text()
        helper = lan.split("pub fn nested_reason_note(", 1)[1].split("\n}\n", 1)[0]
        # It scans after the first colon only, and never the stored reason.
        self.assertIn('reason.split_once(\':\')', helper)
        self.assertIn('split("last=")', helper,
                      "everything after `last=` is the previous observation's fact")
        view = self.VIEW.read_text()
        # Both cards that carry a reason render the nested gloss, under their own id.
        self.assertIn("nested_reason_note(&reason)", view)
        self.assertIn('id="lan-reason-nested-note"', view)
        self.assertIn('id="lan-nat-reason-nested-note"', view)
        # And the paragraph says *which* nested kind it is explaining, so a reader
        # can check it against the raw reason beside it.
        # Three reasons can nest a word — the lifecycle one, the NAT one and the
        # reverse-path one — and each paragraph names the kind it glosses, so a
        # reader can check it against the raw text beside it.
        self.assertEqual(view.count("原因文本里嵌套的具名类别"), 3,
                         "each nested gloss names the kind it glosses")
        self.assertIn('id="lan-nat-source-nested-note"', view,
                      "the reverse-path reason nests a word of its own")
        # The fixture serves the word the way core nests it, so the browser gate can
        # find it: a fixture that only served bare kinds would never exercise this.
        fixture = (ROOT / "tests/webui/browser_test.py").read_text()
        self.assertIn("forwarding_state_no_namespace", fixture)
        self.assertIn("source_validation_state_no_namespace", fixture)

    def test_the_lookup_requires_a_kind_boundary_and_unknown_kinds_get_no_note(self):
        source = self.LAN.read_text()
        lookup = source.split("pub fn reason_note(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("kind_boundary(reason, prefix)", lookup)
        # The boundary rule is one function, shared with the nested lookup, so a
        # longer kind that merely starts with a known one never matches on either
        # path.
        boundary = source.split("fn kind_boundary(", 1)[1].split("\n}\n", 1)[0]
        self.assertIn("starts_with(':') || rest.starts_with(' ')", boundary,
                      "a longer kind that merely starts with a known one must not match")
        self.assertIn("reason == kind", boundary,
                      "the bare kind is the third shape a wire reason takes")
        self.assertIn("if reason.is_empty()", lookup)
        _, prefixes, _ = self.table()
        self.assertNotIn("lan_frobnicate", prefixes)
        # The view prints the raw reason and says it has no gloss; it never renders
        # an empty note as if the gap were an explanation.
        view = self.VIEW.read_text()
        self.assertIn("本视图没有该原因类别的说明", view)
        self.assertIn("reason_note(&reason)", view)


def record_refusal_problems(lan: str, view: str, core_refusal: str,
                            forwarding: str, source_validation: str,
                            api: str) -> list[str]:
    """Everything that would hide a record refusal's named action from the page.

    The five record refusals are one class (`RECORD_REFUSALS` in core): a readable
    record is in the way, the gateway wrote **nothing**, and the repair is a named
    action on a named file. The API wires the table and the CLI prints it; the
    failure notice is the surface an operator meets them on, so it has to carry
    `operator_action` and `operator_action_note` too — a bare `409` would say "the
    gateway refused" about a file the operator can fix.

    A function over *text* so the same rule runs against a mutant: a check that
    survives its own revert proves nothing.
    """
    problems: list[str] = []

    def need(condition: bool, message: str) -> None:
        if not condition:
            problems.append(message)

    # ---- the words are core's, not the page's invention ----
    for constant, word in (("REPAIR_STATE_PATH", "repair_state_path"),
                           ("DELETE_STALE_RECORD", "delete_stale_record"),
                           ("DELETE_LEGACY_BASELINE", "delete_legacy_baseline")):
        need(f'pub const {constant}: &str = "{word}";' in core_refusal,
             f"core does not declare {constant} as {word}")
        need(f'pub const {constant}: &str = "{word}";' in lan,
             f"the page cannot recognise the word {constant} publishes")
    need("pub const NAMESPACE_KINDS: [&str; 4]" in lan,
         "the page does not pin the four namespace words core exports")
    need("pub const NAMESPACE_KINDS: [&str; 4]" in core_refusal,
         "core no longer exports NAMESPACE_KINDS")
    need("pub const LEGACY_BASELINE_KIND: &str =" in lan,
         "the fifth (non-namespace) row is not named")
    # Three actions, three labels: one label for two remedies sends one of the two
    # operators to the wrong file, and a missing arm leaves a published action
    # unglossed.
    labels = lan.split("pub fn record_operator_action_label(", 1)[1].split("\n}\n", 1)[0]
    arms = dict(re.findall(
        r"(REPAIR_STATE_PATH|DELETE_STALE_RECORD|DELETE_LEGACY_BASELINE) => Some\("
        r'"([^"]*)"\)', labels))
    need(set(arms) == {"REPAIR_STATE_PATH", "DELETE_STALE_RECORD", "DELETE_LEGACY_BASELINE"},
         f"a published action has no label arm: {sorted(arms)}")
    need(len(set(arms.values())) == len(arms) and len(arms) == 3,
         f"two actions share one label: {sorted(arms.items())}")

    # The page's four words must be the four constants core's array names, and the
    # resolution is by *constant*, not by substring: a rename in core has to fail
    # here instead of silently turning four explained refusals into raw words.
    array = core_refusal.split("pub const NAMESPACE_KINDS: [&str; 4] = [", 1)[1].split("]", 1)[0]
    entries = [entry.strip() for entry in array.split(",") if entry.strip()]
    need(len(entries) == 4, f"core's array has {len(entries)} entries")
    resolved = []
    for entry in entries:
        module, _, name = entry.partition("::")
        text = {"forwarding": forwarding, "source_validation": source_validation}.get(module)
        need(text is not None, f"unexpected module in NAMESPACE_KINDS: {entry}")
        if text is None:
            continue
        _, _, literal = text.partition(f"pub const {name}: &str = ")
        resolved.append(literal.split(";", 1)[0].strip().strip('"'))
    view_array = lan.split("pub const NAMESPACE_KINDS: [&str; 4] = [", 1)[1].split("]", 1)[0]
    view_words = re.findall(r'"([a-z0-9_]+)"', view_array)
    need(view_words == resolved,
         f"the page's namespace words are not core's: {view_words} != {resolved}")

    # ---- the classification is the table's, not a prefix rule of the page's ----
    need("pub fn operator_action_family(action: &str) -> OperatorActionFamily" in lan,
         "the page has no family rule for the two operator actions")
    family = lan.split("pub fn operator_action_family(", 1)[1].split("\n}", 1)[0]
    need("if action == LAN_OPERATOR_ACTION" in family,
         "the lifecycle word must be matched by identity, not by prefix")
    need("REPAIR_STATE_PATH | DELETE_STALE_RECORD | DELETE_LEGACY_BASELINE" in family,
         "the three record actions are not the record family")
    # A prefix rule is exactly what core's `refusal_facts` refuses: a lookalike kind
    # is not classified. The page's rule must say the same thing.
    for forbidden in ("starts_with(", "contains("):
        need(forbidden not in family,
             f"the family rule must be object identity, not {forbidden}")

    # ---- the refusal is read from the envelope, both halves ----
    need("pub fn record_refusal(failure: &ApiFailure) -> Option<RecordRefusal>" in lan,
         "the page never reads a record refusal from the envelope")
    reader = lan.split("pub fn record_refusal(", 1)[1].split("\n}\n", 1)[0]
    need("details.operator_action.as_deref()" in reader, reader)
    need("details.operator_action_note.as_deref()" in reader,
         "a refusal is accepted without the note that explains it")
    need("note.trim().is_empty()" in reader,
         "a blank note must not stand in for the gateway's explanation")
    need("record_refusal_family_label(envelope.kind.as_deref()?)?" in reader
         and "OperatorActionFamily::LifecycleRestart" in reader,
         "require a classified record kind and exclude the lifecycle restart")
    need("failure.status" not in reader,
         "the reader must key on `details`, not on the HTTP status: 409 is also "
         "`lifecycle_busy`, which *is* a process restart")

    # ---- the notice renders the action, the note and the boundary ----
    notice = view.split("fn LanFailure(", 1)[1].split("#[component]", 1)[0]
    need("record_refusal(&error)" in notice, "the failure notice does not read the refusal")
    need('id="lan-record-refusal"' in notice, "the refusal has no evidence list of its own")
    need("运维动作（网关公布）" in notice, "the notice never labels the action")
    need("refusal.action_row()" in notice,
         "the notice must print the gateway's own word beside the page's label")
    need('id="lan-record-refusal-note"' in notice,
         "the gateway's note is not rendered verbatim")
    need("crate::lan::RECORD_ACTION_IS_NOT_A_RESTART" in notice,
         "the notice never says this action is not the lifecycle restart")
    # The heading must not read "无法完成观察" over a refusal: the read answered.
    need("记录拒绝：网关零写" in notice,
         "the notice titles a record refusal as an uncompleted observation")
    need('id=title_id' in notice or 'id="lan-record-refusal-title"' in notice,
         "the refusal heading has no id, so a check cannot read this notice's title")
    need('id="lan-record-refusal-unknown-action"' in notice,
         "an action this slice does not publish has no honest fallback")
    need("!refusal.action_is_known()" in notice,
         "the fallback must be conditional on not knowing the word")
    # The action is evidence, never a control: none of the three actions can be
    # carried out by a browser with no privileged channel to those files.
    for forbidden in ("lan-record-repair", "lan-record-delete", "lan-record-action"):
        need(forbidden not in notice, f"the notice offers a control it cannot honour: {forbidden}")

    # ---- the single live region carries the action on the verb path too ----
    need("fn refusal_sentence(error: &ApiFailure) -> String" in view,
         "the verb-refusal path does not extend the sentence with the record action")
    need("feedback.set(Some(failure_sentence(&failure)));" not in view,
         "a bare failure sentence would drop the action on the verb path")
    need(view.count("refusal_sentence(&failure)") >= 2,
         "every failure path that can meet a record refusal must carry it")

    # ---- the API is still the one that reads the table ----
    need("refusal_facts(" in api,
         "the API no longer reads core's classification table")
    return problems


# One revert per decision the record-refusal contract makes. Each entry names the
# file it applies to, so the same rule can be run against a single mutated source.
RECORD_REFUSAL_MUTANTS = {
    "page-invents-the-action-word": (
        "lan", 'pub const REPAIR_STATE_PATH: &str = "repair_state_path";',
        'pub const REPAIR_STATE_PATH: &str = "fix_it";'),
    "page-renames-the-delete-word": (
        "lan", 'pub const DELETE_STALE_RECORD: &str = "delete_stale_record";',
        'pub const DELETE_STALE_RECORD: &str = "delete_record";'),
    "page-merges-the-two-file-labels": (
        "lan", 'DELETE_STALE_RECORD => Some("删除陈旧记录（delete_stale_record）"),',
        'REPAIR_STATE_PATH => Some("修记录路径（repair_state_path）"),'),
    "page-accepts-an-action-without-its-note": (
        "lan", "if note.trim().is_empty() {\n        return None;\n    }", ""),
    "page-matches-the-lifecycle-word-by-prefix": (
        "lan", "if action == LAN_OPERATOR_ACTION {",
        'if action.starts_with("restart") {'),
    "page-flattens-the-family-to-one-action": (
        "lan", "REPAIR_STATE_PATH | DELETE_STALE_RECORD | DELETE_LEGACY_BASELINE",
        "REPAIR_STATE_PATH"),
    "page-keys-the-refusal-on-the-status-code": (
        "lan", "let details = envelope.details.as_ref()?;",
        "if failure.status != Some(409) {\n        return None;\n    }\n    "
        "let details = envelope.details.as_ref()?;"),
    "notice-titles-a-refusal-as-a-failed-read": (
        "view", '"记录拒绝：网关零写，修法是具名文件上的具名动作"',
        '"无法完成观察"'),
    "notice-renders-no-action-row": (
        "view", '<Row label="运维动作（网关公布）" value=refusal.action_row()/>', ""),
    "notice-drops-the-gateway-note": (
        "view", 'id="lan-record-refusal-note"', 'id="lan-record-refusal-gloss"'),
    "notice-offers-a-control-it-cannot-carry-out": (
        "view", '<Row label="运维动作（网关公布）" value=refusal.action_row()/>',
        '<button class="button primary" id="lan-record-delete">"删除"</button>'),
    "notice-claims-every-word-is-known": (
        "view", "(!refusal.action_is_known()).then(|| view! {", "(true).then(|| view! {"),
    "verb-refusal-drops-the-action": (
        "view", "feedback.set(Some(refusal_sentence(&failure)));",
        "feedback.set(Some(failure_sentence(&failure)));"),
    "page-declares-a-foreign-namespace-word": (
        "lan", '"forwarding_foreign_namespace",', '"forwarding_foreign",'),
}


class RecordRefusalActionTest(unittest.TestCase):
    """m-F: a record refusal names an action, and the page has to carry it.

    The five record refusals used to fall into core's generic fallback, so the
    operator read "this gateway is broken" over a readable record that nothing had
    written to. Core now classifies them as `409` with an `operator_action` and a
    note, and `NAMESPACE_KINDS` exports four of the five words so each surface can
    assert it explains every one. The API and CLI already carried them; the WebUI
    failure notice did not, which left the one surface an operator meets them on
    saying only "网关返回 409".
    """

    LAN = ROOT / "webui/src/lan.rs"
    VIEW = ROOT / "webui/src/lan_ui.rs"
    REFUSAL = ROOT / "crates/loimi-core/src/lan/refusal.rs"
    FORWARDING = ROOT / "crates/loimi-core/src/lan/forwarding.rs"
    SOURCE = ROOT / "crates/loimi-core/src/lan/source_validation.rs"
    API = ROOT / "crates/loimi/src/api.rs"

    def sources(self):
        return (self.LAN.read_text(), self.VIEW.read_text(), self.REFUSAL.read_text(),
                self.FORWARDING.read_text(), self.SOURCE.read_text(), self.API.read_text())

    def test_the_notice_carries_the_record_actions_the_api_publishes(self):
        self.assertEqual(record_refusal_problems(*self.sources()), [])

    def test_the_three_actions_are_the_ones_core_declares(self):
        core = self.REFUSAL.read_text()
        lan = self.LAN.read_text()
        # One word, one constant, in core and in the page: the page does not own
        # this vocabulary, it recognises it.
        for constant, word in (("REPAIR_STATE_PATH", "repair_state_path"),
                               ("DELETE_STALE_RECORD", "delete_stale_record"),
                               ("DELETE_LEGACY_BASELINE", "delete_legacy_baseline")):
            with self.subTest(constant=constant):
                self.assertIn(f'pub const {constant}: &str = "{word}";', core)
                self.assertIn(f'pub const {constant}: &str = "{word}";', lan)
                self.assertNotEqual(word, "restart_process")

    def test_every_classified_row_is_a_409_with_an_action_and_a_note(self):
        core = self.REFUSAL.read_text()
        table = core.split("pub const RECORD_REFUSALS: &[RefusalFacts] = &[", 1)[1] \
            .split("\n];", 1)[0]
        rows = []
        for row in table.split("RefusalFacts {")[1:]:
            kind = re.search(r"kind: ([A-Za-z_:]+),", row)
            status = re.search(r"http_status: (\d+),", row)
            action = re.search(r"operator_action: ([A-Z_]+),", row)
            note = re.search(r'operator_action_note: "([^"]+)"', row, re.S)
            self.assertIsNotNone(kind, row[:120])
            self.assertIsNotNone(status, row[:120])
            self.assertIsNotNone(action, row[:120])
            self.assertIsNotNone(note, row[:120])
            rows.append((kind.group(1), status.group(1), action.group(1), note.group(1)))
        self.assertEqual(len(rows), 5, "five record refusals, no others")
        actions = set()
        for kind, status, action, note in rows:
            with self.subTest(kind=kind):
                self.assertEqual(status, "409", "a readable record in the way is a conflict")
                self.assertNotEqual(action, "restart_process",
                                    "a restart leaves the stale file where it is")
                self.assertGreater(len(note), 40, "the note explains the action")
                actions.add(action)
        self.assertEqual(actions, {"REPAIR_STATE_PATH", "DELETE_STALE_RECORD",
                                   "DELETE_LEGACY_BASELINE"})
        # The page glosses exactly those three constants and no others: a fourth
        # label would be an action core never declared.
        lan = self.LAN.read_text()
        labels = re.findall(r"(?:REPAIR_STATE_PATH|DELETE_STALE_RECORD|"
                            r"DELETE_LEGACY_BASELINE) => Some\(", lan)
        self.assertEqual(len(labels), 3)

    def test_the_table_and_the_exported_words_stay_one_class(self):
        core = self.REFUSAL.read_text()
        self.assertIn("RECORD_REFUSALS.len()", core)
        self.assertIn("NAMESPACE_KINDS.len() + 1", core)
        self.assertIn("pub const RECORD_REFUSALS: &[RefusalFacts]", core)
        for row in ("REPAIR_STATE_PATH", "DELETE_STALE_RECORD", "DELETE_LEGACY_BASELINE"):
            self.assertIn(f"operator_action: {row},", core)
        # The API only wires the table; it must not re-spell a word. Its own test
        # module *asserts* the literal values (that is what pins the wiring), so
        # the re-spelling rule is checked on the production half only.
        api = self.API.read_text().split("#[cfg(test)]", 1)[0]
        self.assertIn("loimi_core::lan::refusal_facts(", api,
                      "the API reads the classification table")
        for literal in ('"repair_state_path"', '"delete_stale_record"',
                        '"delete_legacy_baseline"'):
            self.assertNotIn(literal, api, "the API must not spell a classified word")
        # And the wiring needs both halves: a table that named a status but no
        # action would classify the refusal without giving the operator the exit.
        self.assertIn('"operator_action": facts.operator_action', api)
        self.assertIn('"operator_action_note": facts.operator_action_note', api)

    def test_the_page_never_offers_a_control_for_these_actions(self):
        """Three file actions, and this browser has a channel to none of them."""
        view = self.VIEW.read_text()
        notice = view.split("fn LanFailure(", 1)[1].split("#[component]", 1)[0]
        for forbidden in ("lan-record-delete", "lan-record-repair", "lan-record-restart"):
            self.assertNotIn(forbidden, notice)
        self.assertIn("RECORD_ACTION_IS_NOT_A_RESTART", notice)

    def test_every_reverted_decision_is_detected(self):
        sources = dict(zip(("lan", "view", "core", "forwarding", "source", "api"),
                           self.sources()))
        for name, (target_name, original, mutant) in RECORD_REFUSAL_MUTANTS.items():
            with self.subTest(mutant=name):
                target = sources[target_name]
                self.assertIn(original, target, f"{name} no longer applies to the source")
                mutated = dict(sources)
                mutated[target_name] = target.replace(original, mutant, 1)
                self.assertTrue(
                    record_refusal_problems(mutated["lan"], mutated["view"],
                                            mutated["core"], mutated["forwarding"],
                                            mutated["source"], mutated["api"]),
                    f"{name} was not detected: the check passes on its own revert")


class ReportContractTest(unittest.TestCase):
    """The browser report must bind a run to its time, toolchain and bundle."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.dist = self.root / "dist"
        self.dist.mkdir()
        (self.dist / "index.html").write_text("<!doctype html>")
        (self.dist / "app.js").write_text("console.log(1)")
        (self.dist / "app_bg.wasm").write_bytes(b"\x00asm")
        (self.dist / ".trunk-lock").write_text("ignored")
        self.shot = self.root / "shot.png"
        self.shot.write_bytes(b"\x89PNG")

    def build(self, **overrides):
        fields = {
            "run_id": "20261209T013000Z-1a2b3c4d",
            "started_at": "2026-12-09T01:30:00+00:00",
            "finished_at": "2026-12-09T01:32:10+00:00",
            "browser": {"name": "firefox", "version": "164.0a1", "binary": "/opt/firefox-nightly/firefox",
                        "driver": "/usr/bin/geckodriver"},
            "selenium_version": "4.54.0",
            "dist": self.dist,
            "checks": ["unauthenticated route shows credential gate"],
            "screenshots": [self.shot],
        }
        fields.update(overrides)
        return report.build_report(root=self.root, **fields)

    def test_fresh_report_validates_and_binds_the_current_bundle(self):
        evidence = self.build()
        self.assertEqual(report.validate_report(evidence, self.dist, self.root), [])
        self.assertEqual(evidence["dist"], report.dist_binding(self.dist))
        self.assertNotIn(".trunk-lock", evidence["dist"]["files"])
        self.assertEqual(evidence["screenshots"], ["shot.png"])

    def test_the_build_lock_is_the_only_name_excluded_by_name(self):
        # The exclusion is a short named list, not a dotfile rule: a lock left
        # behind by a crashed build must not invalidate a report over the same
        # bundle, and nothing else in `dist/` may escape the binding.
        self.assertEqual(set(report.BUILD_LOCKS), {".trunk-lock"})

    def test_other_hidden_files_still_bind_because_they_are_shipped_bytes(self):
        # A dotfile prefix is not a shipping rule. `dist/` holds only the lock and
        # real artifacts, so any other dotfile there is a file the bundle ships or a
        # build product someone dropped in; leaving it unbound would let it change
        # after the run without failing the report.
        (self.dist / ".hidden-artifact").write_text("shipped")
        self.assertIn(".hidden-artifact", report.dist_binding(self.dist)["files"])

    def test_a_build_lock_that_changed_or_appeared_does_not_invalidate_the_bundle(self):
        # Trunk rewrites or recreates the lock on every build. The bundle's bytes are
        # what the run observed, so the report must survive the lock's lifetime.
        evidence = self.build()
        (self.dist / ".trunk-lock").write_text("relocked")
        (self.dist / ".trunk-lock").unlink()
        (self.dist / ".trunk-lock").write_bytes(b"")
        self.assertEqual(report.validate_report(evidence, self.dist, self.root), [])

    def test_a_nested_file_named_like_the_lock_still_binds(self):
        # Trunk writes its lock at the root of `dist/`. `rglob` reaches
        # subdirectories, so the exclusion must match the relative path, not the
        # basename: a file of the same name in a subdirectory is not trunk's lock
        # and must stay bound.
        nested = self.dist / "nested"
        nested.mkdir()
        (nested / ".trunk-lock").write_text("not the bundler's lock")
        files = report.dist_binding(self.dist)["files"]
        self.assertIn("nested/.trunk-lock", files)
        self.assertNotIn(".trunk-lock", files)

    def test_report_rejects_a_bundle_that_changed_after_the_run(self):
        evidence = self.build()
        (self.dist / "app.js").write_text("console.log(2)")
        problems = report.validate_report(evidence, self.dist, self.root)
        self.assertTrue(any("dist" in problem for problem in problems), problems)

    def test_report_requires_run_identity_and_toolchain_versions(self):
        for field, value in (("run_id", ""), ("run_id", "run-1"),
                             ("selenium_version", ""),
                             ("started_at", ""), ("finished_at", "not-a-time")):
            evidence = self.build(**{field: value})
            problems = report.validate_report(evidence, self.dist, self.root)
            self.assertTrue(problems, f"{field}={value!r} must be rejected")
        evidence = self.build(browser={"name": "firefox", "version": "", "binary": "/opt/firefox-nightly/firefox"})
        self.assertTrue(report.validate_report(evidence, self.dist, self.root))

    def test_report_rejects_missing_screenshots_and_unordered_time(self):
        self.shot.unlink()
        self.assertTrue(report.validate_report(self.build(), self.dist, self.root))
        evidence = self.build(started_at="2026-12-09T01:32:10+00:00", finished_at="2026-12-09T01:30:00+00:00")
        self.assertTrue(report.validate_report(evidence, self.dist, self.root))

    def test_report_accepts_the_driven_browser_and_rejects_others(self):
        for name in ("firefox", "chrome"):
            evidence = self.build(browser={"name": name, "version": "157.0.8103.78",
                                           "binary": f"/usr/bin/{name}", "driver": f"/usr/bin/{name}driver"})
            self.assertEqual(report.validate_report(evidence, self.dist, self.root), [], name)
        for name in ("safari", "", None):
            evidence = self.build(browser={"name": name, "version": "1.0", "binary": "/usr/bin/other",
                                           "driver": "/usr/bin/otherdriver"})
            self.assertTrue(report.validate_report(evidence, self.dist, self.root), name)

    def test_report_requires_the_driver_that_ran_the_browser(self):
        for driver in ("", None):
            evidence = self.build(browser={"name": "chrome", "version": "157.0.8103.78",
                                           "binary": "/usr/bin/chrome", "driver": driver})
            problems = report.validate_report(evidence, self.dist, self.root)
            self.assertTrue(any("driver" in problem for problem in problems), problems)

    def test_failed_run_never_leaves_a_valid_report(self):
        failure = report.build_failure_report(
            root=self.root, run_id="20261209T013000Z-1a2b3c4d",
            started_at="2026-12-09T01:30:00+00:00", finished_at="2026-12-09T01:31:00+00:00",
            browser={"name": "chrome", "version": "157.0.8103.78", "binary": "/usr/bin/chrome",
                     "driver": "/usr/bin/chromedriver"},
            selenium_version="4.54.0", dist=self.dist, checks=["partial"], screenshots=[self.shot],
            error="AssertionError: overview never rendered")
        self.assertEqual(failure["status"], "failed")
        self.assertIn("overview never rendered", failure["error"])
        problems = report.validate_report(failure, self.dist, self.root)
        self.assertTrue(any("failed" in problem for problem in problems), problems)

    def test_report_requires_recorded_checks(self):
        self.assertTrue(report.validate_report(self.build(checks=[]), self.dist, self.root))

    def test_dist_binding_is_content_addressed(self):
        first = report.dist_binding(self.dist)
        (self.dist / "app.js").write_text("console.log(1)")
        self.assertEqual(first, report.dist_binding(self.dist))
        (self.dist / "app.js").write_text("console.log(3)")
        self.assertNotEqual(first["sha256"], report.dist_binding(self.dist)["sha256"])


if __name__ == "__main__":
    unittest.main()
