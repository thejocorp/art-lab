#!/usr/bin/env python3
"""Art Lab worker for Voice Lab (port 8190). Standard library only, Python 3.11+.

Registers with class "voice", capacity 1, and serves three job kinds (deploy/jobkinds.voice.toml.example):

    speech         POST /tts  JSON                      -> wav
    voice_convert  POST /vc   audio bytes, ?mode=...    -> wav
    sound_effect   POST /sfx  JSON                      -> wav

While Voice Lab works the worker sends Art Lab a progress line every few seconds (Voice Lab's /progress
stage in plain words). Voice Lab cannot stop a call: when Art Lab answers 409 (the job was cancelled) the
worker stops waiting, drops the result and takes no new job until Voice Lab is free again.

    ARTLAB_URL=http://127.0.0.1:8642 ARTLAB_TOKEN_FILE=~/.config/artlab-voice/artlab.token \\
        python3 workers/voicelab/worker.py

Environment (the tokens are never printed or logged):
    ARTLAB_URL           Art Lab base URL (default http://127.0.0.1:8642)
    ARTLAB_TOKEN_FILE    file with the worker token (mode 600), or ARTLAB_TOKEN
    VOICELAB_URL         default http://127.0.0.1:8190
    VOICELAB_TOKEN_FILE  default ~/.config/artlab-voice/voicelab.token, or VOICELAB_TOKEN
    VOICE_PROGRESS_SECS  longest pause between progress lines (default 5, never above heartbeat_secs)
    VOICELAB_DOWN_WAIT   seconds to wait before taking a job again after Voice Lab was down (default 20)
"""
import argparse
import json
import os
import shlex
import subprocess
import stat
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid

KINDS = ("speech", "voice_convert", "sound_effect")
CLASS = "voice"
DOWN_TEXT = "Voice Lab is not running. Start it and the job tries again."
CONSENT_TEXT = "Only the owner's own voice is allowed until consent rows exist."
# Names that mean "the user's own voice". Voice Lab always converts into the user's voice, so anything else is another person.
OWN_VOICE = {"", "owner", "own", "me", "my voice"}
# What Voice Lab is doing, in plain words, when its /progress has no stage of its own.
DOING = {
    "speech": "making the voice",
    "voice_convert": "changing the voice",
    "sound_effect": "making the sound",
}


class Gone(Exception):
    """The job is not ours any more (cancelled, taken away): stop and drop the result."""


class JobFailed(Exception):
    """Report this to Art Lab with the given text."""

    def __init__(self, text, retryable=False):
        super().__init__(text)
        self.text = text
        self.retryable = retryable


class VoiceLabDown(JobFailed):
    def __init__(self):
        super().__init__(DOWN_TEXT, retryable=True)


def log(text):
    print(text, flush=True)


def read_secret(env_name, file_env, default_file=None):
    """A token: from the file named by file_env, else from env_name, else from default_file. '' = none."""
    named = os.environ.get(file_env)
    if not named and os.environ.get(env_name, "").strip():
        return os.environ[env_name].strip()
    path = named or default_file
    if not path:
        return ""
    path = os.path.expanduser(path)
    try:
        if os.stat(path).st_mode & (stat.S_IRWXG | stat.S_IRWXO):
            log("warning: %s is readable by others; run: chmod 600 %s" % (path, path))
        with open(path, encoding="utf-8") as f:
            return f.read().strip()
    except FileNotFoundError:
        if named:
            sys.exit("%s names a file that is not there: %s" % (file_env, path))
        return ""
    except OSError as e:
        sys.exit("cannot read %s: %s" % (path, e.strerror))


class Config:
    def __init__(self):
        self.artlab = os.environ.get("ARTLAB_URL", "http://127.0.0.1:8642").rstrip("/")
        self.artlab_token = read_secret("ARTLAB_TOKEN", "ARTLAB_TOKEN_FILE")
        self.voicelab = os.environ.get("VOICELAB_URL", "http://127.0.0.1:8190").rstrip("/")
        self.voicelab_token = read_secret("VOICELAB_TOKEN", "VOICELAB_TOKEN_FILE",
                                          "~/.config/artlab-voice/voicelab.token")
        self.voicelab_token_cmd = os.environ.get("VOICELAB_TOKEN_CMD", "").strip()
        self.progress_secs = float(os.environ.get("VOICE_PROGRESS_SECS", "5"))
        self.down_wait = float(os.environ.get("VOICELAB_DOWN_WAIT", "20"))

    def scrub(self, text):
        """Never let a token into a log line or an error text, even if Voice Lab echoes it."""
        for secret in (self.artlab_token, self.voicelab_token):
            if secret:
                text = text.replace(secret, "***")
        return text


CFG = None  # set in main()


# ---------------------------------------------------------------- Art Lab side

def artlab(method, path, body=None, data=None, content_type=None, timeout=60):
    """One call to Art Lab with the worker token. Returns (status, parsed JSON or bytes)."""
    if body is not None:
        data = json.dumps(body).encode()
        content_type = "application/json"
    req = urllib.request.Request(CFG.artlab + path, data=data, method=method)
    req.add_header("Authorization", "Bearer " + CFG.artlab_token)
    if content_type:
        req.add_header("Content-Type", content_type)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            raw, status, kind = r.read(), r.status, r.headers.get("Content-Type", "")
    except urllib.error.HTTPError as e:
        raw, status, kind = e.read(), e.code, e.headers.get("Content-Type", "")
    if status == 401:
        sys.exit("The Art Lab worker token is not valid: " + CFG.scrub(raw.decode(errors="replace")))
    if kind.startswith("application/json"):
        return status, json.loads(raw or b"null")
    return status, raw


def register():
    status, reg = artlab("POST", "/api/v1/workers/register", {"classes": [CLASS], "capacity": 1})
    if status != 200:
        sys.exit("register failed: %s" % reg)
    if reg.get("contract") != 1:
        sys.exit("Art Lab speaks contract %s, this worker speaks 1" % reg.get("contract"))
    served = {k["id"]: k for k in reg["kinds"]}
    missing = [k for k in KINDS if k not in served]
    log("registered as %s; kinds: %s; heartbeat every %s s"
        % (reg["worker_id"], ", ".join(served) or "(none)", reg["heartbeat_secs"]))
    if missing:
        log("warning: Art Lab has no job kind %s with class %s; copy deploy/jobkinds.voice.toml.example "
            "to jobkinds.toml and restart it" % (", ".join(missing), CLASS))
    return reg


def progress(job_id, stage):
    status, ans = artlab("POST", "/api/v1/workers/jobs/%s/progress" % job_id, {"stage": stage})
    if status == 409:
        raise Gone(ans.get("error", "not ours") if isinstance(ans, dict) else "not ours")
    return ans


def heartbeat(running):
    status, ans = artlab("POST", "/api/v1/workers/heartbeat", {"running": running})
    return ans.get("stop", []) if status == 200 and isinstance(ans, dict) else []


def send_result(job_id, name, data, mime, meta):
    boundary = "----artlab-" + uuid.uuid4().hex
    body = (("--%s\r\nContent-Disposition: form-data; name=\"meta\"\r\n\r\n" % boundary).encode()
            + json.dumps(meta).encode() + b"\r\n"
            + ("--%s\r\nContent-Disposition: form-data; name=\"file\"; filename=\"%s\"\r\n"
               "Content-Type: %s\r\n\r\n" % (boundary, name, mime)).encode()
            + data + b"\r\n" + ("--%s--\r\n" % boundary).encode())
    status, ans = artlab("POST", "/api/v1/workers/jobs/%s/result" % job_id, data=body,
                         content_type="multipart/form-data; boundary=" + boundary, timeout=300)
    if status == 409:
        raise Gone(ans.get("error", "not ours") if isinstance(ans, dict) else "not ours")
    if status != 200:
        raise JobFailed("Art Lab refused the result: %s" % CFG.scrub(str(ans))[:300])
    return ans


def fail(job_id, text, retryable):
    artlab("POST", "/api/v1/workers/jobs/%s/fail" % job_id,
           {"error": CFG.scrub(text)[:500], "retryable": retryable})


# ---------------------------------------------------------------- Voice Lab side

def voicelab_token():
    """The Voice Lab key: from the file or the environment, else asked once from VOICELAB_TOKEN_CMD. With Voice Lab in a
    container that is for example `sudo -n pct exec 100 -- cat /opt/voicelab/token`: it only answers while the container runs, so
    it is asked when a call needs it (the card gate has started Voice Lab by then). '' = no key yet, asked again."""
    if not CFG.voicelab_token and CFG.voicelab_token_cmd:
        try:
            r = subprocess.run(shlex.split(CFG.voicelab_token_cmd), capture_output=True, text=True, timeout=20)
            CFG.voicelab_token = r.stdout.strip() if r.returncode == 0 else ""
        except (OSError, subprocess.SubprocessError):
            CFG.voicelab_token = ""
        if not CFG.voicelab_token:
            log("warning: VOICELAB_TOKEN_CMD gave no key (is Voice Lab running?)")
    return CFG.voicelab_token


def vl_request(method, path, query=None, body=None, content_type=None, timeout=10):
    """One Voice Lab call. Returns (bytes, content type). Raises VoiceLabDown or JobFailed."""
    url = CFG.voicelab + path + ("?" + urllib.parse.urlencode(query) if query else "")
    req = urllib.request.Request(url, data=body, method=method)
    req.add_header("X-Token", voicelab_token())
    if content_type:
        req.add_header("Content-Type", content_type)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return r.read(), r.headers.get("Content-Type", "")
    except urllib.error.HTTPError as e:
        raise JobFailed(vl_error_text(e.code, e.read()))
    except TimeoutError:
        raise JobFailed("Voice Lab did not answer in time.")
    except (urllib.error.URLError, ConnectionError, OSError):
        # refused, reset, unreachable, address unknown, connection dropped halfway
        raise VoiceLabDown()


def vl_error_text(code, raw):
    """Voice Lab's own message, cut to 300 characters."""
    text = raw.decode(errors="replace").strip()
    try:
        obj = json.loads(text)
        if isinstance(obj, dict):
            for key in ("error", "detail", "message"):
                if obj.get(key):
                    text = obj[key] if isinstance(obj[key], str) else json.dumps(obj[key])
                    break
    except ValueError:
        pass
    text = CFG.scrub(" ".join(text.split()))[:300]
    return "Voice Lab said no (%s): %s" % (code, text) if text else "Voice Lab said no (%s)." % code


def vl_health():
    """Voice Lab answers /health, or it counts as not running (the job tries again later)."""
    try:
        vl_request("GET", "/health")
    except JobFailed:
        raise VoiceLabDown()


def vl_stage():
    """Voice Lab's /progress stage, or '' (idle, unknown, no answer)."""
    try:
        raw, _ = vl_request("GET", "/progress", timeout=5)
        stage = json.loads(raw).get("stage")
    except (JobFailed, ValueError, AttributeError):
        return ""
    stage = str(stage or "").strip().replace("_", " ")
    return "" if stage.lower() in ("", "idle", "none") else stage[:80]


class VoiceLabCall(threading.Thread):
    """A Voice Lab call in a thread, so the main thread can keep Art Lab informed while it runs."""

    def __init__(self, method, path, query, body, content_type, timeout):
        super().__init__(daemon=True)
        self.args = (method, path, query, body, content_type, timeout)
        self.finished = threading.Event()
        self.result = None
        self.error = None

    def run(self):
        try:
            self.result = vl_request(self.args[0], self.args[1], self.args[2], self.args[3],
                                     self.args[4], self.args[5])
        except Exception as e:  # noqa: BLE001 - handed to the main thread
            self.error = e
        finally:
            self.finished.set()


def sniff_audio(data, content_type=""):
    """(media type, extension) from the bytes; Voice Lab's Content-Type only if the bytes say nothing."""
    by_header = {"audio/wav": ("audio/wav", "wav"), "audio/x-wav": ("audio/wav", "wav"),
                 "audio/wave": ("audio/wav", "wav"), "audio/mpeg": ("audio/mpeg", "mp3")}
    if len(data) > 0 and content_type.split(";")[0].strip().lower() in by_header:
        guess = by_header[content_type.split(";")[0].strip().lower()]
    else:
        guess = (None, None)
    if data[:4] == b"RIFF" and data[8:12] == b"WAVE":
        return "audio/wav", "wav"
    if data[:3] == b"ID3" or (len(data) > 1 and data[0] == 0xFF and data[1] & 0xE0 == 0xE0):
        return "audio/mpeg", "mp3"
    if data[:4] == b"OggS":
        return "audio/ogg", "ogg"
    if data[:4] == b"fLaC":
        return "audio/flac", "flac"
    return guess


# ---------------------------------------------------------------- the three kinds

def own_voice_only(params):
    for key in ("voice", "target_voice"):
        value = params.get(key)
        if value is not None and str(value).strip().lower() not in OWN_VOICE:
            raise JobFailed(CONSENT_TEXT)


def number(params, key, cast, low=None, high=None):
    """params[key] as a number, or None when it is missing; a bad value fails the job."""
    if params.get(key) in (None, ""):
        return None
    try:
        value = cast(params[key])
    except (TypeError, ValueError):
        raise JobFailed("Parameter %s must be a number, got %r." % (key, str(params[key])[:40]))
    if low is not None:
        value = max(low, value)
    if high is not None:
        value = min(high, value)
    return value


def build_speech(job, fetch):
    p = job["params"]
    text = str(p.get("text") or "").strip()
    if not text:
        raise JobFailed("Type what the voice should say.")
    lang = str(p.get("lang") or "en").lower()
    body = {"text": text, "lang": lang,
            "polish": bool(p.get("polish"))}
    for key in ("exaggeration", "cfg_weight", "temperature"):
        value = number(p, key, float)
        if value is not None:
            body[key] = value
    model = "Chatterbox + Seed-VC" if body["polish"] else "Chatterbox"
    return dict(method="POST", path="/tts", body=json.dumps(body).encode(),
                content_type="application/json", model=model, note="speech, " + lang)


def build_voice_convert(job, fetch):
    p = job["params"]
    inputs = job.get("inputs") or []
    if not inputs:
        raise JobFailed("Pick the audio that should be converted.")
    mode = str(p.get("mode") or "speech").lower()
    if mode not in ("speech", "singing"):
        raise JobFailed("mode must be speech or singing, got %r." % mode[:20])
    query = {"mode": mode}
    if p.get("lang"):
        query["lang"] = str(p["lang"]).lower()
    for key in ("steps", "pitch"):
        value = number(p, key, int)
        if value is not None:
            query[key] = value
    audio = fetch(inputs[0])
    return dict(method="POST", path="/vc", query=query, body=audio,
                content_type=inputs[0].get("mime") or "application/octet-stream",
                model="Seed-VC", note="voice conversion, " + mode)


def build_sound_effect(job, fetch):
    p = job["params"]
    prompt = str(p.get("prompt") or "").strip()
    if not prompt:
        raise JobFailed("Describe the sound.")
    seconds = number(p, "seconds", float, 0.5, 15.0)  # MMAudio makes at most 15 s
    body = {"prompt": prompt, "seconds": 8.0 if seconds is None else seconds}
    for key, cast in (("steps", int), ("cfg", float), ("seed", int)):
        value = number(p, key, cast)
        if value is not None:
            body[key] = value
    if p.get("negative"):
        body["negative"] = str(p["negative"])
    return dict(method="POST", path="/sfx", body=json.dumps(body).encode(),
                content_type="application/json", model="MMAudio", note="sound effect")


BUILDERS = {"speech": build_speech, "voice_convert": build_voice_convert, "sound_effect": build_sound_effect}


# ---------------------------------------------------------------- the worker

class Worker:
    def __init__(self, reg):
        self.reg = reg
        self.heartbeat_secs = max(1, int(reg.get("heartbeat_secs", 30)))
        # an abandoned call (cancelled job): Voice Lab cannot stop it, so we wait it out before the next job
        self.abandoned = None

    def fetch_input(self, inp):
        status, data = artlab("GET", inp["url"], timeout=300)
        if status != 200 or not isinstance(data, bytes):
            raise JobFailed("The input audio %s could not be read from Art Lab (%s)." % (inp["asset_id"], status))
        return data

    def wait_for_voicelab(self):
        """After a cancel: keep Art Lab's lease alive and wait for the abandoned call to end."""
        while self.abandoned is not None and not self.abandoned.finished.wait(self.heartbeat_secs):
            heartbeat([])
        self.abandoned = None

    def run_call(self, job, call_args, kind):
        """Run the Voice Lab call and report progress until it ends. Returns (bytes, content type)."""
        job_id = job["id"]
        limit = int((job.get("kind_def") or {}).get("max_runtime_secs") or 1800)
        call = VoiceLabCall(call_args["method"], call_args["path"], call_args.get("query"),
                            call_args["body"], call_args["content_type"], limit)
        call.start()
        interval = max(0.2, min(float(self.heartbeat_secs), CFG.progress_secs))
        started = time.monotonic()
        words = "sending to Voice Lab"
        try:
            while True:
                waited = int(time.monotonic() - started)
                progress(job_id, "Voice Lab: %s%s" % (words, " (%d s)" % waited if waited >= 10 else ""))
                if call.finished.wait(interval):
                    break
                words = vl_stage() or DOING[kind]
                if waited > limit:
                    raise JobFailed("Voice Lab took longer than %d minutes." % (limit // 60))
        except (Gone, JobFailed):
            self.abandoned = call  # still running in Voice Lab; its answer is dropped
            raise
        if call.error is not None:
            raise call.error
        return call.result

    def do_job(self, job):
        kind = job["kind"]
        if kind not in BUILDERS:
            raise JobFailed("This worker does not know the job kind %r." % kind[:40])
        job["params"] = job.get("params") or {}
        own_voice_only(job["params"])
        progress(job["id"], "Voice Lab: checking that it is running")
        vl_health()
        request = BUILDERS[kind](job, self.fetch_input)
        audio, content_type = self.run_call(job, request, kind)
        mime, ext = sniff_audio(audio, content_type)
        if mime is None:
            raise JobFailed("Voice Lab sent no audio back (%d bytes)." % len(audio))
        name = "%s-%s.%s" % (kind.replace("_", "-"), job["id"][:8], ext)
        meta = {"engine": "voicelab", "model": request["model"], "note": request["note"]}
        return send_result(job["id"], name, audio, mime, meta)

    def handle(self, job):
        log("job %s (%s), attempt %s" % (job["id"], job["kind"], job.get("attempt")))
        try:
            done = self.do_job(job)
            log("  done: %s" % done.get("status_line"))
        except Gone as e:
            log("  dropped: %s" % CFG.scrub(str(e)))
        except JobFailed as e:
            log("  failed%s: %s" % (" (will retry)" if e.retryable else "", CFG.scrub(e.text)))
            fail(job["id"], e.text, e.retryable)
            if isinstance(e, VoiceLabDown):
                time.sleep(CFG.down_wait)  # give Voice Lab time before this job (or another) is taken again
        except Exception as e:  # noqa: BLE001 - any other failure goes to Art Lab, not retried
            text = "The Voice Lab worker broke: %s" % CFG.scrub("%s: %s" % (type(e).__name__, e))
            log("  failed: " + text)
            fail(job["id"], text, False)

    def loop(self, once=False):
        while True:
            try:
                self.wait_for_voicelab()
                status, job = artlab("POST", "/api/v1/workers/claim", {"wait_secs": 20})
                if status == 204:
                    continue
                if status != 200:
                    log("claim failed: %s" % CFG.scrub(str(job))[:200])
                    time.sleep(5)
                    continue
                self.handle(job)
                if once:
                    return
            except (urllib.error.URLError, OSError) as e:
                log("Art Lab is not answering (%s); trying again in 5 s" % CFG.scrub(str(getattr(e, "reason", e))))
                time.sleep(5)


def main():
    global CFG
    ap = argparse.ArgumentParser(description="Art Lab worker for Voice Lab")
    ap.add_argument("--once", action="store_true", help="do one job and stop (smoke test)")
    args = ap.parse_args()
    CFG = Config()
    if not CFG.artlab_token:
        sys.exit("set ARTLAB_TOKEN_FILE (or ARTLAB_TOKEN): from artlab-server add-worker --id voice-1")
    if not CFG.voicelab_token and not CFG.voicelab_token_cmd:
        sys.exit("set VOICELAB_TOKEN_FILE (default ~/.config/artlab-voice/voicelab.token), VOICELAB_TOKEN "
                 "or VOICELAB_TOKEN_CMD")
    Worker(register()).loop(once=args.once)


if __name__ == "__main__":
    main()
