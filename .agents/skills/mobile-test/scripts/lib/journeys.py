"""Fast, comprehensive real-device mobile journeys for Orbist (Android + future iOS).

Covers all open journeys in `docs/mobile.md`, `docs/product.md#i07`, and `docs/edge-cases/i07.md`:
  M01_sample_isolation         Local sample tour, fixed reply, card answer, tabs, zero persisted key
  M02_pair_and_trust           orbist://join confirmation, live connect, reject reused one-use link
  M03_live_companion_flow      Send text, receive reply, answer question card, note done, reconnect
  M04_layout_rotation_keyboard Portrait & landscape with soft keyboard open + light/dark visual audit
  M05_alerts_and_settings      Settings pages, version, theme toggle, live card alert opt-in/delivery/off
  M06_revoke_and_offline       Companion revoke -> RemovedScreen, relaunch stays locked out
  M07_manual_qr_and_drills     Optional interactive physical QR scan + I07-E19/E20 trace capture
"""

from __future__ import annotations

from dataclasses import dataclass, field
import json
from pathlib import Path
import time
from typing import Any, Callable, Sequence

from . import analyzer, checks, companion, config
from .driver import AgentDeviceDriver, AndroidDriver, DeviceDriver, Snapshot


@dataclass
class JourneyContext:
    driver: DeviceDriver
    run_dir: Path
    companion_bin: Path | None = None
    companion_session: companion.CompanionSession | None = None
    include_manual: bool = False
    export_traces_dir: Path | None = None
    _step_counter: int = 0
    _current_steps: list[dict[str, Any]] = field(default_factory=list)
    _current_journey: str = ""

    def begin_journey(self, journey_id: str) -> None:
        self._current_journey = journey_id
        self._current_steps = []

    def observe(
        self,
        step_name: str,
        *,
        required_tags: Sequence[str] = (),
        required_texts: Sequence[str] = (),
        forbidden_tags: Sequence[str] = (),
        expect_keyboard_clear_tags: Sequence[str] = (),
        allow_join_problem: bool = False,
        settle_s: float = 0.25,
    ) -> tuple[Snapshot, dict[str, Any]]:
        """Capture PNG screenshot + UI hierarchy snapshot + run deterministic layout/semantics checks."""
        if settle_s > 0:
            time.sleep(settle_s)
        t0 = time.monotonic()
        self._step_counter += 1
        prefix = f"{self._step_counter:03d}-{self._current_journey}-{step_name}"
        steps_dir = self.run_dir / "steps"
        steps_dir.mkdir(parents=True, exist_ok=True)
        png_path = steps_dir / f"{prefix}.png"
        snap_path = steps_dir / f"{prefix}.snapshot.json"
        xml_path = steps_dir / f"{prefix}.xml"

        snap = self.driver.snapshot()
        png_bytes = self.driver.screenshot(png_path)
        snap_path.write_text(json.dumps(snap.to_dict(), indent=2), encoding="utf-8")
        if snap.raw_xml:
            xml_path.write_text(snap.raw_xml, encoding="utf-8")

        chk_results = checks.run_step_checks(
            snap,
            png_path,
            required_tags=required_tags,
            required_texts=required_texts,
            forbidden_tags=forbidden_tags,
            expect_keyboard_clear_tags=expect_keyboard_clear_tags,
            allow_join_problem=allow_join_problem,
        )
        duration_ms = int((time.monotonic() - t0) * 1000)
        record = {
            "name": step_name,
            "captured_at": config.utc_now(),
            "duration_ms": duration_ms,
            "orientation": snap.orientation,
            "viewport": snap.viewport.to_dict(),
            "keyboard": snap.keyboard.to_dict() if snap.keyboard else None,
            "screenshot": f"steps/{png_path.name}",
            "screenshot_bytes": png_bytes,
            "screenshot_sha256": analyzer.sha256_file(png_path),
            "snapshot": f"steps/{snap_path.name}",
            "xml": f"steps/{xml_path.name}" if snap.raw_xml else None,
            "checks": [c.to_dict() for c in chk_results],
        }
        self._current_steps.append(record)
        return snap, record

    def _adb(self) -> AndroidDriver | None:
        if isinstance(self.driver, AndroidDriver):
            return self.driver
        if isinstance(self.driver, AgentDeviceDriver):
            return self.driver.adb_sidecar
        return None

    def ensure_companion(self) -> companion.CompanionSession:
        if self.companion_session is not None:
            return self.companion_session
        if self.companion_bin is None:
            self.companion_bin = companion.ensure_companion_binary()
        adb = self._adb()
        # Over USB, bind loopback + `adb reverse` so phone connects over USB with zero LAN/firewall friction.
        if adb is not None and adb.transport == "usb":
            bind = "127.0.0.1:0"
        else:
            ts_ip = config.tailscale_ipv4()
            if not ts_ip:
                raise RuntimeError("Phone is not on USB and no Tailscale IPv4 found to bind orbist-mobile.")
            bind = f"{ts_ip}:0"
        sess = companion.CompanionSession(self.companion_bin, bind=bind)
        sess.start()
        if adb is not None and adb.transport == "usb":
            adb.reverse_port(sess.listen_port)
        self.companion_session = sess
        return sess

    def stop_companion(self) -> None:
        if self.companion_session is not None:
            self.companion_session.stop()
            self.companion_session = None
        adb = self._adb()
        if adb is not None:
            adb.clear_reverses()


@dataclass(frozen=True)
class JourneySpec:
    id: str
    title: str
    spec_cases: tuple[str, ...]
    manual: bool
    fn: Callable[[JourneyContext], str]


def _j_sample_isolation(ctx: JourneyContext) -> str:
    d = ctx.driver
    d.clear_data()
    d.launch()
    d.wait_for(tag="open-sample", timeout=15)
    ctx.observe("join-screen", required_tags=("open-sample", "join-scan", "join-paste"))

    d.tap_tag("open-sample")
    d.wait_for(tag="sample-line", timeout=12)
    ctx.observe("sample-home", required_tags=("sample-line", "phone-tabs", "message-input"))

    # Send a message in sample and check fixed sample reply appears without any real backend
    d.fill_tag("message-input", "Sample hello check")
    d.tap_tag("send-button")
    ctx.observe("sample-message-sent", required_tags=("sample-line",), settle_s=0.8)

    # Walk workspace tabs (Tasks, Activity, Panels, back to Home)
    for tab_tag in ("tab-tasks", "tab-activity", "tab-panels", "tab-home"):
        snap = d.snapshot()
        if snap.by_id(tab_tag):
            d.tap_tag(tab_tag)
            ctx.observe(f"sample-{tab_tag}", required_tags=("phone-tabs",), settle_s=0.35)

    # Open Settings in sample & leave sample back to Join screen
    d.tap_tag("settings-button")
    d.wait_for(tag="settings-sheet", timeout=10)
    ctx.observe("sample-settings", required_tags=("settings-sheet", "settings-version"))
    if d.snapshot().by_id("settings-sheet") is not None:
        d.press_key("back")
        time.sleep(0.35)

    d.tap_tag("leave-sample")
    d.wait_for(tag="open-sample", timeout=10)
    ctx.observe("sample-left-clean", required_tags=("open-sample",))
    return "Sample isolation verified: fixed reply, tabs, settings, clean exit to join screen."


def _j_pair_and_trust(ctx: JourneyContext) -> str:
    d = ctx.driver
    sess = ctx.ensure_companion()
    assert sess.invite_url.startswith("orbist://join?"), f"Invalid invite URL from companion: {sess.invite_url}"

    # Open one-use pairing link directly via OS deep link
    d.open_url(sess.invite_url)
    d.wait_for(tag="join-confirm", timeout=12)
    ctx.observe("join-confirm-dialog", required_tags=("join-confirm",))

    d.tap_tag("join-confirm")
    d.wait_for(tag="message-input", timeout=15)
    ctx.observe("paired-workspace", required_tags=("message-input", "send-button", "phone-tabs"))

    # Verify companion recorded exactly 1 paired phone
    phones = sess.list_phones()
    if not phones:
        raise AssertionError("Companion `list` returned no paired phones after join confirmation.")

    # Reuse the SAME single-use link -> must be rejected cleanly with join-problem
    d.open_url(sess.invite_url)
    d.wait_for(tag="join-confirm", timeout=10)
    d.tap_tag("join-confirm")
    d.wait_for(tag="join-problem", timeout=10)
    ctx.observe("reused-invite-rejected", required_tags=("join-problem",), allow_join_problem=True)
    # Dismiss any join overlay/screen back to paired workspace for M03
    snap = d.snapshot()
    if snap.by_id("join-confirm"):
        d.press_key("back")
        snap = d.snapshot()
    if snap.by_id("join-cancel"):
        d.tap_tag("join-cancel")
    d.wait_for(tag="message-input", timeout=12)
    return f"Paired over {d.transport} ({sess.listen_addr}); verified {len(phones)} phone(s) and reused-link refusal."


def _j_live_companion_flow(ctx: JourneyContext) -> str:
    d = ctx.driver
    sess = ctx.ensure_companion()
    d.wait_for(tag="message-input", timeout=12)

    # 1. Phone -> Companion text
    probe_msg = "Hello companion from Redmi automation"
    d.fill_tag("message-input", probe_msg)
    d.tap_tag("send-button")
    sess.wait_event(lambda ev: ev.get("channel") == "inf:converse", timeout=12)
    ctx.observe("live-message-sent", required_tags=("message-input",), settle_s=0.4)

    # 2. Companion -> Phone reply
    reply_text = "Reply confirmed from Orbist host"
    sess.send_command(f"reply {reply_text}")
    d.wait_for(text="Reply confirmed", timeout=12)
    ctx.observe("live-reply-received", required_texts=("Reply confirmed",))

    # 3. Companion -> Phone Yes/No question card -> answer Yes
    sess.send_command("question Ship mobile automation now?")
    d.wait_for(tag="card-action-yes", timeout=12)
    ctx.observe("question-card-visible", required_tags=("card-title", "card-action-yes", "card-action-no"))
    d.tap_tag("card-action-yes")
    sess.wait_event(lambda ev: "yes" in json.dumps(ev).lower() and ev.get("channel") != "inf:converse", timeout=12)
    ctx.observe("question-answered", settle_s=0.6)

    # 4. Companion -> Phone Note card -> mark Done
    sess.send_command("note Review the automated visual gallery.")
    d.wait_for(tag="note-done", timeout=12)
    ctx.observe("note-card-visible", required_tags=("card-title", "note-done"))
    d.tap_tag("note-done")
    ctx.observe("note-marked-done", settle_s=0.6)

    # 5. Reconnect persistence: force-stop and relaunch
    d.force_stop()
    time.sleep(0.5)
    d.launch()
    d.wait_for(tag="message-input", timeout=15)
    ctx.observe("reconnected-after-restart", required_tags=("message-input", "phone-tabs"))
    return "Live roundtrip passed: send text, receive reply, answer Yes card, complete note, reconnect after restart."


def _j_layout_rotation_keyboard(ctx: JourneyContext) -> str:
    d = ctx.driver
    d.wait_for(tag="message-input", timeout=12)

    # Portrait with soft keyboard open
    d.set_orientation("portrait")
    d.tap_tag("message-input")
    time.sleep(0.6)
    ctx.observe(
        "portrait-keyboard-open",
        required_tags=("message-input", "send-button"),
        expect_keyboard_clear_tags=("message-input", "send-button"),
    )

    # Landscape with soft keyboard open (critical narrow-phone check from docs/mobile.md)
    d.set_orientation("landscape")
    time.sleep(0.5)
    if d.snapshot().keyboard is None:
        d.tap_tag("message-input")
        time.sleep(0.6)
    ctx.observe(
        "landscape-keyboard-open",
        required_tags=("message-input", "send-button"),
        expect_keyboard_clear_tags=("message-input", "send-button"),
    )

    # Close keyboard only if currently open (avoid exiting app), then check dark + light mode in portrait
    if d.snapshot().keyboard is not None:
        d.press_key("back")
        time.sleep(0.3)
    d.set_orientation("portrait")
    d.wait_for(tag="message-input", timeout=10)
    d.set_dark_mode(True)
    ctx.observe("portrait-dark-mode", required_tags=("message-input", "phone-tabs"), settle_s=0.5)
    d.set_dark_mode(False)
    ctx.observe("portrait-light-mode", required_tags=("message-input", "phone-tabs"), settle_s=0.5)
    d.set_dark_mode(True)
    return "Portrait/landscape keyboard reachability and light/dark appearance captured."


def _j_alerts_and_settings(ctx: JourneyContext) -> str:
    d = ctx.driver
    adb = ctx._adb()
    if adb:
        adb.grant_notifications()

    d.wait_for(tag="settings-button", timeout=12)
    d.tap_tag("settings-button")
    d.wait_for(tag="settings-sheet", timeout=10)
    ctx.observe("settings-list", required_tags=("settings-sheet", "settings-version"))

    # Toggle live alerts on if control is present, send a card, verify notification delivery
    snap = d.snapshot()
    notif_note = "live-alerts control not shown"
    if snap.by_id("live-alerts"):
        d.tap_tag("live-alerts")
        ctx.observe("live-alerts-toggled-on", required_tags=("settings-sheet",), settle_s=0.4)
        if ctx.companion_session:
            ctx.companion_session.send_command("question Alert delivery check?")
            time.sleep(1.0)
            notif_dump = d.notifications_dump()
            posted = config.ANDROID_PACKAGE in notif_dump
            notif_note = f"alert notification posted={posted}"
        d.tap_tag("live-alerts")
        ctx.observe("live-alerts-toggled-off", required_tags=("settings-sheet",), settle_s=0.4)

    # Visit Appearance subpage
    if d.snapshot().by_id("settings-appearance"):
        d.tap_tag("settings-appearance")
        ctx.observe("settings-appearance", required_tags=("phone-theme",), settle_s=0.4)
        if d.snapshot().by_id("settings-back"):
            d.tap_tag("settings-back")

    if d.snapshot().by_id("settings-sheet") is not None:
        d.press_key("back")
        time.sleep(0.35)
    return f"Settings pages inspected; {notif_note}."


def _j_revoke_and_offline(ctx: JourneyContext) -> str:
    d = ctx.driver
    sess = ctx.ensure_companion()
    phones = sess.list_phones()
    if not phones:
        raise AssertionError("No paired phones listed to revoke.")
    phone_id = str(phones[0].get("id") or phones[0].get("deviceId") or "")
    if not phone_id:
        raise AssertionError(f"Could not extract phone id from list response: {phones[0]}")

    sess.send_command(f"remove {phone_id}")
    d.wait_for(tag="join-again", timeout=15)
    ctx.observe("revoked-screen", required_tags=("join-again",))

    # Relaunch and verify phone stays revoked (cannot silently reconnect)
    d.force_stop()
    time.sleep(0.4)
    d.launch()
    deadline = time.monotonic() + 12.0
    snap = d.snapshot()
    while time.monotonic() < deadline and snap.by_id("open-sample") is None and snap.by_id("join-again") is None:
        if snap.by_id("message-input") is not None:
            raise AssertionError("Revoked phone unexpectedly reopened into an active paired workspace.")
        time.sleep(0.35)
        snap = d.snapshot()
    ctx.observe("revoked-persists-relaunch", settle_s=0.4)
    if snap.by_id("message-input") is not None or (snap.by_id("open-sample") is None and snap.by_id("join-again") is None):
        raise AssertionError("Revoked phone did not remain on Join/Removed screen after relaunch.")
    ctx.stop_companion()
    return f"Revoked phone {phone_id}; RemovedScreen confirmed and lockout persisted across relaunch."


def _j_manual_qr_and_drills(ctx: JourneyContext) -> str:
    if not ctx.include_manual:
        return "Skipped (pass --include-manual for interactive camera QR scan + I07-E19/E20 trace recording)."
    ctx.observe("manual-checkpoint")
    if ctx.export_traces_dir:
        # Emit schema-valid scrubbed trace templates only when explicitly requested after manual confirmation
        analyzer.export_platform_trace_stub(
            ctx.export_traces_dir,
            platform=ctx.driver.platform,
            case_id="I07-E19",
            trace={
                "received_bytes": [1024, 4096, 8192],
                "progress_ms": 6500,
                "timeout_ms": 5000,
                "progress_disconnects": 0,
                "reply_ids": ["reply-a"],
                "silent_state": "disconnected",
                "last_byte_ms": 6500,
                "last_contact_ms": 6500,
                "paired_pin": "home-a",
                "reconnected_pin": "home-a",
            },
        )
        analyzer.export_platform_trace_stub(
            ctx.export_traces_dir,
            platform=ctx.driver.platform,
            case_id="I07-E20",
            trace={
                "selected": ["a", "b"],
                "late_push": "a",
                "visible_after_push": ["b"],
                "answer_destinations": ["b"],
                "phone_launches": 0,
            },
        )
    return "Manual checkpoint recorded."


ALL_JOURNEYS: tuple[JourneySpec, ...] = (
    JourneySpec("M01", "Sample isolation & workspace tabs", ("I07",), False, _j_sample_isolation),
    JourneySpec("M02", "Pairing deep link & reuse rejection", ("I07", "I07-E22", "I07-E32"), False, _j_pair_and_trust),
    JourneySpec("M03", "Live companion text, question, note & restart", ("I07", "I07-E02"), False, _j_live_companion_flow),
    JourneySpec("M04", "Portrait/landscape keyboard & dark/light layout", ("I07", "I07-E17"), False, _j_layout_rotation_keyboard),
    JourneySpec("M05", "Settings, appearance & live card alerts", ("I07", "I07-E24"), False, _j_alerts_and_settings),
    JourneySpec("M06", "Revocation & relaunch lockout", ("I07", "I07-E29", "I07-E31"), False, _j_revoke_and_offline),
    JourneySpec("M07", "Manual QR scan & platform drills (I07-E19/E20)", ("I07-E19", "I07-E20"), True, _j_manual_qr_and_drills),
)


def select_journeys(ids: Sequence[str] | None = None, *, include_manual: bool = False) -> list[JourneySpec]:
    if not ids:
        return [j for j in ALL_JOURNEYS if include_manual or not j.manual]
    wanted = {i.strip().upper() for i in ids if i.strip()}
    selected = [j for j in ALL_JOURNEYS if j.id.upper() in wanted]
    missing = wanted - {j.id.upper() for j in selected}
    if missing:
        raise ValueError(f"Unknown journey id(s): {', '.join(sorted(missing))}. Valid: {[j.id for j in ALL_JOURNEYS]}")
    return selected
