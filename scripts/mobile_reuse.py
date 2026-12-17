"""Reuse a successful PR verification only for the exact merged and tested tree."""

import json
import os
import re
import subprocess
import sys


def api(path):
    return json.loads(subprocess.check_output(
        ["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"], timeout=15
    ))


def verified(repo, sha, platform):
    prs = api(f"commits/{sha}/pulls")
    if len(prs) != 1 or not sha:
        return False
    pr, = prs
    if (not pr["merged_at"] or pr["merge_commit_sha"] != sha or pr["base"]["ref"] != "main"
            or pr["head"]["repo"]["full_name"] != repo):
        return False
    head = pr["head"]["sha"]
    tree = api(f"git/commits/{sha}")["tree"]["sha"]
    if not tree or api(f"git/commits/{head}")["tree"]["sha"] != tree:
        return False
    # Actions reports the PR head as head_sha, but checkout tests the synthetic
    # merge. Record github.sha in run-name and independently resolve its tree.
    workflow = f"mobile-{platform}.yml"
    runs = api(f"actions/workflows/{workflow}/runs?event=pull_request&head_sha={head}&per_page=1")
    run = runs["workflow_runs"][0]
    match = re.fullmatch(rf"PR #{pr['number']} ([0-9a-f]{{40}})", run["display_title"])
    if (not match or run["conclusion"] != "success" or run["head_sha"] != head
            or run["head_repository"]["full_name"] != repo or run["event"] != "pull_request"):
        return False
    tested = api(f"git/commits/{match[1]}")
    if tested["tree"]["sha"] != tree or tested["parents"][-1]["sha"] != head:
        return False
    jobs = api(f"actions/runs/{run['id']}/attempts/{run['run_attempt']}/jobs")["jobs"]
    passed = {job["name"] for job in jobs if job["conclusion"] == "success"}
    return ({"host", "device", "simulator", "ios"} if platform == "ios" else {"android"}) <= passed


def main(platform):
    try:
        if verified(os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_SHA"], platform):
            print("verified=true")
    except (OSError, subprocess.SubprocessError, LookupError, TypeError, ValueError) as error:
        print(f"Cannot prove PR equivalence ({type(error).__name__}), rebuilding", file=sys.stderr)


if __name__ == "__main__":
    main(sys.argv[1])
