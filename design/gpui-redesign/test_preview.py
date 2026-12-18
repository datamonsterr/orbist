"""Run with TMPDIR=/tmp uv run --no-project --with playwright python design/gpui-redesign/test_preview.py."""

from pathlib import Path
from shutil import which

from playwright.sync_api import expect, sync_playwright

PREVIEW = Path(__file__).with_name("orbist.html").resolve().as_uri()
TASK = '#orbit-crew [data-task="ORB-26"]'


def start(browser, errors):
    page = browser.new_page()
    page.on("pageerror", lambda error: errors.append(str(error)))
    page.set_default_timeout(3000)
    page.goto(PREVIEW)
    page.keyboard.press("Escape")
    expect(page.locator("#overlay")).to_be_hidden()
    return page


def device_scope(page):
    page.click("#open-settings")
    page.click('[data-settings-page="intelligence"]')
    page.select_option("#device-target", "2")
    for key in ("intelligence", "projects", "integrations", "secrets", "observe"):
        page.click(f'[data-settings-page="{key}"]')
        expect(page.locator("#device-banner")).to_contain_text("Editing Laptop")
        page.locator("#device-banner button").last.click()
        expect(page.locator("#device-banner")).to_contain_text("Pending rev")
    page.click('[data-settings-page="panels"]')
    expect(page.locator("#device-picker")).to_be_hidden()
    page.click('[data-settings-page="projects"]')
    page.select_option("#device-target", "0")
    expect(page.locator("#device-banner")).not_to_contain_text("Pending rev")


def settings(page):
    page.click("#open-settings")
    page.click('[data-settings-page="models"]')


def updates(page):
    for scenario, message in (("failed", "verification failed"), ("rollback", "Rolled back"), ("success", "ready to restart")):
        page.goto(f"{PREVIEW}?update={scenario}")
        page.keyboard.press("Escape")
        page.click("#open-settings")
        page.click('[data-settings-page="general"]')
        page.press("#check-updates", "Enter")
        expect(page.locator("#update-action")).to_be_focused()
        page.keyboard.press("Enter")
        expect(page.locator("#update-status")).to_contain_text(message)
        if scenario == "success":
            page.keyboard.press("Enter")
            expect(page.locator("#update-notes")).to_contain_text("What’s changed")
            expect(page.locator("#update-notes a")).to_have_attribute("href", "https://orbister.github.io/orbist/docs/whats-new/")
        expect(page.locator("#update-later")).to_be_focused()
        page.keyboard.press("Enter")
        expect(page.locator("#update-banner")).to_be_hidden()
        if scenario == "success":
            expect(page.get_by_text("Update history", exact=True)).to_be_visible()


def keyboard(page):
    page.fill("#composer", "Recall a sent task")
    page.press("#composer", "Enter")
    page.fill("#composer", "Draft")
    page.press("#composer", "ArrowUp")
    expect(page.locator("#composer")).to_have_value("Recall a sent task")
    page.press("#composer", "ArrowDown")
    expect(page.locator("#composer")).to_have_value("Draft")
    page.click("#open-settings")
    page.click('[data-settings-page="keyboard"]')
    expect(page.get_by_text("Reset zoom", exact=True)).to_be_visible()
    expect(page.get_by_text("Showing cards over other apps is unavailable.", exact=False)).to_be_visible()


def legacy(page):
    page.evaluate("""() => {
        const key = 'orbist-design-reference-v1';
        const state = JSON.parse(localStorage.getItem(key));
        delete state.system1.enabled;
        delete state.runs;
        delete state.learning;
        state.system1.chain = 'gemini';
        state.power = {build: {wake: true, sleep: true}};
        localStorage.setItem(key, JSON.stringify(state));
    }""")
    page.reload()
    settings(page)
    expect(page.locator("#s1-chain")).to_have_value("gemini")
    expect(page.locator("#s1-enabled")).not_to_be_checked()
    expect(page.locator("#learning")).not_to_be_checked()
    page.click("#back-stage")
    page.click("#open-devices")
    page.click('#device-detail [data-action="health"]')
    expect(page.locator("#smart-wake, #smart-sleep")).to_have_count(0)


def managed_limits(page):
    page.click("#open-devices")
    page.click("#cloud-title")
    page.select_option("#primary", "Orbist Managed")
    expect(page.locator("#overlay")).to_contain_text("Sign-in alone grants no device access.")
    expect(page.locator("#overlay")).to_contain_text("Skip and work locally")
    page.click("#github")
    page.click("#apply-cloud")
    rows = page.locator("#cloud-rows")
    for limit in ("Workspaces · 1 / 3", "Computers ·", "Phones · 1 / 2",
                  "Storage in bytes · 24000000 / 100000000", "Monthly webhooks · 180 / 1000"):
        expect(rows).to_contain_text(limit)
    expect(rows).to_contain_text("GitHub · Mira")
    page.click("#signout")
    expect(rows).not_to_contain_text("GitHub · Mira")
    expect(page.locator("#signin")).to_be_visible()


def configuration(page):
    page.evaluate("localStorage.clear()")
    page.reload()
    expect(page.locator("#overlay")).to_contain_text("secrets or private instructions")
    page.context.grant_permissions(["clipboard-read", "clipboard-write"])
    page.click("#preview-git")
    assert page.evaluate("navigator.clipboard.readText()") == (
        "orbist --headless config migrate --source CHECKOUT_PATH --repo NEW_FOLDER --json"
    )
    page.click("#preview-local")
    assert page.evaluate("navigator.clipboard.readText()") == (
        "orbist --headless config migrate --source HOME_PATH --repo NEW_FOLDER --local --json"
    )
    page.keyboard.press("Escape")
    page.click("#open-devices")
    page.click('#device-detail [data-action="health"]')
    expect(page.locator("#home-configuration")).to_have_count(0)
    page.keyboard.press("Escape")
    page.click('#device-list [data-device="studio"]')
    page.click('#device-detail [data-action="health"]')
    card = page.locator("#home-configuration")
    expect(card).to_contain_text("Drift detected")
    expect(card).to_contain_text("settings.model")
    expect(card).to_contain_text(".orbist/config.toml:project.orbist")
    page.click('[data-action="home-repair"]')
    expect(card).to_contain_text("Drift detected")
    page.click('[data-action="home-cancel"]')
    expect(card).to_contain_text("Drift detected")
    page.click('[data-action="home-repair"]')
    page.click('[data-action="home-confirm"]')
    expect(card).to_contain_text("Up to date")
    expect(card).to_contain_text("Desired 18 · Applied 18")
    page.click('[data-action="home-rollback"]')
    expect(card).to_contain_text("Desired 18 · Applied 18")
    page.click('[data-action="home-confirm"]')
    expect(card).to_contain_text("Desired 18 · Applied 17")
    expect(card).to_contain_text("Update pending")
    card.get_by_role("button", name="Apply").click()
    expect(card).to_contain_text("Desired 18 · Applied 17")
    card.get_by_role("button", name="Confirm").click()
    expect(card).to_contain_text("Up to date")


def preferences(page):
    settings(page)
    expect(page.locator("#learning")).not_to_be_checked()
    expect(page.locator("#s1-enabled")).not_to_be_checked()
    page.check("#s1-enabled")
    expect(page.locator("#s1-status")).to_contain_text("token required")
    expect(page.locator("#s1-chain")).to_be_disabled()
    page.check("#s1-token")
    expect(page.locator("#s1-chain")).to_be_enabled()
    page.check("#learning")
    page.click("#back-stage")
    page.click("#stage-action")
    expect(page.locator("#living-spec")).to_be_checked()
    page.uncheck("#living-spec")
    page.select_option("#placement", "build")
    expect(page.locator("#placement-note")).to_contain_text("Held")
    page.reload()
    page.click("#stage-action")
    expect(page.locator("#living-spec")).not_to_be_checked()
    expect(page.locator("#placement")).to_have_value("build")
    page.keyboard.press("Escape")
    page.click("#tab-fieldnotes")
    page.click("#stage-action")
    expect(page.locator("#living-spec")).to_be_checked()
    expect(page.locator("#placement option")).to_have_count(2)
    page.keyboard.press("Escape")
    page.click('#orbit-crew [data-task="FLD-12"]')
    expect(page.locator("#preview-move")).to_have_count(0)
    page.keyboard.press("Escape")
    settings(page)
    expect(page.locator("#learning")).to_be_checked()
    expect(page.locator("#s1-status")).to_contain_text("token required")


def move(page):
    page.click(TASK)
    page.click("#preview-move")
    expect(page.locator("#move-review")).to_contain_text("Source unchanged")
    page.click("#next-event")
    page.click("#preview-move")
    page.click("#confirm-move")
    page.reload()
    page.click(TASK)
    expect(page.locator("#run")).to_contain_text("Awaiting checkpoint verification")
    expect(page.locator("#run")).to_contain_text("Attempt 1")
    page.click("#next-event")
    expect(page.locator("#run")).to_contain_text("Attempt 2")
    expect(page.locator("#overlay")).to_contain_text("Resumed on Studio")
    page.click("#next-event")
    expect(page.locator("#run")).to_contain_text("Result confirmed")


def stop(page):
    page.click("#open-devices")
    page.select_option("#route", "Disconnected")
    page.click("#back-stage")
    page.click(TASK)
    page.click("#stop-tree")
    page.reload()
    page.click(TASK)
    expect(page.locator("#overlay")).to_contain_text("Stop requested")
    expect(page.locator("#next-event")).to_be_disabled()
    page.keyboard.press("Escape")
    page.click("#open-devices")
    page.select_option("#route", "Encrypted relay")
    page.select_option("#route", "Direct LAN")
    page.click("#back-stage")
    page.click(TASK)
    page.click("#next-event")
    expect(page.locator("#run")).to_contain_text("Subtask stopped")


def devices(page):
    page.click("#stage-action")
    page.select_option("#placement", "laptop")
    page.keyboard.press("Escape")
    page.click("#open-devices")
    page.click("#retirement")
    page.click("#retire")
    expect(page.locator("#retire")).to_be_disabled()
    page.keyboard.press("Escape")
    page.click('#device-list [data-device="laptop"]')
    page.click("#wake-laptop")
    page.click("#retirement")
    page.click("#retire")
    page.click("#retire")
    expect(page.locator('#device-list [data-device="laptop"]')).to_have_count(0)
    page.reload()
    page.click("#stage-action")
    expect(page.locator("#placement")).to_have_value("laptop")
    expect(page.locator("#placement-note")).to_contain_text("Retired")
    page.keyboard.press("Escape")


def approval(page):
    page.clock.install()
    page.click("#open-devices")
    page.click("#add-computer")
    page.clock.fast_forward(301000)
    page.click("#pair")
    expect(page.locator("#grant")).to_contain_text("expired")
    expect(page.locator("#pair")).to_be_disabled()
    page.keyboard.press("Escape")
    page.click("#add-computer")
    page.click("#deny-host")
    expect(page.locator("#machine-session")).to_be_hidden()
    page.click("#add-computer")
    page.click("#pair")
    expect(page.locator("#overlay-title")).to_contain_text("Machine setup")
    page.clock.run_for(5000)
    page.keyboard.press("Escape")
    expect(page.locator('#device-list [data-device="cedar"]')).to_be_visible()
    page.click("#back-stage")
    page.click(TASK)
    page.click("#next-event")
    page.select_option("#move-worker", "cedar")
    page.click("#preview-move")
    page.click("#confirm-move")
    page.click("#next-event")
    page.reload()
    page.click(TASK)
    expect(page.locator("#overlay")).to_contain_text("Resumed on Cedar")
    page.locator("#run summary").click()
    expect(page.locator("#run")).to_contain_text("Build host")
    expect(page.locator("#run")).to_contain_text("Approved move · Cedar")


def participation(page):
    page.click("#open-devices")
    page.click("#apply-revision")
    page.select_option("#worker-mode", "Explicit only")
    page.click("#review-worker")
    page.click("#confirm-worker")
    page.select_option("#route", "Disconnected")
    page.select_option("#worker-mode", "Paused")
    page.click("#review-worker")
    page.click("#confirm-worker")
    expect(page.locator("#device-detail")).to_contain_text("Applied: Explicit only")
    expect(page.locator("#device-detail")).to_contain_text("Changes queued")
    page.select_option("#route", "Encrypted relay")
    expect(page.locator("#device-detail")).to_contain_text("Applied: Paused")
    page.click("#back-stage")
    page.click("#stage-action")
    page.select_option("#placement", "build")
    expect(page.locator("#placement-note")).to_contain_text("Resume worker")
    page.keyboard.press("Escape")
    page.fill("#composer", "Verify preview routing")
    page.press("#composer", "Enter")
    page.locator('#orbit-crew [data-task="ORB-26"]').click()
    page.click('[data-action="board"]')
    page.get_by_text("Verify preview routing", exact=True).click()
    expect(page.locator("#overlay")).to_contain_text("Pinned · Build host · Held")


if __name__ == "__main__":
    with sync_playwright() as playwright:
        browser = playwright.chromium.launch(executable_path=which("chromium"))
        for journey in (device_scope, updates, keyboard, legacy, managed_limits, configuration, preferences, move, stop, devices, approval, participation):
            errors = []
            page = start(browser, errors)
            try:
                journey(page)
            finally:
                page.close()
                assert not errors, errors
            print(journey.__name__, "passed")
        browser.close()
