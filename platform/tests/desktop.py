"""Drive a preconfigured local Appium session with reduced motion enabled."""

import json
import os
import sys
import urllib.request
from urllib.parse import quote

sessions = json.loads(os.environ["ORBIST_UI_SESSION"])
SESSION = "http://127.0.0.1:4723/session/" + quote(sessions[sys.argv[1]], safe="")
ELEMENT = "element-6066-11e4-a52e-4f735466cecf"


def request(path, body=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(SESSION + path, data, {"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=20) as reply:
        return json.load(reply)["value"]


def find(name):
    result = request("/element", {"using": "accessibility id", "value": name})
    return "/element/" + result[ELEMENT]


def click(name):
    request(find(name) + "/click", {})


def text(name):
    return request(find(name) + "/text")


def press(key):
    request("/actions", {"actions": [{"type": "key", "id": "keyboard", "actions": [
        {"type": action, "value": key} for action in ("keyDown", "keyUp")]}]})


def focused(name):
    assert find(name) == "/element/" + request("/element/active")[ELEMENT]


def open_meter_switcher():
    draft = text("Composer")
    assert draft
    for entry in ["Account meter", "Composer account"]:
        click(entry)
        for name in ["Auto", "Pinned", "System"]:
            find(name)
        click("Auto")
        focused("Composer")
        assert text("Composer") == draft
    for _ in range(40):
        press("\ue004")
        if find("Account meter") == "/element/" + request("/element/active")[ELEMENT]:
            break
    focused("Account meter")
    press("\ue007")
    click("Pinned")
    assert text("Composer") == draft


def inspect_provider_controls():
    click("Settings")
    click("Intelligence")
    click("Import existing sign-ins")
    for name in ["Current holder", "Eligible computers"]:
        assert text(name)
    before = text("Claude mode")
    click("Codex mode")
    click("One at a time")
    assert text("Codex mode") == "One at a time"
    assert text("Claude mode") == before
    click("Codex mode")
    click("Spread")


def inspect_acp_limits():
    for scope in ["Global", "Project"]:
        click(scope)
        assert "8 of 8" in text("Tool budget")
        click("Enable extra tool")
        budget = text("Tool budget")
        assert all(word in budget for word in ["9", "8", "1 over", "Held"])
        click("Disable extra tool")


def updater():
    focused("What's new")
    for name in ["Version", "Channel", "Summary", "Highlights"]:
        assert text(name).strip()
    for name in ["Docs", "What's new history", "Dismiss"]:
        press("\ue004")
        focused(name)
    press("\ue007")
    focused("Check now")
    click("Settings")
    click("Updates")
    for name in ["Check now", "Update now", "Automatic updates", "What's new history"]:
        find(name)


def enroll():
    active = text("Active task")
    assert active
    click("Devices")
    click("Discovered worker")
    click("Worker")
    click("Authorize")
    assert text("Capabilities")
    assert text("Active task") == active


if __name__ == "__main__":
    request("/timeouts", {"implicit": 10000})
    globals()[sys.argv[1]]()
