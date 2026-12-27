#!/usr/bin/env python3
"""Upload a distribution-signed .ipa to App Store Connect (TestFlight) from
Linux via the documented Build Uploads API. No Transporter, no Mac.

Usage: asc_upload.py path/to/App.ipa [--discord-visuals-file PATH | --discord-notes-file PATH | --no-discord]
Finds the app by the .ipa's bundle id; version/build come from Info.plist.
"""
import hashlib, io, os, plistlib, subprocess, sys, time, urllib.request, zipfile, json
import asc


def info_plist(ipa):
    with zipfile.ZipFile(ipa) as z:
        name = next(n for n in z.namelist() if n.count("/") == 2 and n.endswith(".app/Info.plist"))
        return plistlib.loads(z.read(name))


def must(status, data, what):
    if status >= 300:
        sys.exit(f"{what} failed ({status}): {json.dumps(data)[:1500]}")
    return data


def stage_discord(app_id, build, notes_file, visuals_file=None, *, blob):
    try:
        import testflight_release as tf
        import testflight_watch
        import discord_visuals

        if app_id != tf.APP:
            raise SystemExit("Discord options are only available for the Jcode Mobile app")
        if visuals_file is not None:
            import discord_media

            with open(visuals_file, 'rb') as fh:
                bundle = discord_media.read_bundle(fh)
            if not isinstance(bundle, dict) or bundle.get('ipa_sha256') != hashlib.sha256(blob).hexdigest():
                raise ValueError('Visual bundle is for a different signed IPA')
            if bundle.get('no_visual', {}) != discord_visuals.reviewed_reasons(build, bundle['notes']):
                raise ValueError('Reviewed Discord explanations changed. Package the visuals again.')
            testflight_watch.prepare(tf.state_root(None), build, bundle=bundle, execute=True)
            return
        notes = None
        if notes_file is not None:
            with open(notes_file, encoding="utf-8") as fh:
                notes = fh.read()
            reasons = discord_visuals.reviewed_reasons(build, notes)
            if reasons:
                summary = {'build_number': build, 'notes': notes.strip(), 'no_visual': reasons}
                testflight_watch.prepare(tf.state_root(None), build, bundle=summary, execute=True)
                return
        testflight_watch.prepare(tf.state_root(None), build, notes, execute=True)
    except Exception:
        # File and host errors may contain sensitive details. Never echo the notes.
        raise SystemExit("Discord staging failed. Check the item plan, notes or reviewed visuals, build and announcement host before retrying.") from None


def main(ipa, *, discord_notes_file=None, discord_visuals_file=None, no_discord=False):
    if sum((no_discord, discord_notes_file is not None, discord_visuals_file is not None)) > 1:
        raise SystemExit("Choose only one Discord option")
    # The build output path can be reused while a release is being reviewed.
    # Validate, stage and send a single snapshot, never a replacement IPA.
    with open(ipa, 'rb') as fh:
        blob = fh.read()
    info = info_plist(io.BytesIO(blob))
    bundle, version, build = info["CFBundleIdentifier"], info["CFBundleShortVersionString"], info["CFBundleVersion"]
    apps = must(*asc.call("GET", f"/v1/apps?filter[bundleId]={bundle}"), "find app")["data"]
    if not apps:
        sys.exit(f"no App Store Connect app record for {bundle}; create it in the web UI first")
    app_id = apps[0]["id"]
    if bundle == 'sh.jcode.mobile.rust' and 'JcodeTestFlightOrdinal' not in info:
        raise SystemExit('Missing TestFlight ordinal. Rebuild with --testflight.')
    if "JcodeTestFlightOrdinal" in info:
        from testflight_ordinal import APP, next_ordinal, valid_ordinal

        if len(apps) != 1 or app_id != APP:
            raise SystemExit("TestFlight ordinal is only valid for Jcode Mobile")
        stamp = info["JcodeTestFlightOrdinal"]
        if not valid_ordinal(stamp):
            raise SystemExit("Invalid TestFlight ordinal. Rebuild the IPA.")
        try:
            expected = next_ordinal(asc.call)
        except (OSError, ValueError) as exc:
            raise SystemExit(f"Cannot verify TestFlight ordinal: {exc}") from None
        if stamp != str(expected):
            raise SystemExit(f"Stale TestFlight ordinal. Rebuild the IPA for #{expected}.")
    if bundle == 'sh.jcode.mobile.rust':
        from testflight_source import verify_upload

        try:
            verify_upload(info)
        except (OSError, ValueError, subprocess.CalledProcessError) as exc:
            raise SystemExit(f'Cannot verify TestFlight source: {exc}') from None
    if discord_notes_file is not None or discord_visuals_file is not None or no_discord:
        stage_discord(app_id, build, discord_notes_file, discord_visuals_file, blob=blob)
    print(f"app {app_id} {bundle} {version} ({build})")

    upload = must(*asc.call("POST", "/v1/buildUploads", {"data": {
        "type": "buildUploads",
        "attributes": {"cfBundleShortVersionString": version, "cfBundleVersion": build, "platform": "IOS"},
        "relationships": {"app": {"data": {"type": "apps", "id": app_id}}},
    }}), "create buildUpload")["data"]

    size = len(blob)
    f = must(*asc.call("POST", "/v1/buildUploadFiles", {"data": {
        "type": "buildUploadFiles",
        "attributes": {"assetType": "ASSET", "fileName": os.path.basename(ipa), "fileSize": size, "uti": "com.apple.ipa"},
        "relationships": {"buildUpload": {"data": {"type": "buildUploads", "id": upload["id"]}}},
    }}), "reserve file")["data"]

    ops = f["attributes"].get("uploadOperations") or []
    for i, op in enumerate(ops):
        part = blob[op["offset"]: op["offset"] + op["length"]]
        headers = {h["name"]: h["value"] for h in op.get("requestHeaders") or []}
        req = urllib.request.Request(op["url"], data=part, method=op.get("method", "PUT"), headers=headers)
        with urllib.request.urlopen(req) as r:
            r.read()
        print(f"  part {i + 1}/{len(ops)} ok")

    must(*asc.call("PATCH", f"/v1/buildUploadFiles/{f['id']}", {"data": {
        "type": "buildUploadFiles", "id": f["id"],
        "attributes": {"uploaded": True, "sourceFileChecksums": {"file": {"hash": hashlib.md5(blob).hexdigest(), "algorithm": "MD5"}}},
    }}), "commit file")

    for _ in range(120):
        s, d = asc.call("GET", f"/v1/buildUploads/{upload['id']}")
        state = d.get("data", {}).get("attributes", {}).get("state", {})
        st = state.get("state") if isinstance(state, dict) else state
        print("  state:", st)
        if st in ("COMPLETE", "FAILED"):
            for e in state.get("errors", []):
                print("ERROR", e.get("code"), e.get("description"))
            return 0 if st == "COMPLETE" else 1
        time.sleep(15)
    return 1


def cli(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if len(argv) == 1 and not argv[0].startswith("-"):
        return main(argv[0])

    import argparse
    parser = argparse.ArgumentParser(description="Upload a signed IPA to TestFlight.", allow_abbrev=False)
    parser.add_argument("ipa", metavar="IPA")
    discord = parser.add_mutually_exclusive_group()
    discord.add_argument("--discord-visuals-file", metavar="PATH",
                         help="Stage reviewed notes and before/after media matching the build plan")
    discord.add_argument("--discord-notes-file", metavar="PATH",
                         help="Stage plain UTF-8 changes in plan order. Discord adds the reviewed no_visual reasons")
    discord.add_argument("--no-discord", action="store_true", help="Skip Discord announcements for this build")
    return main(**vars(parser.parse_args(argv)))


if __name__ == "__main__":
    sys.exit(cli())
