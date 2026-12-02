#!/usr/bin/env python3
"""Measure the native search command with controlled Telegram history and real local storage."""
import argparse
import contextlib
import json
import os
import secrets
import shutil
import signal
import sys
import urllib.request
import xml.etree.ElementTree as ET
import math
from pathlib import Path
import platform
import re
import statistics
import subprocess
import tempfile
import time


def is_mounted(volume):
    listing = subprocess.run(["/sbin/mount"], check=True, timeout=10, capture_output=True, text=True)
    return f" on {volume} (" in listing.stdout


@contextlib.contextmanager
def temporary_profile(mount):
    root = Path(tempfile.mkdtemp(prefix="td-search-measure-")).resolve()
    try:
        yield root
    finally:
        if mount and is_mounted(root / "local-dav-volume"):
            print(f"Retained fixture because its temporary mount is still attached: {root}", file=sys.stderr)
        else:
            shutil.rmtree(root)


def distribution(samples):
    ordered = sorted(samples)
    return {"n": len(samples), "p50Ms": round(statistics.median(ordered), 2),
            "p95Ms": round(ordered[math.ceil(len(ordered) * .95) - 1], 2)}


def client_trial(call, root, count, repetitions, mount, retain_session, rclone):
    # The inventory path applies the same cap as production. The local servers
    # receive that retained projection as their controlled Telegram boundary.
    listing = call("inventory_list", owner="101", source="history.json")
    retained = listing["rows"]
    if len(retained) != min(count, 50_000):
        raise RuntimeError("inventory returned an unexpected projected row count")
    complete = count <= 50_000
    call("api_seed_catalog", folders=[{"id":None, "name":"Saved Messages"}], complete=complete,
         files=[{"id":row["id"], "name":f"Roadmap {row['id']:06}.pdf", "folder":None,
                 "size":5, "created":"2026-10-01T00:00:00Z", "mime":"application/pdf"} for row in retained])
    key = secrets.token_hex(24)
    token = secrets.token_hex(32)
    api = call("start_api", key=key)["url"]
    dav_root = call("start_webdav", token=token, catalogFixture=True, retainSession=retain_session)["url"] + "/dav/" + token + "/"
    dav = dav_root + "Saved%20Messages/"
    client = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    timings = {}
    for name, route in [("list", "/api/v1/files?limit=1"), ("search", "/api/v1/files/search?q=Roadmap%20000002"),
                        ("stats", "/api/v1/storage/stats"), ("dav", None)]:
        samples = []
        for _ in range(repetitions):
            start = time.perf_counter()
            request = (urllib.request.Request(api + route, headers={"X-API-Key":key}) if route else
                       urllib.request.Request(dav, method="PROPFIND", headers={"Depth":"1"}))
            with client.open(request,timeout=180) as response:
                if route:
                    payload = json.load(response)
                    if name == "stats" and (payload["complete"] != complete or payload["total_file_count"] != len(retained)):
                        raise RuntimeError("incorrect REST statistics")
                    if name == "list" and (payload["complete"] != complete or len(payload["data"]) != 1):
                        raise RuntimeError("incorrect REST listing")
                    if name == "search" and (len(payload) != 1 or payload[0]["id"] != 2):
                        raise RuntimeError("incorrect REST search result")
                else:
                    listed = 0
                    for _, element in ET.iterparse(response,events=("end",)):
                        if element.tag == "{DAV:}response":
                            listed += 1
                            element.clear()
                    if response.status != 207 or listed != len(retained)+1:
                        raise RuntimeError("incorrect WebDAV folder listing")
            samples.append((time.perf_counter()-start)*1000)
        timings[name] = distribution(samples)
    if rclone:
        # Use an isolated config and pass the temporary URL only in the child environment.
        env = {"PATH":os.defpath, "RCLONE_CACHE_DIR":str(root / "rclone-cache"), "RCLONE_CONFIG_FIXTURE_TYPE":"webdav",
               "RCLONE_CONFIG_FIXTURE_URL":dav_root, "RCLONE_CONFIG_FIXTURE_VENDOR":"other"}
        start = time.perf_counter()
        command = [str(rclone), "--config", os.devnull, "--retries", "1", "--low-level-retries", "1",
                   "lsjson", "fixture:Saved Messages", "--files-only", "--no-modtime", "--no-mimetype"]
        run = subprocess.run(command, env=env, capture_output=True, text=True, timeout=180)
        if run.returncode:
            raise RuntimeError(f"WebDAV client exited with code {run.returncode}")
        entries = json.loads(run.stdout)
        actual = {(row["Path"], row["Size"]) for row in entries}
        expected = {(f"Roadmap {row['id']:06}.pdf", 5) for row in retained}
        if len(entries) != len(expected) or actual != expected:
            raise RuntimeError("WebDAV client did not return every expected filename and size")
        timings["rcloneReadMs"] = round((time.perf_counter()-start)*1000, 2)
    if mount:
        if platform.system() != "Darwin":
            raise RuntimeError("the mounted-client journey uses macOS mount_webdav")
        volume = root / "local-dav-volume"
        volume.mkdir()
        try:
            subprocess.run(["/sbin/mount_webdav", "-o", "rdonly,nobrowse", dav_root, str(volume)],
                           check=True, timeout=60)
            start = time.perf_counter()
            # An OS filesystem client can keep a directory read blocked after its server stops.
            probe = subprocess.Popen([sys.executable, "-I", "-c",
                "import os,sys\nwith os.scandir(sys.argv[1]) as rows:\n print(sum(r.name.startswith('Roadmap ') for r in rows))",
                str(volume / "Saved Messages")], stdout=subprocess.PIPE, text=True)
            try:
                result, _ = probe.communicate(timeout=45)
            except subprocess.TimeoutExpired as error:
                probe.kill()
                raise RuntimeError("macOS did not enumerate the mounted test library within 45 seconds") from error
            if probe.returncode != 0:
                raise RuntimeError("mounted directory enumeration failed")
            files = int(result)
            if files != len(retained):
                raise RuntimeError("mounted client did not see all projected files")
            timings["mountedReadMs"]=round((time.perf_counter()-start)*1000,2)
        finally:
            if is_mounted(volume):
                subprocess.run(["/sbin/umount", str(volume)], check=True, timeout=15)
    return {"files":count, "projected":len(retained), "complete":complete, "milliseconds":timings}


def trial(driver, count, repetitions, clients=False, mount=False, retain_session=True, rclone=None):
    with temporary_profile(mount) as root:
        (root / ".native-e2e-fixture").write_text("telegram-drive-synthetic-e2e\n", encoding="utf-8")
        history = {"highwater": count, "rows": [
            {"id": n, "name": f"Roadmap {n:06}.pdf"} for n in range(1, count + 1)]}
        (root / "history.json").write_text(json.dumps(history), encoding="utf-8")
        args = [str(driver), str(root)]
        if platform.system() == "Darwin":
            args = ["/usr/bin/time", "-l", *args]
        with (root / "measure.log").open("w+") as log, subprocess.Popen(
                args, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True,
                start_new_session=os.name == "posix") as child:
            def call(command, **fields):
                child.stdin.write(json.dumps({"command": command, **fields}) + "\n")
                child.stdin.flush()
                line = child.stdout.readline()
                if not line:
                    raise RuntimeError(f"native process exited during {command}")
                reply = json.loads(line)
                if not reply["ok"]:
                    raise RuntimeError(f"{command}: {reply.get('error')}")
                return reply["value"]

            try:
                if json.loads(child.stdout.readline()) != {"ready": True}:
                    raise RuntimeError("fixture did not initialize")
                call("seed_account", owner=101)
                if clients:
                    results = client_trial(call,root,count,repetitions,mount,retain_session,rclone)
                    child.stdin.write('{"command":"shutdown"}\n')
                    child.stdin.flush()
                    if child.wait(timeout=30) != 0:
                        raise RuntimeError("native server process failed at shutdown")
                    return results
                params = {"owner": "101", "folders": [7], "source": "history.json",
                          "query": {"query": "Roadmap", "limit": 256}}
                times = []
                reference = None
                for _ in range(repetitions + 1):
                    before = time.perf_counter()
                    result = call("search_inventory", **params)
                    times.append((time.perf_counter() - before) * 1000)
                    observed = {k: result[k] for k in ("indexId", "complete", "total", "historyCalls", "lookupBatches")}
                    if reference is None:
                        reference = observed
                    elif observed != reference:
                        raise RuntimeError("unchanged warm search changed its generation, coverage or source cost")
                    if result["total"] != min(count, 50_000) or len(result["files"]) != min(count, 256):
                        raise RuntimeError("unexpected result count")
                    if count > 50_000 and result["complete"]:
                        raise RuntimeError("above-cap corpus incorrectly reported complete")
                child.stdin.write('{"command":"shutdown"}\n')
                child.stdin.flush()
                if child.wait(timeout=30) != 0:
                    raise RuntimeError("native search process failed at shutdown")
            finally:
                if child.poll() is None:
                    if os.name == "posix":
                        os.killpg(child.pid, signal.SIGKILL)
                    else:
                        child.kill()
                    child.wait(timeout=10)
            log.seek(0)
            peak = re.search(r"^\s*(\d+)\s+maximum resident set size",log.read(),re.M)
        return {"cold": times[0], "warm": times[1:], "peakRssBytes": int(peak[1]) if peak else None,
                "complete": result["complete"], "total": result["total"], "historyCalls": result["historyCalls"],
                "lookups": result["lookupBatches"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--driver", required=True, type=Path)
    parser.add_argument("--counts", type=int, nargs="+", default=[10000,50000,50001])
    parser.add_argument("--cold-runs", type=int, default=3)
    parser.add_argument("--warm-runs", type=int, default=20)
    parser.add_argument("--clients", action="store_true", help="measure REST requests and WebDAV PROPFIND")
    parser.add_argument("--rclone", type=Path, help="verify every fixture filename and byte size through an installed WebDAV client")
    parser.add_argument("--mount", action="store_true", help="also read a disposable macOS read-only WebDAV mount")
    parser.add_argument("--session-store-only", action="store_true", help="benchmark the signed-in owner lookup from persisted SQLite without a retained app session")
    args = parser.parse_args()
    if args.rclone and not args.clients:
        parser.error("--rclone requires --clients")
    if args.mount and not args.clients:
        parser.error("--mount requires --clients")
    if min(args.cold_runs,args.warm_runs,*args.counts) < 1:
        parser.error("counts and run counts must be positive")
    report = {"platform": platform.platform(), "cpu": platform.machine(), "results": []}
    if args.clients:
        report["session"] = "persisted SQLite only" if args.session_store_only else "retained native session"
    for count in args.counts:
        if args.clients:
            report["results"].append(trial(args.driver.resolve(),count,args.warm_runs,True,args.mount,not args.session_store_only,args.rclone.resolve() if args.rclone else None))
            continue
        trials = [trial(args.driver.resolve(), count, args.warm_runs) for _ in range(args.cold_runs)]
        peak = [t["peakRssBytes"] for t in trials if t["peakRssBytes"] is not None]
        report["results"].append({"files":count,"coldFirstPage":distribution([t["cold"] for t in trials]),
            "warmFirstPage":distribution([n for t in trials for n in t["warm"]]), "maxRssBytes":max(peak,default=None),
            "peakRssBytes":{"samples":peak,"n":len(peak),
                "p50":statistics.median(peak) if peak else None,
                "p95":sorted(peak)[math.ceil(len(peak)*.95)-1] if peak else None},
            **{key:trials[0][key] for key in ("complete","total","historyCalls","lookups")}})
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
