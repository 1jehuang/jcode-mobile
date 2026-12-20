#!/usr/bin/env python3
"""Partial gallery/file/camera acceptance for a disposable Android emulator.

Requires adb, magick and tesseract. Installs the explicit debug APK without
clearing data, selects the shared offline todos demo, and never sends a message
or uploads media. Does not change orientation or settings. --camera must really
complete the external camera flow or the run fails. Evidence is not full parity.
Run --self-test for device-free selector and evidence checks.
"""
import argparse
import csv
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import time
import xml.etree.ElementTree as ET

PACKAGE = "org.jcode.mobile"
FIXTURE = "jcode-emulator-photo.jpg"
FILE_FIXTURE = "jcode-emulator-file.txt"
CAMERA, LIBRARY, FILES = "Take photo or video", "Attach photo or video", "Attach file"


def bounds_rect(bounds):
    match = re.fullmatch(r"\[(\d+),(\d+)\]\[(\d+),(\d+)\]", bounds)
    if not match:
        raise AssertionError(f"Invalid UI bounds: {bounds!r}")
    left, top, right, bottom = map(int, match.groups())
    if right <= left or bottom <= top:
        raise AssertionError(f"Empty UI bounds: {bounds}")
    return left, top, right, bottom


def bounds_center(bounds):
    left, top, right, bottom = bounds_rect(bounds)
    return (left + right) // 2, (top + bottom) // 2


def find_node(xml, predicate):
    return unique_node([node for node in ET.fromstring(xml).iter("node") if predicate(node.attrib)])


def unique_node(nodes):
    if len(nodes) != 1:
        raise AssertionError(f"Expected exactly one matching UI node, found {len(nodes)}")
    bounds_center(nodes[0].get("bounds", ""))
    return nodes[0].attrib


def app_button(xml, label):
    return find_node(xml, lambda a: a.get("package") == PACKAGE and a.get("content-desc") == label
                     and a.get("enabled") == "true" and a.get("clickable") == "true")


def icon_buttons(xml, labels):
    buttons = {label: app_button(xml, label) for label in labels}
    if any(node.get("text") for node in buttons.values()):
        raise AssertionError("Expected icon-only actions")
    if len({bounds_center(node["bounds"]) for node in buttons.values()}) != len(labels):
        raise AssertionError("Attachment buttons share a tap target")
    return buttons


def thumbnail_box(xml, index):
    # Sample inside the thumbnail immediately left of its square removal
    # button, even if a second row or a different density moves the tray.
    left, top, right, bottom = bounds_rect(app_button(xml, f"Remove photo {index}")["bounds"])
    return left - (right - left), top, right - left, bottom - top


def fixture_node(xml, filename=FIXTURE):
    # Some DocumentsUI versions describe the entire tile. API 35 uses a
    # nested title in both grid and list views. Tap the tile, not its preview.
    def selectable(node):
        package = node.get("package")
        if (package not in ("com.google.android.documentsui", "com.android.documentsui")
                or node.get("enabled") != "true" or node.get("focusable") != "true"):
            return False
        resource = node.get("resource-id", "")
        if resource == package + ":id/item_root":
            titles = [child.get("text") for child in node.iter("node")
                      if child.get("resource-id") == "android:id/title"]
            if titles:
                return node.get("clickable") == "true" and titles == [filename]
        return (node.get("class") in ("android.widget.LinearLayout", "android.widget.RelativeLayout", "android.widget.FrameLayout")
                and not resource.endswith(":id/preview_icon")
                and re.match(re.escape(filename) + r"(?:,|$)", node.get("content-desc", "")))

    return unique_node([node for node in ET.fromstring(xml).iter("node") if selectable(node)])


def shared_activity_resumed(activities):
    """Read current activity markers only, never a historical task entry."""
    top = re.findall(r"^\s*topResumedActivity\s*[:=]\s*(.*)$", activities, re.MULTILINE)
    resumed = top or re.findall(r"^\s*mResumedActivity\s*[:=]\s*(.*)$", activities, re.MULTILINE)
    component = re.compile(r"(?<![\w.])org\.jcode\.mobile/(?:\.JcodeActivity|org\.jcode\.mobile\.JcodeActivity)(?![\w.$])")
    return bool(resumed) and all(component.search(line) for line in resumed)


def blue_pixels(rgb):
    return sum(abs(r - 99) <= 24 and abs(g - 149) <= 24 and abs(b - 236) <= 24
               for r, g, b in zip(rgb[0::3], rgb[1::3], rgb[2::3]))


def changed_pixels(before, after):
    if len(before) != len(after) or len(before) % 3:
        raise AssertionError("Incompatible RGB evidence")
    return sum(max(abs(a - b) for a, b in zip(before[i:i + 3], after[i:i + 3])) > 35
               for i in range(0, len(before), 3))


class Acceptance:
    def __init__(self, args):
        self.args = args
        self.out = args.out.resolve()
        self.out.mkdir(parents=True, exist_ok=True)
        sdk = Path(os.environ.get("ANDROID_HOME", Path.home() / "Android/Sdk"))
        self.adb_path = str(sdk / "platform-tools/adb")
        self.checks = []
        self.metadata = {"serial": args.serial, "camera_requested": args.camera}
        self.width = self.height = None
        self.started = time.strftime("%m-%d %H:%M:%S.000")
        self.validated_emulator = False

    def run_command(self, command, timeout=45):
        result = subprocess.run(command, capture_output=True, timeout=timeout)
        with (self.out / "commands.log").open("a") as log:
            log.write(json.dumps(command) + f" -> {result.returncode}\n")
            log.write(result.stderr.decode(errors="replace") + "\n")
        result.check_returncode()
        return result.stdout

    def adb(self, *command):
        return self.run_command([self.adb_path, "-s", self.args.serial, *command])

    def text(self, *command):
        return self.adb(*command).decode(errors="replace").strip()

    def check(self, name, condition):
        self.checks.append({"name": name, "passed": bool(condition)})
        print(("PASS " if condition else "FAIL ") + name, flush=True)
        if not condition:
            raise AssertionError(name)

    def tap(self, x, y):
        self.adb("shell", "input", "tap", str(x), str(y))

    def tap_node(self, node):
        self.tap(*bounds_center(node["bounds"]))

    def capture(self, name):
        path = self.out / f"{name}.png"
        path.write_bytes(self.adb("exec-out", "screencap", "-p"))
        data = path.read_bytes()
        self.width, self.height = int.from_bytes(data[16:20], "big"), int.from_bytes(data[20:24], "big")
        tsv = self.run_command(["tesseract", str(path), "stdout", "tsv"], 30).decode()
        (self.out / f"{name}.tsv").write_text(tsv)
        words = [r for r in csv.DictReader(io.StringIO(tsv), delimiter="\t") if r.get("text", "").strip()]
        text = " ".join(r["text"] for r in words)
        (self.out / f"{name}.txt").write_text(text + "\n")
        return path, text, words

    def xml(self, name):
        # A cold DocumentsUI can briefly have no root. Never read a previous
        # screen's dump if uiautomator exits successfully without writing one.
        remote = "/sdcard/jcode-media-acceptance.xml"
        for attempt in range(3):
            result = self.text("shell", "uiautomator", "dump", remote)
            if remote in result:
                xml = self.text("shell", "cat", remote)
                (self.out / f"{name}.xml").write_text(xml)
                ET.fromstring(xml)
                return xml
            if attempt < 2:
                time.sleep(0.5)
        raise AssertionError(f"No fresh UI hierarchy for {name}: {result}")

    def crop_rgb(self, path, box):
        x, y, width, height = box
        return self.run_command(["magick", str(path), "-crop", f"{width}x{height}+{x}+{y}",
                                 "+repage", "-depth", "8", "rgb:-"])

    def shared_return(self, name):
        time.sleep(3)
        path, text, _ = self.capture(name)
        xml = self.xml(name)
        focus = self.text("shell", "dumpsys", "window", "windows")
        (self.out / f"{name}-window.txt").write_text(focus)
        activities = self.text("shell", "dumpsys", "activity", "activities")
        (self.out / f"{name}-activities.txt").write_text(activities)
        self.check(name + ": shared GPUI returned", shared_activity_resumed(activities)
                   and "Core" in text and "progress" in text)
        self.check(name + ": app alive", bool(self.text("shell", "pidof", PACKAGE)))
        return path, xml

    def dismiss_initial_keyboard(self):
        state = self.text("shell", "dumpsys", "input_method")
        (self.out / "initial-input-method.txt").write_text(state)
        if re.search(r"\bmInputShown=true\b", state):
            self.capture("initial-keyboard")
            self.adb("shell", "input", "keyevent", "KEYCODE_BACK")
            time.sleep(1)
            after = self.text("shell", "dumpsys", "input_method")
            (self.out / "initial-input-method-after-back.txt").write_text(after)
            self.check("Initial keyboard dismissed", not re.search(r"\bmInputShown=true\b", after))

    def choose_source(self, evidence_name, label):
        self.tap_node(app_button(self.xml(evidence_name + "-before"), "Add attachment"))
        time.sleep(1)
        self.capture(evidence_name)
        buttons = icon_buttons(self.xml(evidence_name), (CAMERA, LIBRARY, FILES))
        self.tap_node(buttons[label])

    def pick_document(self, name, source, filename):
        self.choose_source(name + "-attachment-menu", source)
        time.sleep(2)
        self.capture(name + "-picker")
        xml = self.xml(name + "-picker")
        try:
            node = fixture_node(xml, filename)
        except AssertionError:
            # Use real DocumentsUI navigation when Recent does not list the fixture.
            node = find_node(xml, lambda a: a.get("content-desc", "").lower() in ("show roots", "open navigation drawer"))
            self.tap_node(node)
            time.sleep(1)
            xml = self.xml(name + "-roots")
            if not any(n.get("text") == "Downloads" for n in ET.fromstring(xml).iter("node")):
                time.sleep(1)
                xml = self.xml(name + "-roots-loaded")
            self.capture(name + "-roots")
            self.tap_node(find_node(xml, lambda a: a.get("text") == "Downloads"))
            time.sleep(1)
            xml = self.xml(name + "-downloads")
            self.capture(name + "-downloads")
            node = fixture_node(xml, filename)
        self.tap_node(node)
        return self.shared_return(name + "-return")

    def exercise(self):
        self.check("Explicit serial is an emulator", self.text("shell", "getprop", "ro.kernel.qemu") == "1")
        self.validated_emulator = True
        self.metadata["apk_sha256"] = hashlib.sha256(self.args.apk.read_bytes()).hexdigest()
        self.metadata["sdk"] = self.text("shell", "getprop", "ro.build.version.sdk")
        self.metadata["settings_before"] = {key: self.text("shell", "settings", "get", "system", key)
                                             for key in ("user_rotation", "accelerometer_rotation")}
        self.adb("install", "-r", str(self.args.apk.resolve()))
        self.adb("shell", "am", "force-stop", PACKAGE)
        self.adb("shell", "am", "start", "-W", "-n", PACKAGE + "/.JcodeActivity", "--es", "gpui_demo", "todos")
        time.sleep(3)
        self.dismiss_initial_keyboard()
        self.shared_return("shared-demo")
        self.check("Portrait fixture layout applies", self.width < self.height)
        fixture = self.out / FIXTURE
        self.run_command(["magick", "-size", "96x64", "xc:#6395ec", "-quality", "95", str(fixture)])
        (self.out / FILE_FIXTURE).write_text("Offline attachment fixture.\n")
        for filename in (FIXTURE, FILE_FIXTURE):
            remote = "/sdcard/Download/" + filename
            self.adb("push", str(self.out / filename), remote)
            self.adb("shell", "am", "broadcast", "-a", "android.intent.action.MEDIA_SCANNER_SCAN_FILE",
                     "-d", "file://" + remote)
        time.sleep(2)
        gallery, xml = self.pick_document("gallery", LIBRARY, FIXTURE)
        rgb = self.crop_rgb(gallery, thumbnail_box(xml, 1))
        self.check("Blue fixture thumbnail exists in shared composer", blue_pixels(rgb) > len(rgb) // 3 * 0.45)
        if self.args.camera:
            self.choose_source("camera-attachment-menu", CAMERA)
            time.sleep(1)
            xml = self.xml("camera-modes")
            if any(node.get("package") == PACKAGE for node in ET.fromstring(xml).iter("node")):
                self.capture("camera-modes")
                modes = icon_buttons(xml, ("Take photo", "Record video"))
                self.tap_node(modes["Take photo"])
            time.sleep(3)
            self.capture("camera-open")
            xml = self.xml("camera-open")
            shutter = find_node(xml, lambda a: a.get("package") == "com.android.camera2"
                                and (a.get("resource-id", "").endswith(":id/shutter_button")
                                     or a.get("content-desc", "").lower() in ("shutter", "take photo")))
            self.check("Real external camera shutter available", bool(shutter))
            self.tap_node(shutter)
            time.sleep(2)
            self.capture("camera-review")
            xml = self.xml("camera-review")
            done = find_node(xml, lambda a: a.get("package") == "com.android.camera2"
                             and (a.get("resource-id", "").endswith(":id/done_button")
                                  or a.get("content-desc", "").lower() == "done" or a.get("text") == "Done"))
            self.tap_node(done)
            camera, xml = self.shared_return("camera-return")
            self.check("Gallery thumbnail retained after camera", blue_pixels(self.crop_rgb(camera, thumbnail_box(xml, 1))) > len(rgb) // 3 * 0.45)
            second = thumbnail_box(xml, 2)
            before_second, after_second = self.crop_rgb(gallery, second), self.crop_rgb(camera, second)
            self.check("Second camera thumbnail changes composer pixels",
                       changed_pixels(before_second, after_second) > len(after_second) // 3 * 0.35)
        _, xml = self.pick_document("file", FILES, FILE_FIXTURE)
        self.check("Named file attached alongside gallery photo", bool(app_button(xml, "Remove file " + FILE_FIXTURE))
                   and bool(app_button(xml, "Remove photo 1")))
        settings = {key: self.text("shell", "settings", "get", "system", key)
                    for key in self.metadata["settings_before"]}
        self.check("Orientation settings preserved", settings == self.metadata["settings_before"])
        logs = self.text("logcat", "-d", "-v", "threadtime", "-T", self.started)
        (self.out / "logcat.txt").write_text(logs)
        self.check("App and external camera have no observed crashes", not any(
            marker in logs for marker in ("Fatal signal", "FATAL EXCEPTION", "SecurityException", "Permission Denial")))

    def run(self):
        error = None
        try:
            self.exercise()
        except (Exception, KeyboardInterrupt) as exc:
            error = f"{type(exc).__name__}: {exc}"
            self.checks.append({"name": "Run completed", "passed": False, "error": error})
            if self.validated_emulator:
                for name, action in (("failure", lambda: self.capture("failure")),
                                     ("failure-xml", lambda: self.xml("failure")),
                                     ("failure-logcat", lambda: (self.out / "logcat.txt").write_text(
                                         self.text("logcat", "-d", "-v", "threadtime", "-T", self.started)))):
                    try:
                        action()
                    except Exception as evidence_error:
                        self.metadata[name + "_error"] = str(evidence_error)
        finally:
            result = {**self.metadata, "checks": self.checks, "passed": error is None,
                      "error": error, "full_parity": False, "release_accepted": False,
                      "media_sent_or_uploaded": False,
                      "remaining": ["physical device media", "video capture", "permission denial and cancellation", "release parity",
                                    *([] if self.args.camera else ["camera flow not requested"])]}
            (self.out / "result.json").write_text(json.dumps(result, indent=2) + "\n")
        if error:
            raise SystemExit(error)


def self_test():
    """Run synthetic selector/pixel/failure-report tests, without adb or devices."""
    import tempfile
    from types import SimpleNamespace

    current = "  topResumedActivity=ActivityRecord{abc u0 org.jcode.mobile/.JcodeActivity t42}\n"
    legacy = "    mResumedActivity: ActivityRecord{abc u0 org.jcode.mobile/org.jcode.mobile.JcodeActivity t42}\n"
    assert shared_activity_resumed(current) and shared_activity_resumed(legacy)
    for stale in ("ActivityRecord{abc org.jcode.mobile/.JcodeActivity t42}",
                  current.replace(".JcodeActivity t42", ".JcodeActivityOther t42"),
                  current.replace("org.jcode.mobile/", "org.jcode.mobile.other/"),
                  current.replace("org.jcode.mobile/.JcodeActivity", "com.android.camera2/.CameraActivity") + legacy,
                  "  topResumedActivity=null\n" + legacy):
        assert not shared_activity_resumed(stale), stale
    assert bounds_center("[10,20][30,60]") == (20, 40)
    for invalid in ("", "[1,1][1,2]", "[-1,0][2,2]", "[3,4][2,5]"):
        try:
            bounds_center(invalid)
        except AssertionError:
            pass
        else:
            raise AssertionError("Invalid bounds accepted")
    def button(label, x):
        return (f'<node package="{PACKAGE}" content-desc="{label}" enabled="true" '
                f'clickable="true" text="" bounds="[{x},10][{x + 44},54]"/>')

    labels = (CAMERA, LIBRARY, FILES)
    menu = "<hierarchy>" + "".join(button(label, i * 50) for i, label in enumerate(labels)) + "</hierarchy>"
    assert bounds_center(icon_buttons(menu, labels)[FILES]["bounds"]) == (122, 32)
    assert thumbnail_box(button("Remove photo 1", 100), 1) == (56, 10, 44, 44)
    modes = "<hierarchy>" + button("Take photo", 0) + button("Record video", 50) + "</hierarchy>"
    assert len(icon_buttons(modes, ("Take photo", "Record video"))) == 2
    for bad in (menu.replace(FILES, "Attach files"), menu.replace(PACKAGE, "other", 1),
                menu.replace('clickable="true"', 'clickable="false"', 1),
                menu.replace('text=""', 'text="Camera"', 1),
                menu.replace(button(FILES, 100), button(FILES, 50)),
                menu.replace("</hierarchy>", button(LIBRARY, 150) + "</hierarchy>")):
        try:
            icon_buttons(bad, labels)
        except AssertionError:
            pass
        else:
            raise AssertionError("Incorrect icon-only action accepted")
    node = ('<node package="com.google.android.documentsui" class="android.widget.LinearLayout" '
            'enabled="true" focusable="true" '
            'content-desc="jcode-emulator-photo.jpg, 359 B, 11:20 PM" bounds="[1,2][5,8]"/>')
    preview = ('<node package="com.google.android.documentsui" class="android.widget.FrameLayout" '
               'enabled="true" focusable="true" clickable="true" '
               'resource-id="com.google.android.documentsui:id/preview_icon" '
               'content-desc="Preview the file jcode-emulator-photo.jpg" bounds="[3,2][5,4]"/>')
    nested = "<hierarchy>" + node.replace("/>", ">" + preview + "</node>") + "</hierarchy>"
    assert fixture_node(nested)["bounds"] == "[1,2][5,8]"
    assert fixture_node(nested.replace(FIXTURE, FILE_FIXTURE), FILE_FIXTURE)["bounds"] == "[1,2][5,8]"
    tile = ('<node package="com.google.android.documentsui" class="androidx.cardview.widget.CardView" '
            'resource-id="com.google.android.documentsui:id/item_root" enabled="true" focusable="true" '
            'clickable="true" bounds="[1,2][5,8]">' + preview +
            f'<node resource-id="android:id/title" text="{FIXTURE}"/></node>')
    assert fixture_node(tile)["bounds"] == "[1,2][5,8]"
    row = tile.replace("androidx.cardview.widget.CardView", "android.widget.LinearLayout")
    assert fixture_node(row.replace(FIXTURE, FILE_FIXTURE), FILE_FIXTURE)["bounds"] == "[1,2][5,8]"
    try:
        fixture_node("<hierarchy>" + preview + "</hierarchy>")
    except AssertionError:
        pass
    else:
        raise AssertionError("Preview-only action accepted as file tile")
    assert fixture_node("<hierarchy>" + node + "</hierarchy>")["bounds"] == "[1,2][5,8]"
    for xml in ("<hierarchy/>", "<hierarchy>" + node + node + "</hierarchy>",
                "<hierarchy>" + node + tile + "</hierarchy>", tile.replace('enabled="true"', 'enabled="false"', 1),
                row.replace('clickable="true"', 'clickable="false"', 1),
                tile.replace(":id/item_root", ":id/preview_icon"), tile.replace(FIXTURE, FIXTURE + ".bak"),
                "<hierarchy>" + node.replace(".jpg,", ".jpg.bak,") + "</hierarchy>",
                "<hierarchy>" + node.replace("com.google.android.documentsui", "wrong.package") + "</hierarchy>"):
        try:
            fixture_node(xml)
        except AssertionError:
            pass
        else:
            raise AssertionError("Missing/ambiguous/nonfixture selection accepted")
    assert blue_pixels(bytes([99, 149, 236]) * 20) == 20
    assert blue_pixels(bytes([0, 0, 0]) * 20) == 0
    assert changed_pixels(bytes([0, 0, 0]) * 20, bytes([99, 149, 236]) * 20) == 20
    assert changed_pixels(bytes([99, 149, 236]) * 20, bytes([99, 149, 236]) * 20) == 0
    with tempfile.TemporaryDirectory(prefix="media-acceptance-test-") as temporary:
        runner = Acceptance(SimpleNamespace(out=Path(temporary), serial="synthetic", camera=True))
        from unittest.mock import patch
        calls = []
        runner.capture = lambda name: calls.append(("capture", name))
        runner.adb = lambda *args: calls.append(args)
        def dump(*args):
            calls.append(args)
            return next(responses)

        runner.text = dump
        remote = "/sdcard/jcode-media-acceptance.xml"
        responses = iter(("ERROR: null root node", "UI hierarchy dumped to: " + remote, menu))
        with patch("time.sleep"):
            assert runner.xml("cold") == menu
        assert [args[1] for args in calls] == ["uiautomator", "uiautomator", "cat"]
        calls.clear()
        responses = iter(["ERROR: null root node"] * 3)
        with patch("time.sleep"):
            try:
                runner.xml("missing")
            except AssertionError as error:
                assert "No fresh UI hierarchy" in str(error)
            else:
                raise AssertionError("Stale UI hierarchy accepted")
        assert not any(args[1] == "cat" for args in calls)
        calls.clear()
        states = iter(("mInputShown=true", "mInputShown=false"))
        runner.text = lambda *args: next(states)
        with patch("time.sleep"):
            runner.dismiss_initial_keyboard()
        assert calls == [("capture", "initial-keyboard"), ("shell", "input", "keyevent", "KEYCODE_BACK")]
        calls.clear()
        runner.text = lambda *args: "mInputShown=false"
        runner.dismiss_initial_keyboard()
        assert not calls
        runner.exercise = lambda: (_ for _ in ()).throw(AssertionError("camera unavailable"))
        try:
            runner.run()
        except SystemExit:
            pass
        else:
            raise AssertionError("Unavailable camera reported success")
        result = json.loads((Path(temporary) / "result.json").read_text())
        assert not result["passed"] and not result["full_parity"]
        assert not result["release_accepted"] and "camera unavailable" in result["error"]
    print("PASS synthetic icon buttons, fixture selectors, ambiguity, pixels, and camera failure reporting")


def main():
    if sys.argv[1:] == ["--self-test"]:
        return self_test()
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", required=True, help="Explicit disposable emulator serial")
    parser.add_argument("--apk", required=True, type=Path, help="Shared GPUI debug APK")
    parser.add_argument("--out", required=True, type=Path, help="Evidence output directory")
    parser.add_argument("--camera", action="store_true", help="Require real external-camera completion")
    args = parser.parse_args()
    if not args.apk.is_file():
        parser.error("--apk must be an existing file")
    Acceptance(args).run()


if __name__ == "__main__":
    main()
