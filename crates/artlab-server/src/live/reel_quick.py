"""One reel from a part of a recording: python reel_quick.py SRC START END TITLE OUTDIR PROGRESS [PICTURE].
1080x1920 at -14 LUFS: captions on dark glass with the spoken word lit, the title on top, the whole frame on a blurred
copy of itself so the game and the cam both stay in. Captions come from Whisper word times on the CPU; the model
downloads on the first build. PROGRESS gets a JSON line per step. Started by Art Lab's Reel Builder (live/reel.rs).
Needs ffmpeg with libass, fc-match, and a Python with faster-whisper and fonttools (docs/SETUP.md)."""
import functools, json, os, re, shutil, subprocess, sys, tempfile, time, wave

MODEL = "large-v3-turbo"
W, H, FPS = 1080, 1920, 30
MAX_WORDS, MAX_CHARS = 4, 20  # one caption line
ACCENT, INK = "&H6B8FFF&", "&H15110F&"
GLASS = rf"\1c{INK}\1a&H40&\3c&HFFFFFF&\3a&HD8&\bord1.5\shad0\blur0.6"
CAPTION_Y, CAPTION_SIZE = 1400, 60
HEAD = f"""[Script Info]
ScriptType: v4.00+
PlayResX: {W}
PlayResY: {H}
WrapStyle: 0
ScaledBorderAndShadow: yes

[V4+ Styles]
Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding
Style: Base,Geist SemiBold,{CAPTION_SIZE},&H00FFFFFF,&H00FFFFFF,&H00000000,&H66000000,0,0,0,0,100,100,0,0,1,0,0,5,0,0,0,1
Style: Head,Geist Bold,52,&H00FFFFFF,&H00FFFFFF,&H00000000,&H80000000,0,0,0,0,100,100,0,0,1,0,2,8,90,90,0,1

[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
"""


def run(args):
    return subprocess.run(args, check=True, capture_output=True, text=True)


def merge_split_words(ws):
    """Whisper splits '10.000' into '10' + '.000' and hyphenated words at the hyphen; glue them back."""
    out = []
    for w in ws:
        if out and w["w"].startswith(("-", ".")):
            out[-1] = dict(out[-1], w=out[-1]["w"] + w["w"], e=w["e"])
        else:
            out.append(w)
    return out


@functools.cache
def font(pattern):
    """The font file fontconfig picks for PATTERN, the same one libass draws with (a fallback when it is missing)."""
    from fontTools.ttLib import TTFont
    return TTFont(run(["fc-match", "-f", "%{file}", pattern]).stdout)


def text_width(text, pattern, size):
    f = font(pattern)
    cmap, hmtx = f.getBestCmap(), f["hmtx"]
    return sum(hmtx[cmap.get(ord(c), cmap.get(ord("?"), 0))][0] for c in text) * size / f["head"].unitsPerEm


def rounded_rect(w, h, r):
    """A rounded rectangle as an ASS drawing (the corners are cubic quarter circles)."""
    k = r * 0.448
    p = lambda *v: " ".join(f"{x:.1f}" for x in v)
    return ("m " + p(r, 0) + " l " + p(w - r, 0) + " b " + p(w - k, 0, w, k, w, r) +
            " l " + p(w, h - r) + " b " + p(w, h - k, w - k, h, w - r, h) +
            " l " + p(r, h) + " b " + p(k, h, 0, h - k, 0, h - r) +
            " l " + p(0, r) + " b " + p(0, k, k, 0, r, 0))


def caption_lines(ws, dur):
    """2 to 4 words per line, broken at sentence ends, commas, pauses and length: (start, end, [(s, e, word)])."""
    lines, cur = [], []
    for i, w in enumerate(ws):
        cur.append(w)
        nxt = ws[i + 1] if i + 1 < len(ws) else None
        text = " ".join(x["w"] for x in cur)
        if (nxt is None or len(cur) >= MAX_WORDS or re.search(r"[.?!…]$", w["w"])
                or (len(cur) >= 2 and re.search(r"[,:;]$", w["w"]))
                or nxt["s"] - w["e"] > 0.35 or len(text) + 1 + len(nxt["w"]) > MAX_CHARS):
            lines.append(cur)
            cur = []
    out = []
    for li, line in enumerate(lines):
        end = min(lines[li + 1][0]["s"] if li + 1 < len(lines) else dur, line[-1]["e"] + 0.6)
        words = [(w["s"], line[k + 1]["s"] if k + 1 < len(line) else end, w["w"]) for k, w in enumerate(line)]
        out.append((words[0][0], end, words))
    return out


def caption_events(lines):
    ev, pop = [], r"\fscx90\fscy90\t(0,110,\fscx100\fscy100)"
    for t0, t1, words in lines:
        text = " ".join(w for _, _, w in words)
        pw, ph = text_width(text, "Geist:style=SemiBold", CAPTION_SIZE) + 58, CAPTION_SIZE * 1.2 + 26
        ev.append((t0, t1, 0, rf"{{\an5\pos(540,{CAPTION_Y})\p1{GLASS}{pop}\fad(70,60)}}" + rounded_rect(pw, ph, 22)))
        for k, (a, b, _) in enumerate(words):
            body = " ".join(rf"{{\c{ACCENT}}}{w}{{\c&HFFFFFF&}}" if j == k else w for j, (_, _, w) in enumerate(words))
            tags = (pop + r"\fad(70,0)" if k == 0 else "") + (r"\fad(0,60)" if k == len(words) - 1 else "")
            ev.append((a, b, 1, rf"{{\an5\pos(540,{CAPTION_Y + 2}){tags}}}" + body))
    return ev


def title_events(title, dur):
    return [(0, dur, 0, r"{\an7\pos(-80,-200)\p1\1c&H000000&\1a&H90&\bord0\shad0\blur50}" + rounded_rect(1240, 600, 0)),
            (0, dur, 1, r"{\an8\move(540,228,540,212,0,350)\fad(300,0)}" + title, "Head")]


def ass_time(t):
    cs = int(round(t * 100))
    return f"{cs // 360000}:{cs // 6000 % 60:02d}:{cs // 100 % 60:02d}.{cs % 100:02d}"


def write_ass(path, ev, dur):
    with open(path, "w") as f:
        f.write(HEAD)
        for e in ev:
            t0, t1, layer, text = e[:4]
            if min(t1, dur) - t0 >= 0.02:
                f.write(f"Dialogue: {layer},{ass_time(t0)},{ass_time(min(t1, dur))},"
                        f"{e[4] if len(e) > 4 else 'Base'},,0,0,0,,{text}\n")


def verify(path):
    """Size, length, sound and loudness of the finished reel, as ffprobe and ebur128 read them."""
    p = json.loads(run(["ffprobe", "-v", "error", "-show_entries", "stream=codec_type,width,height",
                        "-show_entries", "format=duration", "-of", "json", path]).stdout)
    v = next(s for s in p["streams"] if s["codec_type"] == "video")
    err = subprocess.run(["ffmpeg", "-nostats", "-i", path, "-af", "ebur128", "-f", "null", "-"],
                         capture_output=True, text=True).stderr
    return {"size": f"{v['width']}x{v['height']}", "duration": round(float(p["format"]["duration"]), 2),
            "audio": any(s["codec_type"] == "audio" for s in p["streams"]),
            "lufs": float(re.findall(r"I:\s+(-?[\d.]+) LUFS", err)[-1])}


src, a, b, title, outdir, prog = sys.argv[1], float(sys.argv[2]), float(sys.argv[3]), sys.argv[4], sys.argv[5], sys.argv[6]
# PICTURE (argv 7): the part of the source that fills the reel's width; the halves make small screen text readable
CROP = {"whole": "", "left": "crop=iw/2:ih:0:0,", "right": "crop=iw/2:ih:iw/2:0,", "middle": "crop=iw/2:ih:iw/4:0,"}
crop = CROP[sys.argv[7] if len(sys.argv) > 7 else "whole"]
state = {"title": title, "step": "Starting", "done": False, "started": int(time.time())}


def say(step, **kw):
    state.update(step=step, **kw)
    with open(prog + ".tmp", "w") as f:
        json.dump(state, f, ensure_ascii=False)
    os.replace(prog + ".tmp", prog)


def out_path():
    slug = re.sub(r"[^A-Za-z0-9]+", "_", title).strip("_")[:40] or "reel"
    base = f"{outdir}/Reel_{time.strftime('%Y%m%d')}_{slug}"
    path, k = base + ".mp4", 2
    while os.path.exists(path):  # never over a finished reel
        path, k = f"{base}_{k}.mp4", k + 1
    return path


def words(wav):
    import numpy as np
    from faster_whisper import WhisperModel
    with wave.open(wav) as f:  # some PyAV versions break faster-whisper's own decoder: pass floats
        pcm = np.frombuffer(f.readframes(f.getnframes()), np.int16).astype(np.float32) / 32768
    model = WhisperModel(MODEL, device="cpu", compute_type="int8", cpu_threads=min(8, os.cpu_count() or 1))
    segs, info = model.transcribe(pcm, beam_size=5, word_timestamps=True, vad_filter=True,
                                  condition_on_previous_text=False)
    # Whisper often writes casual English talk in lower case: "so i want" would show on the reel
    fix = (lambda t: re.sub(r"^i(?=\W|$)", "I", t)) if info.language == "en" else (lambda t: t)
    return [{"s": w.start, "e": w.end, "w": fix(w.word.strip())} for s in segs for w in s.words if w.word.strip()]


LIMIT = "alimiter=limit=0.79:level=false:latency=true"  # sample peaks under -2 dB keep true peaks near -1.5 dB


def lufs(dur, chain):
    """The integrated loudness of this part of the sound through CHAIN (ebur128, as in verify)."""
    err = subprocess.run(["ffmpeg", "-nostats", "-ss", f"{a:.3f}", "-t", f"{dur:.3f}", "-i", src, "-vn",
                          "-af", chain + ",aresample=48000,ebur128", "-f", "null", "-"],
                         capture_output=True, text=True).stderr
    found = re.findall(r"I:\s+(-?[\d.]+) LUFS", err)
    if not found:
        raise RuntimeError("ffmpeg could not measure the loudness: " + (err.strip().splitlines() or ["no output"])[-1])
    return float(found[-1])


def loudness(dur, afade):
    """Measure, then apply: the gain that brings this part to -14 LUFS, with a limiter on the peaks. One pass loudnorm
    left reels at -15.8; two pass loudnorm still missed by 3 to 4 LU where quiet speech sits next to loud clicks (it
    falls back to its dynamic mode). The limiter takes some loudness away, so the gain is measured again through it,
    up to 6 times, and the closest one is kept."""
    gain, best = 0.0, (99.0, 0.0)
    for _ in range(6):
        got = lufs(dur, f"{afade},volume={gain:.2f}dB,{LIMIT}")
        if got <= -70:  # silence: leave it as it is
            return "anull"
        best = min(best, (abs(got + 14), gain))
        # shortcut: at most +30 dB, so a nearly silent part stays quiet instead of turning into hiss
        nxt = min(30.0, gain - 14 - got)
        if best[0] <= 0.2 or nxt == gain:
            break
        gain = nxt
    return f"volume={best[1]:.2f}dB,{LIMIT}"


def encode(cmd, dur):
    """ffmpeg with -progress on stdout: the step shows how far it got."""
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    last = 0
    for line in p.stdout:
        if line.startswith("out_time_us=") and line[12:].strip().isdigit() and time.time() - last > 1.5:
            last = time.time()
            say("Making the video", pct=min(99, int(int(line[12:]) / 1e6 / dur * 100)))
    err = p.stderr.read()
    if p.wait():
        raise RuntimeError("ffmpeg: " + (err.strip().splitlines() or ["failed"])[-1])


def main():
    work = tempfile.mkdtemp(prefix="artlab-reel-")
    try:
        say("Reading the sound")
        wav = f"{work}/a.wav"
        run(["ffmpeg", "-v", "error", "-y", "-ss", f"{a:.3f}", "-t", f"{b - a:.3f}", "-i", src,
               "-vn", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", wav])
        with wave.open(wav) as f:
            dur = min(b - a, f.getnframes() / f.getframerate())  # the recording may end before END
        if dur < 1:
            raise RuntimeError("The recording ends before the start you gave.")
        say("Writing the captions")
        ws = [w for w in merge_split_words(words(wav)) if w["s"] < dur]
        lines = caption_lines(ws, dur) if ws else []
        ass = f"{work}/reel.ass"
        write_ass(ass, title_events(title, dur) + caption_events(lines), dur)
        fade = f"fade=t=in:st=0:d=0.3,fade=t=out:st={dur - 0.4:.3f}:d=0.4"
        afade = f"afade=t=in:st=0:d=0.3,afade=t=out:st={dur - 0.4:.3f}:d=0.4"
        say("Measuring the loudness")
        loud = loudness(dur, afade)
        out = out_path()
        say("Making the video", pct=0, words=len(ws))
        g = (f"[0:v]fps={FPS},split=2[b][f];"
             f"[b]scale=270:480:force_original_aspect_ratio=increase,crop=270:480,boxblur=12:2,"
             f"scale={W}:{H},eq=brightness=-0.12:saturation=0.85[bg];"
             f"[f]{crop}scale={W}:{H}:force_original_aspect_ratio=decrease:force_divisible_by=2:flags=lanczos[fg];"
             f"[bg][fg]overlay=(W-w)/2:(H-h)/2,eq=contrast=1.04:saturation=1.08,"
             f"subtitles=filename='{ass}',{fade},format=yuv420p[v];"
             f"[0:a]{afade},{loud},aresample=48000[a]")
        encode(["ffmpeg", "-v", "error", "-nostats", "-progress", "pipe:1", "-y", "-ss", f"{a:.3f}", "-t", f"{dur:.3f}",
                "-i", src, "-filter_complex", g, "-map", "[v]", "-map", "[a]", "-t", f"{dur:.3f}",
                "-c:v", "libx264", "-preset", "medium", "-crf", "19", "-pix_fmt", "yuv420p",
                "-c:a", "aac", "-b:a", "192k", "-ar", "48000", "-movflags", "+faststart", f"{work}/reel.mp4"], dur)
        say("Checking")
        v = verify(f"{work}/reel.mp4")
        hidden = os.path.join(outdir, "." + os.path.basename(out))  # the Reels room skips dot names while it copies
        shutil.copyfile(f"{work}/reel.mp4", hidden)
        os.replace(hidden, out)
        # the title as written, for the YouTube picker and the Schedule room (live/youtube.rs reads it next to PROGRESS)
        built = os.path.join(os.path.dirname(prog), "reels_built.json")
        try:
            made = json.load(open(built))
        except (OSError, ValueError):
            made = {}
        made = made if isinstance(made, dict) else {}
        made[os.path.basename(out)] = {"title": title, "seconds": v["duration"]}
        with open(built + ".tmp", "w") as f:
            json.dump(made, f, ensure_ascii=False)
        os.replace(built + ".tmp", built)
        say("Done", done=True, pct=100, file=os.path.basename(out),
            check={"size": v["size"], "seconds": v["duration"], "sound": v["audio"], "lufs": v["lufs"]})
    except Exception as e:  # the page shows why
        msg = getattr(e, "stderr", None) or str(e)
        say("Failed", error=str(msg).strip().splitlines()[-1][:300] if str(msg).strip() else type(e).__name__)
        sys.exit(1)
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
