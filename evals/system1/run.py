"""Bounded System 1 decision replay. No live requests without --live."""

import argparse
import http.client
import json
import math
import os
from pathlib import Path
import re
import sys

ROOT = Path(__file__).parent
KEYS = ("TYPESAFE_API_KEY", "CLOUDFLARE_API_TOKEN", "CLOUDFLARE_ACCOUNT_ID")


def load():
    questions = json.loads((ROOT / "questions.json").read_text())
    cases = json.loads((ROOT / "cases.json").read_text())
    if not 1 <= len(cases) <= 4 or len({c["id"] for c in cases}) != len(cases):
        raise ValueError("Expected 1–4 distinct cases")
    for case in cases:
        if (set(case) != {"id", "task", *questions}
                or not re.fullmatch("[a-z0-9-]+", case["id"])
                or not 1 <= len(case["task"]) <= 256
                or type(case["changes"]) is not bool
                or any(case[k] not in questions[k]["criteria"] for k in ("family", "skill"))
                or len(json.dumps(payload(case, questions)).encode()) > 2048):
            raise ValueError("Invalid or oversized golden")
    return questions, cases


def payload(case, questions):
    return {"state": case["task"], "questions": questions}


def evaluate(answers, questions):
    if answers.keys() != questions.keys():
        raise ValueError
    result = {}
    for name in ("family", "skill"):
        choice = answers[name]["choice"]
        if choice not in questions[name]["criteria"]:
            raise ValueError
        result[name] = choice
    probability = answers["changes"]["noul"]
    if (type(probability) not in (int, float) or not math.isfinite(probability)
            or not 0 <= probability <= 1 or probability == 0.5):
        raise ValueError
    result["changes"] = probability > 0.5
    return result


def request(provider, body, credentials):
    jev, cf, account = credentials
    if provider == "jev":
        host, path, token = "api.typesafe.ai", "/v1/systemone", jev
        body = dict(body, model="jev-1.14.0")
    else:
        host, token = "api.cloudflare.com", cf
        path = f"/client/v4/accounts/{account}/ai/run/@cf/cloudflare/clef-flash"
    conn = http.client.HTTPSConnection(host, timeout=15)
    try:
        conn.request("POST", path, json.dumps(body), {
            "Content-Type": "application/json", "Authorization": "Bearer " + token})
        response = conn.getresponse()
        if response.status != 200:
            raise SystemExit(f"{provider}: HTTP {response.status}")
        data = json.loads(response.read(65536))
        if provider == "clef":
            if data["success"] is not True:
                raise ValueError
            data = data["result"]
        return data["answers"]
    finally:
        conn.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", action="store_true")
    args = parser.parse_args()
    questions, cases = load()
    if not args.live:
        print(f"{len(cases)} cases validated offline")
        return 0
    credentials = [os.environ.get(key) for key in KEYS]
    if not all(credentials) or not re.fullmatch("[0-9a-f]{32}", credentials[2]):
        raise SystemExit("Require " + ", ".join(KEYS))
    failed = False
    for case in cases:
        for provider in ("jev", "clef"):
            label = f"{provider} {case['id']}"
            try:
                answers = request(provider, payload(case, questions), credentials)
                actual = evaluate(answers, questions)
            except (OSError, http.client.HTTPException, ValueError, KeyError,
                    TypeError, AttributeError, OverflowError) as error:
                raise SystemExit(f"{label}: {type(error).__name__}") from None
            wrong = [key for key in questions if case[key] != actual[key]]
            print(label, "mismatch " + ", ".join(wrong) if wrong else "pass")
            failed |= bool(wrong)
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
