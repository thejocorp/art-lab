#!/usr/bin/env python3
"""A tiny Art Lab worker, standard library only (docs/WORKER-CONTRACT.md).

It registers, takes jobs of its classes, "works" (the example copies the first
input picture), reports progress and hands the result back, or fails the job.
Replace do_job() with real work: ComfyUI, Voice Lab, a reels render, ...

    ARTLAB_URL=http://127.0.0.1:8642 ARTLAB_TOKEN=alw_... python3 worker.py --classes test
    python3 worker.py --classes comfyui --capacity 1 --once

The token comes from `artlab-server add-worker --id NAME` or POST /api/workers.
"""
import argparse
import json
import os
import sys
import time
import urllib.error
import urllib.request
import uuid

BASE = os.environ.get("ARTLAB_URL", "http://127.0.0.1:8642").rstrip("/")
TOKEN = os.environ.get("ARTLAB_TOKEN", "")


class Gone(Exception):
    """The job is not ours any more (cancelled, taken away): stop working on it."""


def call(method, path, body=None, data=None, content_type=None):
    """One HTTP call with the worker token. Returns (status, parsed JSON or bytes)."""
    if body is not None:
        data = json.dumps(body).encode()
        content_type = "application/json"
    req = urllib.request.Request(BASE + path, data=data, method=method)
    req.add_header("Authorization", "Bearer " + TOKEN)
    if content_type:
        req.add_header("Content-Type", content_type)
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            raw = r.read()
            status = r.status
            kind = r.headers.get("Content-Type", "")
    except urllib.error.HTTPError as e:
        raw = e.read()
        status = e.code
        kind = e.headers.get("Content-Type", "")
    if status == 401:
        sys.exit("The worker token is not valid: " + raw.decode(errors="replace"))
    if kind.startswith("application/json"):
        return status, json.loads(raw or b"null")
    return status, raw


def register(classes, capacity):
    status, reg = call("POST", "/api/v1/workers/register", {"classes": classes, "capacity": capacity})
    if status != 200:
        sys.exit("register failed: %s" % reg)
    if reg.get("contract") != 1:
        sys.exit("the server speaks contract %s, this worker speaks 1" % reg.get("contract"))
    kinds = ", ".join(k["id"] for k in reg["kinds"]) or "(none: no kind has these classes)"
    print("registered as %s; kinds: %s; heartbeat every %s s" % (reg["worker_id"], kinds, reg["heartbeat_secs"]))
    return reg


def claim(wait_secs=20):
    status, job = call("POST", "/api/v1/workers/claim", {"wait_secs": wait_secs})
    if status == 204:
        return None
    if status != 200:
        print("claim failed: %s" % job)
        time.sleep(5)
        return None
    return job


def progress(job_id, percent=None, stage=None):
    body = {}
    if percent is not None:
        body["percent"] = int(percent)
    if stage:
        body["stage"] = stage
    status, ans = call("POST", "/api/v1/workers/jobs/%s/progress" % job_id, body)
    if status == 409:
        raise Gone(ans.get("error", "not ours"))
    return ans


def heartbeat(running):
    status, ans = call("POST", "/api/v1/workers/heartbeat", {"running": running})
    return ans.get("stop", []) if status == 200 else []


def fetch_input(inp):
    """The bytes of an input file (by URL with the token)."""
    status, data = call("GET", inp["url"])
    if status != 200:
        raise RuntimeError("input %s not readable: %s" % (inp["asset_id"], status))
    return data


def result(job_id, files, meta):
    """Upload result files: a list of (file name, bytes, mime)."""
    boundary = "----artlab-" + uuid.uuid4().hex
    parts = []
    parts.append(("--%s\r\nContent-Disposition: form-data; name=\"meta\"\r\n\r\n" % boundary).encode()
                 + json.dumps(meta).encode() + b"\r\n")
    for name, data, mime in files:
        parts.append(("--%s\r\nContent-Disposition: form-data; name=\"file\"; filename=\"%s\"\r\n"
                      "Content-Type: %s\r\n\r\n" % (boundary, name, mime)).encode() + data + b"\r\n")
    parts.append(("--%s--\r\n" % boundary).encode())
    status, ans = call("POST", "/api/v1/workers/jobs/%s/result" % job_id,
                       data=b"".join(parts), content_type="multipart/form-data; boundary=" + boundary)
    if status == 409:
        raise Gone(ans.get("error", "not ours"))
    if status != 200:
        raise RuntimeError("result refused: %s" % ans)
    return ans


def fail(job_id, error, retryable=False):
    call("POST", "/api/v1/workers/jobs/%s/fail" % job_id, {"error": str(error)[:500], "retryable": retryable})


def do_job(job):
    """The work. Returns (files, meta). Call progress() at least every heartbeat_secs."""
    inputs = job.get("inputs", [])
    if not inputs:
        raise RuntimeError("this example needs an input picture (kind %s gave none)" % job["kind"])
    progress(job["id"], 10, "Fetching the picture")
    data = fetch_input(inputs[0])
    progress(job["id"], 60, "Echoing it back")
    time.sleep(0.5)  # real work goes here
    return [("echo.png", data, inputs[0].get("mime", "image/png"))], {"engine": "python-echo", "model": "copy"}


def main():
    ap = argparse.ArgumentParser(description="A tiny Art Lab worker")
    ap.add_argument("--classes", default="test", help="comma-separated worker classes (default: test)")
    ap.add_argument("--capacity", type=int, default=1)
    ap.add_argument("--once", action="store_true", help="do one job and stop (smoke test)")
    args = ap.parse_args()
    if not TOKEN:
        sys.exit("set ARTLAB_TOKEN (from: artlab-server add-worker --id NAME)")
    register([c.strip() for c in args.classes.split(",") if c.strip()], args.capacity)
    while True:
        job = claim(wait_secs=20)
        if job is None:
            continue
        print("job %s (%s), attempt %s" % (job["id"], job["kind"], job["attempt"]))
        try:
            files, meta = do_job(job)
            done = result(job["id"], files, meta)
            print("  done: %s" % done.get("status_line"))
        except Gone as e:
            print("  stopped: %s" % e)
        except Exception as e:  # noqa: BLE001 - any failure is reported to the server
            print("  failed: %s" % e)
            fail(job["id"], e, retryable=False)
        if args.once:
            break


if __name__ == "__main__":
    main()
