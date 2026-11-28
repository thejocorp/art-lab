"""The smallest card keeper client (19 lines of code, stdlib only). It takes the card when nobody holds it.
It does NOT know about games, priorities or the queue: use card_client.py for those."""
import fcntl, json, os, time
D = os.environ.get("ARTLAB_CARD_DIR", f"/run/user/{os.getuid()}/artlab-card")
def step(fn):                                    # one locked read-modify-write of card.json
    os.makedirs(D, exist_ok=True)
    with open(f"{D}/card.lock", "a+") as lk:
        fcntl.flock(lk, fcntl.LOCK_EX)           # blocks; the kernel frees it if we die
        try: st = json.load(open(f"{D}/card.json"))
        except (OSError, ValueError): st = {"version": 1, "leases": [], "waiters": []}
        st["leases"] = [l for l in st["leases"] if l["expires_at"] > time.time()]
        out = fn(st)
        json.dump(st, open(f"{D}/card.json.tmp", "w")); os.replace(f"{D}/card.json.tmp", f"{D}/card.json")
        return out
def acquire(me, ttl=120):                        # True = yours (call again before ttl to renew), False = somebody else holds it
    def go(st):
        if any(l["holder"] != me for l in st["leases"]): return False
        now = int(time.time())
        st["leases"] = [{"holder": me, "class": "batch", "pid": os.getppid(), "since": now, "expires_at": now + ttl}]
        return True
    return step(go)
def release(me): step(lambda st: st.update(leases=[l for l in st["leases"] if l["holder"] != me]))
if __name__ == "__main__":                       # python3 card_min.py acquire|release HOLDER
    import sys; print(json.dumps(acquire(sys.argv[2]) if sys.argv[1] == "acquire" else release(sys.argv[2])))
