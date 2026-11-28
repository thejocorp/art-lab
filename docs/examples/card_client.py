"""Card keeper client for Python users (a live app, the Heretic gate). Stdlib only.

    import card_client as card
    if card.acquire("live_app", "batch", ttl=120, job="cover"):   # False = wait, ask again in 2 s
        ...work, and every ttl/3 seconds:  if card.renew("live_app", 120) is not True: stop_and_release()
        card.release("live_app")

The protocol is in docs/CARD-KEEPER.md. This client never routes to a rented card or runs small jobs
next to a game (policy 'rented'/'small_only' are Rust-side): in game mode it simply waits.
"""
import fcntl, json, os, sys, time

DIR = os.environ.get("ARTLAB_CARD_DIR") or os.path.join(
    os.environ.get("XDG_RUNTIME_DIR") or f"/run/user/{os.getuid()}", "artlab-card")
HOLD = os.environ.get("ARTLAB_CARD_HOLD", "/run/heretic-hold")      # the old game signal
RANK = {"batch": 0, "interactive": 1, "game": 2}


def _alive(pid):                                      # a zombie counts as gone
    try: return open(f"/proc/{pid}/stat").read().rsplit(")", 1)[1].split()[0] not in "ZX"
    except OSError: return False


def _step(fn):                                        # one locked read-modify-write of card.json
    os.makedirs(DIR, exist_ok=True)
    with open(f"{DIR}/card.lock", "a+") as lock:
        t0 = time.time()
        while True:
            try: fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB); break
            except BlockingIOError:
                if time.time() - t0 > 5: raise TimeoutError("card.lock busy")
                time.sleep(0.01)
        try: st = json.load(open(f"{DIR}/card.json"))
        except (OSError, ValueError): st = {"version": 1, "leases": [], "waiters": []}
        now = int(time.time())
        st["leases"] = [l for l in st["leases"] if l["expires_at"] > now and (not l["pid"] or _alive(l["pid"]))]
        st["waiters"] = [w for w in st["waiters"] if w["seen"] + 30 > now and (not w["pid"] or _alive(w["pid"]))]
        out = fn(st, now)
        json.dump(st, open(f"{DIR}/card.json.tmp", "w")); os.replace(f"{DIR}/card.json.tmp", f"{DIR}/card.json")
        return out


def _game(st):                                        # markers of live games, our own lease explains the hold file
    marks = os.listdir(f"{DIR}/game.d") if os.path.isdir(f"{DIR}/game.d") else []
    return (any(n.isdigit() and _alive(int(n)) for n in marks)
            or (os.path.exists(HOLD) and not any(l.get("created_hold") for l in st["leases"]))
            or any(x["class"] == "game" for x in st["leases"] + st["waiters"]))


def acquire(holder, cls="batch", ttl=120, job=None, pid=None, vram_gb=24.0):
    """True: you hold the card. False: you are in line, call again (keeps your place)."""
    def go(st, now):
        mine = next((l for l in st["leases"] if l["holder"] == holder), None)
        if mine: mine["expires_at"] = now + ttl; return True
        old = next((w for w in st["waiters"] if w["holder"] == holder), None)
        since = old["since"] if old else now
        st["waiters"] = [w for w in st["waiters"] if w["holder"] != holder]
        ahead = any(RANK[w["class"]] > RANK[cls] or (w["class"] == cls and (w["since"], w["holder"]) < (since, holder))
                    for w in st["waiters"])
        me = {"holder": holder, "class": cls, "pid": pid or os.getpid(), "job": job,
              "size": {"vram_gb": vram_gb, "remote_cost_cents": None}}
        if st["leases"] or ahead or _game(st):
            st["waiters"].append({**me, "since": since, "seen": now}); return False
        st["leases"].append({**me, "since": now, "expires_at": now + ttl, "stop_requested_at": None,
                             "stop_reason": None, "alongside": False, "created_hold": False})
        return True
    return _step(go)


def renew(holder, ttl=120):
    """True: still yours. 'stop': yours, but finish up and release (a game runs or you were asked). None: lost it."""
    def go(st, now):
        mine = next((l for l in st["leases"] if l["holder"] == holder), None)
        if not mine: return None
        mine["expires_at"] = now + ttl
        return "stop" if mine["stop_requested_at"] or (mine["class"] != "game" and _game(st)) else True
    return _step(go)


def release(holder):
    """Give the card back, or leave the line."""
    def go(st, now):
        st["leases"] = [l for l in st["leases"] if l["holder"] != holder]
        st["waiters"] = [w for w in st["waiters"] if w["holder"] != holder]
    _step(go)


if __name__ == "__main__":      # card_client.py acquire HOLDER CLASS TTL PID | renew HOLDER TTL | release HOLDER
    cmd, holder, *a = sys.argv[1:]
    print(json.dumps(acquire(holder, a[0], int(a[1]), pid=int(a[2])) if cmd == "acquire"
                     else renew(holder, int(a[0])) if cmd == "renew" else release(holder)))
