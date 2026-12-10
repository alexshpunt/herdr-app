#!/usr/bin/env python3
"""Exercise the real App on a disposable Linux display and retain its evidence."""

import json
import math
import os
from pathlib import Path
import subprocess
import time
import traceback
from typing import Any

from PIL import Image, ImageChops


APP = os.environ["APP_BIN"]
EVIDENCE = Path(os.environ["EVIDENCE"])
ENV = os.environ.copy()
ENV["HERDR_TEST_INPUT"] = "1"
ENV["HERDR_CORE_DIRS"] = ENV["CORE_DIR"]
SELECTOR = {"id": "st-t-ink", "role": "button"}


def save_json(name: str, data: object) -> None:
    (EVIDENCE / name).write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def command(*args: str, timeout: int = 40) -> str:
    result = subprocess.run([APP, *args], env=ENV, text=True, capture_output=True, timeout=timeout)
    with (EVIDENCE / "commands.log").open("a", encoding="utf-8") as log:
        log.write(f"$ herdr-app {args!r}\nexit={result.returncode}\n{result.stdout}{result.stderr}\n")
    if result.returncode:
        raise RuntimeError(f"herdr-app {args[0]} failed: {result.stderr} {result.stdout}")
    return result.stdout


def do(name: str, args: dict[str, Any]) -> dict[str, Any]:
    answer = json.loads(command("do", name, json.dumps(args)))
    if not isinstance(answer, dict):
        raise RuntimeError(f"{name} returned a non-object: {answer!r}")
    return answer


def wait_for_window(app: subprocess.Popen[bytes]) -> None:
    deadline = time.monotonic() + 45
    last = None
    while time.monotonic() < deadline:
        if app.poll() is not None:
            raise RuntimeError(f"App exited before window was ready: {app.returncode}")
        try:
            status = json.loads(command("status", timeout=5))
            if status.get("test_input") is True:
                save_json("status.json", status)
                return
            last = status
        except (RuntimeError, subprocess.TimeoutExpired, json.JSONDecodeError) as error:
            last = str(error)
        time.sleep(0.5)
    raise RuntimeError(f"App window did not become ready: {last}")


def find_control() -> dict[str, Any]:
    result = do("ui.find", SELECTOR)
    if result.get("count") != 1 or len(result.get("matches", [])) != 1:
        raise RuntimeError(f"Expected exactly one theme control: {result}")
    return result["matches"][0]


def capture(control: dict[str, Any]) -> None:
    frame_path = EVIDENCE / "frame.png"
    command("shot", str(frame_path))
    with Image.open(frame_path) as source:
        frame = source.convert("RGB")
        background = Image.new("RGB", frame.size, frame.getpixel((0, 0)))
        if frame.width < 2 or frame.height < 2 or ImageChops.difference(frame, background).getbbox() is None:
            raise RuntimeError("The App frame is blank")
        bounds = control["bounds"]
        left = math.floor(bounds["x"])
        top = math.floor(bounds["y"])
        right = math.ceil(bounds["x"] + bounds["width"])
        bottom = math.ceil(bounds["y"] + bounds["height"])
        if not (0 <= left < right <= frame.width and 0 <= top < bottom <= frame.height):
            raise RuntimeError(f"Control bounds outside frame {frame.size}: {bounds}")
        frame.crop((left, top, right, bottom)).save(EVIDENCE / "control.png")


def run() -> None:
    EVIDENCE.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    state: dict[str, Any] = {"stage": "window", "selector": SELECTOR}
    app = None
    try:
        with (EVIDENCE / "app.log").open("w", encoding="utf-8") as log:
            app = subprocess.Popen([APP], env=ENV, stdout=log, stderr=subprocess.STDOUT)
            wait_for_window(app)
            state["stage"] = "settings"
            do("app.settings", {"section": "look"})
            do("ui.wait", {**SELECTOR, "until": "stable", "timeout_ms": 30000})
            # The theme picker is below the fold on the default CI window.
            do("ui.pointer", {"action": "wheel", "x": 800, "y": 500, "dy": -350, "unit": "pixels", "settle_ms": 500})
            do("ui.wait", {**SELECTOR, "until": "stable", "timeout_ms": 30000})
            before = find_control()
            state["before"] = before
            save_json("ui-state.json", state)
            if before.get("selected") is not False:
                raise RuntimeError(f"Expected Ink to start unselected: {before}")
            state["stage"] = "input"
            state["click"] = do("ui.click", {**SELECTOR, "settle_ms": 500})
            state["stage"] = "readback"
            after = find_control()
            state["after"] = after
            save_json("ui-state.json", state)
            if after.get("selected") is not True:
                raise RuntimeError(f"Ink was not selected after the click: {after}")
            state["stage"] = "screenshot"
            capture(after)
            state["stage"] = "passed"
    except Exception:
        state["error"] = traceback.format_exc()
        print(state["error"], flush=True)
        raise
    finally:
        if app is not None and app.poll() is None:
            if state["stage"] != "passed":
                try:
                    save_json("ui-tree-on-failure.json", do("ui.tree", {}))
                    command("shot", str(EVIDENCE / "frame-on-failure.png"))
                except Exception as error:
                    state["failure_capture_error"] = str(error)
            try:
                do("app.quit", {})
                app.wait(timeout=8)
            except Exception:
                app.terminate()
                try:
                    app.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait(timeout=5)
        state["elapsed_seconds"] = round(time.monotonic() - started, 3)
        if app is not None:
            state["app_exit_code"] = app.returncode
        save_json("ui-state.json", state)


if __name__ == "__main__":
    run()
