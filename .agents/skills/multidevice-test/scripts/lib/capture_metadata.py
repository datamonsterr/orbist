"""Bind an Orbist window capture to the exact PNG accepted for publication."""

import hashlib
import json


def metadata(image):
    return {"scope": "orbist-window", "sha256": hashlib.sha256(image).hexdigest()}


def mark_window(path):
    path.with_suffix(".png.capture.json").write_text(json.dumps(metadata(path.read_bytes())))


def window_verified(path, image):
    marker = path.with_suffix(".png.capture.json")
    try:
        return (not marker.is_symlink() and marker.is_file() and marker.stat().st_size < 512
                and json.loads(marker.read_bytes()) == metadata(image))
    except (OSError, ValueError):
        return False
