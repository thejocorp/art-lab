"""Tests for the Voice Lab worker: a fake Voice Lab, a real artlab-server, the real worker.py.

    python3 -m unittest workers/voicelab/test_worker.py -v      (from the repo root; about 20 s)

The test builds the server with scripts/cargo-capped (a no-op when it is up to date; the first build
takes a few minutes), copies the binary to a temp folder, and starts it on a free port with a temp data
folder and a kinds file made from deploy/jobkinds.voice.toml.example. Set ARTLAB_SERVER_BIN to use a
binary you built yourself and skip the build.

The kinds file in the test is the example as it is: the voice kinds say needs_card = true and
engine = "voicelab", so the card gate opens the card for them with Voice Lab. The server's engine helper
is a fake shell script (it only records its verbs; `voicelab-start` drops a request file that a thread in
the test answers by starting the fake Voice Lab), ComfyUI and Heretic point at a closed port, the card
keeper is off (no files outside the temp folder). The first job therefore also checks that the gate starts
Voice Lab through the helper and waits for its /health.
"""
import http.cookiejar
import http.server
import importlib.util
import json
import os
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
VOICELAB_TOKEN = "vl-secret-test-token-0123456789"
PASSWORD = "page-password-for-tests"


def load_worker_module():
    spec = importlib.util.spec_from_file_location("voicelab_worker", HERE / "worker.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def make_wav(tag):
    """A small valid wav (mono, 8 kHz, 0.1 s); the tag makes the bytes distinct."""
    samples = struct.pack("<800h", *[(i * 7 + tag) % 2000 - 1000 for i in range(800)])
    header = (b"RIFF" + struct.pack("<I", 36 + len(samples)) + b"WAVEfmt "
              + struct.pack("<IHHIIHH", 16, 1, 1, 8000, 16000, 2, 16) + b"data" + struct.pack("<I", len(samples)))
    return header + samples


class FakeVoiceLab:
    """Voice Lab as far as the worker can tell: X-Token on every route but /health, wav answers."""

    def __init__(self, port):
        self.port = port
        self.calls = []          # (path, query dict, content type, body bytes)
        self.stage = "idle"
        self.release = threading.Event()   # a call with the text "slow" waits for this
        self.entered = threading.Event()   # set when a "slow" call has arrived
        self.server = None
        self.lock = threading.Lock()

    def start(self):
        fake = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *a):
                pass

            def send(self, code, body, ctype):
                self.send_response(code)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

            def do_GET(self):
                if self.path == "/health":
                    return self.send(200, b'{"ok": true}', "application/json")
                if self.headers.get("X-Token") != VOICELAB_TOKEN:
                    return self.send(401, b"bad token", "text/plain")
                if self.path == "/progress":
                    return self.send(200, json.dumps({"stage": fake.stage}).encode(), "application/json")
                self.send(404, b"no such route", "text/plain")

            def do_POST(self):
                body = self.rfile.read(int(self.headers.get("Content-Length", "0")))
                url = urllib.parse.urlsplit(self.path)
                query = dict(urllib.parse.parse_qsl(url.query))
                if self.headers.get("X-Token") != VOICELAB_TOKEN:
                    return self.send(401, b"bad token", "text/plain")
                with fake.lock:
                    fake.calls.append((url.path, query, self.headers.get("Content-Type"), body))
                if url.path in ("/tts", "/sfx"):
                    req = json.loads(body)
                    text = req.get("text") or req.get("prompt") or ""
                    if text.startswith("boom"):
                        # an error that echoes the token: the worker must not pass that on
                        msg = {"error": "cannot say that (token %s)" % VOICELAB_TOKEN}
                        return self.send(422, json.dumps(msg).encode(), "application/json")
                    if text.startswith("long"):
                        return self.send(500, b"x" * 1000, "text/plain")
                    if text == "slow":
                        fake.stage = "synthesising"
                        fake.entered.set()
                        fake.release.wait(30)
                        fake.stage = "idle"
                    return self.send(200, make_wav(len(text) + len(fake.calls)), "audio/wav")
                if url.path == "/vc":
                    return self.send(200, make_wav(len(body) % 500 + 3), "audio/wav")
                self.send(404, b"no such route", "text/plain")

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", self.port), Handler)
        self.server.daemon_threads = True
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def stop(self):
        self.release.set()
        if self.server:
            self.server.shutdown()
            self.server.server_close()
            self.server = None

    def calls_to(self, path):
        with self.lock:
            return [c for c in self.calls if c[0] == path]


class ArtLab:
    """The page-side API of the test server, with a session cookie."""

    def __init__(self, base):
        self.base = base
        jar = http.cookiejar.CookieJar()
        self.opener = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar))

    def call(self, method, path, body=None):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(self.base + path, data=data, method=method)
        if data is not None:
            req.add_header("Content-Type", "application/json")
        try:
            with self.opener.open(req, timeout=30) as r:
                raw, ctype, status = r.read(), r.headers.get("Content-Type", ""), r.status
        except urllib.error.HTTPError as e:
            raw, ctype, status = e.read(), e.headers.get("Content-Type", ""), e.code
        return status, (json.loads(raw) if ctype.startswith("application/json") else raw), ctype

    def submit(self, kind, params):
        status, job, _ = self.call("POST", "/api/jobs", {"kind": kind, "params": params})
        assert status == 200, job
        return job["id"]

    def job(self, job_id):
        return self.call("GET", "/api/jobs/" + job_id)[1]

    def wait(self, job_id, want, seconds=25):
        end = time.time() + seconds
        while time.time() < end:
            job = self.job(job_id)
            if job["status"] in want:
                return job
            time.sleep(0.1)
        raise AssertionError("job %s did not reach %s: %s" % (job_id, want, self.job(job_id)))


def wait_for(check, seconds=25, what="the condition"):
    end = time.time() + seconds
    while time.time() < end:
        value = check()
        if value:
            return value
        time.sleep(0.1)
    raise AssertionError("timed out waiting for " + what)


class VoiceWorkerTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = tempfile.TemporaryDirectory(prefix="voicelab-worker-test-")
        tmp = Path(cls.tmp.name)
        cls.procs = []
        binary = cls.server_binary(tmp)

        # a kinds file: the example as it is (the voice kinds need the card, with Voice Lab)
        (tmp / "jobkinds.toml").write_text((ROOT / "deploy" / "jobkinds.voice.toml.example").read_text())

        # the fake Voice Lab starts when the gate asks for it (or in a test); its port is free until then
        cls.vl = FakeVoiceLab(free_port())
        # a fake artlab-engine: records the verbs; voicelab-start leaves a request for the test to answer
        cls.helper_dir = tmp / "helper"
        cls.helper_dir.mkdir()
        helper = cls.helper_dir / "artlab-engine"
        helper.write_text('#!/bin/sh\nd=$(dirname "$0")\necho "$1" >> "$d/verbs.log"\n'
                          'case "$1" in voicelab-start) touch "$d/voicelab-start.request"; echo started ;;'
                          ' *) echo ok ;; esac\n')
        helper.chmod(0o755)
        cls.stop_watcher = threading.Event()
        threading.Thread(target=cls.answer_start_requests, args=(cls,), daemon=True).start()

        # the server's config, password and a worker token
        env = dict(os.environ, RUST_LOG="info,sqlx=warn")
        port = free_port()
        config = tmp / "artlab.toml"
        closed = "http://127.0.0.1:%d" % free_port()   # nothing listens: ComfyUI and Heretic are down
        config.write_text('listen = "127.0.0.1:%d"\ndata_dir = "%s"\nengine_helper = "%s"\n'
                          'voicelab_url = "http://127.0.0.1:%d"\ncomfy_url = "%s"\nheretic_url = "%s"\n'
                          "card_keeper = false\nbuiltin_worker = false\nidle_secs = 600\n"
                          % (port, tmp / "data", helper, cls.vl.port, closed, closed))
        run = lambda *a: subprocess.run([str(binary), "--config", str(config), *a], env=env,  # noqa: E731
                                        capture_output=True, text=True, check=True, cwd=tmp).stdout
        pw_file = tmp / "password.txt"
        run("init-password", "--password-file", str(pw_file))
        cls.password = pw_file.read_text().strip()
        out = run("add-worker", "--id", "voice-test", "--name", "Voice worker test")
        cls.artlab_token = next(w for w in out.split() if w.startswith("alw_"))
        cls.server_log = tmp / "server.log"
        cls.start(cls, [str(binary), "--config", str(config)], cls.server_log, env)
        cls.base = "http://127.0.0.1:%d" % port
        wait_for(lambda: cls.port_open(port), 20, "the server to listen")
        cls.lab = ArtLab(cls.base)
        status, body, _ = cls.lab.call("POST", "/api/login", {"password": cls.password})
        assert status == 200, body

        token_file = tmp / "artlab.token"
        token_file.write_text(cls.artlab_token + "\n")
        token_file.chmod(0o600)
        vl_token_file = tmp / "voicelab.token"
        vl_token_file.write_text(VOICELAB_TOKEN + "\n")
        vl_token_file.chmod(0o600)
        worker_env = {k: v for k, v in os.environ.items() if not k.startswith(("ARTLAB_", "VOICELAB_", "VOICE_"))}
        worker_env.update(ARTLAB_URL=cls.base, ARTLAB_TOKEN_FILE=str(token_file),
                          VOICELAB_URL="http://127.0.0.1:%d" % cls.vl.port,
                          VOICELAB_TOKEN_FILE=str(vl_token_file),
                          VOICE_PROGRESS_SECS="0.3", VOICELAB_DOWN_WAIT="1")
        cls.worker_log = tmp / "worker.log"
        cls.start(cls, [sys.executable, "-I", str(HERE / "worker.py")], cls.worker_log, worker_env)
        wait_for(lambda: "registered as voice-test" in cls.worker_log.read_text(), 20, "the worker to register")

    @staticmethod
    def answer_start_requests(cls):
        """Plays the voicelab unit: when the helper was asked to start it, the fake Voice Lab starts."""
        request = cls.helper_dir / "voicelab-start.request"
        while not cls.stop_watcher.wait(0.05):
            if request.exists():
                request.unlink()
                if cls.vl.server is None:
                    cls.vl.start()

    @staticmethod
    def port_open(port):
        with socket.socket() as s:
            s.settimeout(0.3)
            return s.connect_ex(("127.0.0.1", port)) == 0

    @staticmethod
    def start(cls, argv, log_path, env):
        log = open(log_path, "wb")
        proc = subprocess.Popen(argv, stdout=log, stderr=subprocess.STDOUT, env=env, cwd=cls.tmp.name)
        log.close()  # the child has its own copy
        cls.procs.append(proc)

    @staticmethod
    def server_binary(tmp):
        """Build artlab-server with the capped cargo and copy the binary, so a later build elsewhere cannot swap it."""
        given = os.environ.get("ARTLAB_SERVER_BIN")
        if given:
            return Path(given)
        build = subprocess.run([str(ROOT / "scripts" / "cargo-capped"), "build", "-q", "-p", "artlab-server"],
                               cwd=ROOT, capture_output=True, text=True)
        if build.returncode != 0:
            raise RuntimeError("cargo build failed:\n" + build.stderr[-2000:])
        target = Path(os.environ.get("ARTLAB_TARGET_DIR", ROOT / "target"))
        copy = tmp / "artlab-server"
        copy.write_bytes((target / "debug" / "artlab-server").read_bytes())
        copy.chmod(0o755)
        return copy

    @classmethod
    def tearDownClass(cls):
        cls.stop_watcher.set()
        cls.vl.stop()
        for p in cls.procs:
            p.terminate()
        for p in cls.procs:
            try:
                p.wait(10)
            except subprocess.TimeoutExpired:
                p.kill()
        cls.tmp.cleanup()

    # ------------------------------------------------------------ helpers

    def asset(self, asset_id):
        return self.lab.call("GET", "/api/assets/" + asset_id)[1]

    def served(self, asset_id):
        status, body, ctype = self.lab.call("GET", "/files/" + asset_id)
        self.assertEqual(status, 200)
        return body, ctype

    def need_voicelab(self):
        if self.vl.server is None:
            self.vl.start()

    # ------------------------------------------------------------ the three kinds

    def test_a_speech_voice_convert_sound_effect_end_with_audio(self):
        # Voice Lab is not running: the gate starts it through the helper (the first job waits for that)
        self.assertIsNone(self.vl.server)
        # speech: the params reach /tts, the answer is stored as wav, with the kind's licence and the engine
        job_id = self.lab.submit("speech", {"text": "Hello from the test", "lang": "en", "polish": True,
                                            "exaggeration": 0.7, "temperature": 0.9, "voice": "owner"})
        job = self.lab.wait(job_id, ("done", "failed"))
        self.assertEqual(job["status"], "done", job)
        (path, query, ctype, body), = self.vl.calls_to("/tts")[-1:]
        self.assertEqual(ctype, "application/json")
        self.assertEqual(json.loads(body), {"text": "Hello from the test", "lang": "en", "polish": True,
                                            "exaggeration": 0.7, "temperature": 0.9})
        verbs = (self.helper_dir / "verbs.log").read_text().split()
        self.assertEqual(verbs, ["voicelab-start"], "the gate started Voice Lab, and touched nothing else")
        self.assertIsNotNone(self.vl.server)
        speech_id = job["result_asset_ids"][0]
        info = self.asset(speech_id)
        self.assertEqual(info["asset"]["mime"], "audio/wav")
        self.assertEqual(info["asset"]["kind"], "audio")
        self.assertEqual(info["provenance"]["engine"], "voicelab")
        self.assertEqual(info["provenance"]["model"], "Chatterbox + Seed-VC")
        self.assertEqual(info["provenance"]["source_kind"], "generated")
        self.assertTrue(info["licence"]["text"].endswith("private use"), info["licence"])
        data, ctype = self.served(speech_id)
        self.assertEqual(ctype, "audio/wav")
        self.assertEqual(data[:4], b"RIFF")
        self.assertEqual(job["attempts"], 1)

        # voice_convert: the speech asset is the input; Voice Lab gets its bytes and the query
        job_id = self.lab.submit("voice_convert", {"refs": [speech_id], "mode": "singing", "steps": 30,
                                                   "pitch": 12, "lang": "en"})
        job = self.lab.wait(job_id, ("done", "failed"))
        self.assertEqual(job["status"], "done", job)
        path, query, ctype, body = self.vl.calls_to("/vc")[-1]
        self.assertEqual(query, {"mode": "singing", "steps": "30", "pitch": "12", "lang": "en"})
        self.assertEqual(ctype, "audio/wav")
        self.assertEqual(body, data)
        vc_id = job["result_asset_ids"][0]
        info = self.asset(vc_id)
        self.assertEqual(info["asset"]["mime"], "audio/wav")
        self.assertEqual(info["provenance"]["source_kind"], "derived")
        self.assertEqual(info["provenance"]["parent_asset_ids"], [speech_id])
        self.assertEqual(info["provenance"]["model"], "Seed-VC")
        self.assertEqual(self.served(vc_id)[1], "audio/wav")

        # sound_effect: seconds is cut to MMAudio's 15, the rest passes on
        job_id = self.lab.submit("sound_effect", {"prompt": "applause in a big hall", "seconds": 30,
                                                  "seed": 5, "negative": "music"})
        job = self.lab.wait(job_id, ("done", "failed"))
        self.assertEqual(job["status"], "done", job)
        body = json.loads(self.vl.calls_to("/sfx")[-1][3])
        self.assertEqual(body, {"prompt": "applause in a big hall", "seconds": 15.0, "seed": 5, "negative": "music"})
        sfx_id = job["result_asset_ids"][0]
        info = self.asset(sfx_id)
        self.assertEqual(info["asset"]["mime"], "audio/wav")
        self.assertEqual(info["provenance"]["model"], "MMAudio")
        self.assertEqual(self.served(sfx_id)[1], "audio/wav")
        # the library lists all three
        listed = {a["id"] for a in self.lab.call("GET", "/api/assets")[1]}
        self.assertTrue({speech_id, vc_id, sfx_id} <= listed)

    # ------------------------------------------------------------ Voice Lab down, then back

    def test_b_voicelab_down_fails_retryable_then_done_when_it_is_back(self):
        # the card is open for Voice Lab first (a job that ends), then Voice Lab goes away under the gate
        self.need_voicelab()
        self.lab.wait(self.lab.submit("speech", {"text": "warm up"}), ("done",))
        self.vl.stop()   # nothing listens on the port now: connection refused
        job_id = self.lab.submit("speech", {"text": "Are you there?"})
        job = wait_for(lambda: (j := self.lab.job(job_id))["status_line"].startswith("Failed on") and j,
                       20, "the first try to fail")
        self.assertEqual(job["status"], "queued", "retryable: back in line, not failed")
        self.assertIn("Voice Lab is not running. Start it and the job tries again", job["status_line"])
        self.vl.start()  # Voice Lab comes back; the worker takes the job again after its short wait
        job = self.lab.wait(job_id, ("done", "failed"))
        self.assertEqual(job["status"], "done", job)
        self.assertEqual(job["attempts"], 2)
        self.assertEqual(self.asset(job["result_asset_ids"][0])["asset"]["mime"], "audio/wav")

    # ------------------------------------------------------------ Voice Lab says no

    def test_c_voicelab_error_fails_with_its_message_not_retried(self):
        self.need_voicelab()
        job_id = self.lab.submit("speech", {"text": "boom, please"})
        job = self.lab.wait(job_id, ("done", "failed"))
        self.assertEqual(job["status"], "failed", job)
        self.assertEqual(job["attempts"], 1, "not retryable")
        self.assertIn("Voice Lab said no (422): cannot say that", job["error"])
        self.assertNotIn(VOICELAB_TOKEN, json.dumps(job), "the token Voice Lab echoed is hidden")
        self.assertIn("***", job["error"])

        # a long message is cut to 300 characters
        job_id = self.lab.submit("sound_effect", {"prompt": "long error please"})
        job = self.lab.wait(job_id, ("done", "failed"))
        self.assertEqual(job["status"], "failed", job)
        self.assertIn("Voice Lab said no (500): " + "x" * 300, job["error"])
        self.assertNotIn("x" * 301, job["error"])

        # a wrong parameter is a plain failure, Voice Lab is not called
        calls = len(self.vl.calls)
        job_id = self.lab.submit("voice_convert", {"refs": [self.any_audio_asset()], "mode": "opera"})
        job = self.lab.wait(job_id, ("done", "failed"))
        self.assertEqual(job["status"], "failed")
        self.assertIn("mode must be speech or singing", job["error"])
        self.assertEqual(len(self.vl.calls), calls)

    def any_audio_asset(self):
        for a in self.lab.call("GET", "/api/assets")[1]:
            if a["mime"].startswith("audio/"):
                return a["id"]
        job = self.lab.wait(self.lab.submit("sound_effect", {"prompt": "a door"}), ("done",))
        return job["result_asset_ids"][0]

    # ------------------------------------------------------------ cancel during a call

    def test_d_cancel_during_a_call_drops_the_result(self):
        self.need_voicelab()
        self.vl.release.clear()
        self.vl.entered.clear()
        job_id = self.lab.submit("speech", {"text": "slow"})
        self.assertTrue(self.vl.entered.wait(20), "the call reached Voice Lab")
        # while it runs, the page shows Voice Lab's stage in plain words
        job = wait_for(lambda: (j := self.lab.job(job_id))["status_line"].startswith("Voice Lab: synthesising") and j,
                       10, "Voice Lab's stage in the job line")
        self.assertEqual(job["status"], "running")
        assets_before = len(self.lab.call("GET", "/api/assets")[1])
        self.assertEqual(self.lab.call("POST", "/api/jobs/%s/cancel" % job_id)[0], 200)
        # the worker hears the 409 on its next progress line and stops waiting
        wait_for(lambda: "dropped" in self.worker_log.read_text(), 10, "the worker to drop the job")
        # Voice Lab cannot stop the call: the worker takes no new job until it ended
        next_id = self.lab.submit("speech", {"text": "after the slow one"})
        time.sleep(1.5)
        self.assertEqual(self.lab.job(next_id)["status"], "queued")
        self.vl.release.set()
        job = self.lab.wait(next_id, ("done", "failed"))
        self.assertEqual(job["status"], "done", job)
        cancelled = self.lab.job(job_id)
        self.assertEqual(cancelled["status"], "cancelled")
        self.assertEqual(cancelled["result_asset_ids"], [])
        self.assertEqual(len(self.lab.call("GET", "/api/assets")[1]), assets_before + 1, "only the second job's file")

    # ------------------------------------------------------------ consent

    def test_e_another_voice_is_refused(self):
        self.need_voicelab()
        refused = "Only the owner's own voice is allowed until consent rows exist."
        audio = self.any_audio_asset()
        calls = len(self.vl.calls)
        for kind, params in (("speech", {"text": "Hi", "voice": "Anna"}),
                             ("voice_convert", {"refs": [audio], "voice": "Someone Else"}),
                             ("speech", {"text": "Hi", "target_voice": "Anna"})):
            job = self.lab.wait(self.lab.submit(kind, params), ("done", "failed"))
            self.assertEqual(job["status"], "failed", job)
            self.assertEqual(job["error"], refused)
            self.assertEqual(job["attempts"], 1)
        self.assertEqual(len(self.vl.calls), calls, "Voice Lab never heard of it")
        # The user's own voice in a few spellings is fine
        for voice in ("owner", "Owner", " OWN ", ""):
            job = self.lab.wait(self.lab.submit("speech", {"text": "Hi " + voice, "voice": voice}), ("done", "failed"))
            self.assertEqual(job["status"], "done", job)

    # ------------------------------------------------------------ small things without a server

    def test_f_secrets_and_audio_sniffing(self):
        mod = load_worker_module()
        self.assertEqual(mod.sniff_audio(make_wav(1)), ("audio/wav", "wav"))
        self.assertEqual(mod.sniff_audio(b"ID3\x03\0\0\0\0\0\0"), ("audio/mpeg", "mp3"))
        self.assertEqual(mod.sniff_audio(b"\xff\xfb\x90\x00"), ("audio/mpeg", "mp3"))
        self.assertEqual(mod.sniff_audio(b"<html>no audio</html>", "text/html"), (None, None))
        self.assertEqual(mod.sniff_audio(b"\0\0\0\0", "audio/mpeg"), ("audio/mpeg", "mp3"))
        with tempfile.TemporaryDirectory() as d:
            f = Path(d) / "tok"
            f.write_text("from-file\n")
            f.chmod(0o600)
            old = dict(os.environ)
            try:
                os.environ["T_FILE"] = str(f)
                os.environ["T_ENV"] = "from-env"
                self.assertEqual(mod.read_secret("T_ENV", "T_FILE"), "from-file")
                del os.environ["T_FILE"]
                self.assertEqual(mod.read_secret("T_ENV", "T_FILE"), "from-env")
                del os.environ["T_ENV"]
                self.assertEqual(mod.read_secret("T_ENV", "T_FILE", str(Path(d) / "none")), "")
                self.assertEqual(mod.read_secret("T_ENV", "T_FILE", str(f)), "from-file")
            finally:
                os.environ.clear()
                os.environ.update(old)

    # ------------------------------------------------------------ no token anywhere (runs last)

    def test_z_no_token_in_any_output(self):
        for name, path in (("worker log", self.worker_log), ("server log", self.server_log)):
            text = path.read_text()
            self.assertGreater(len(text), 50, name + " has something in it")
            self.assertNotIn(VOICELAB_TOKEN, text, name)
            self.assertNotIn(self.artlab_token, text, name)
        for job in self.lab.call("GET", "/api/jobs")[1]:
            self.assertNotIn(VOICELAB_TOKEN, json.dumps(job))
            self.assertNotIn(self.artlab_token, json.dumps(job))


if __name__ == "__main__":
    unittest.main()


class LazyKeyTest(unittest.TestCase):
    """No server needed: the Voice Lab key is asked once, when a call needs it."""

    def test_the_key_is_fetched_once_when_a_call_needs_it(self):
        mod = load_worker_module()
        with tempfile.TemporaryDirectory() as d:
            count = Path(d) / "n"
            cfg = mod.Config.__new__(mod.Config)
            cfg.voicelab_token, cfg.voicelab_token_cmd = "", "sh -c 'echo x >> %s; echo key-from-ct'" % count
            mod.CFG = cfg
            self.assertEqual(mod.voicelab_token(), "key-from-ct")
            self.assertEqual(mod.voicelab_token(), "key-from-ct")
            self.assertEqual(count.read_text(), "x\n")
            cfg.voicelab_token, cfg.voicelab_token_cmd = "", "false"     # Voice Lab off: no key, asked again later
            self.assertEqual(mod.voicelab_token(), "")
            cfg.voicelab_token = "from-file"                                # a key file wins, the command never runs
            cfg.voicelab_token_cmd = "sh -c 'echo y >> %s'" % count
            self.assertEqual(mod.voicelab_token(), "from-file")
            self.assertEqual(count.read_text(), "x\n")

