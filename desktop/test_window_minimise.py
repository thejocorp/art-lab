#!/usr/bin/env python3
"""Minimise, show and maximise the Art Lab window under its own hidden X screen and KWin, and check what X and
KWin really see. Nothing opens on the real desktop; its socket and settings live in a private folder.

    desktop/test_window_minimise.py      # with the Art Lab server running (the window never starts it then)

Needs Xvfb, kwin_x11, xdotool, xwininfo, xprop, wmctrl. Exits 0 when every step is right.
The bug it guards: the window hid itself on minimise and then cleared "minimised"; on X11 Qt maps a
hidden window again when that flag is cleared, so a dead copy stayed on screen and took no clicks.
Last it presses the page's X: it must ask like the tray's Quit, Cancel keeps the window, Quit
ends the app.
"""
import os
import shutil
import subprocess
import sys
import tempfile
import time

WINDOW = os.path.join(os.path.dirname(os.path.abspath(__file__)), "artlab-app.py")


def main():
    need = [t for t in ("Xvfb", "kwin_x11", "xdotool", "xwininfo", "xprop", "wmctrl", "dbus-run-session") if not shutil.which(t)]
    if need:
        sys.exit("missing: " + ", ".join(need))
    d = tempfile.mkdtemp(prefix="hiai-win-")
    os.chmod(d, 0o700)
    disp = ":%d" % (90 + os.getpid() % 9)
    env = dict(os.environ, DISPLAY=disp, XDG_RUNTIME_DIR=d, TMPDIR=d, XDG_CONFIG_HOME=d,
               XDG_CURRENT_DESKTOP="KDE", KDE_FULL_SESSION="true", KDE_SESSION_VERSION="6")
    # each in its own process group, so the end takes every child with it
    procs = [subprocess.Popen(["Xvfb", disp, "-screen", "0", "1600x1000x24", "-nolisten", "tcp"], stderr=subprocess.DEVNULL, start_new_session=True)]
    time.sleep(1.5)
    procs.append(subprocess.Popen(["dbus-run-session", "kwin_x11"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True))
    time.sleep(4)
    cmd = [sys.executable, WINDOW]
    app = subprocess.Popen(cmd, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    procs.append(app)
    run = lambda *a: subprocess.run(a, capture_output=True, text=True, env=env).stdout

    def seen(wid):
        mapped = "IsViewable" in run("xwininfo", "-id", wid)
        iconic_or_normal = "window state" in run("xprop", "-id", wid, "WM_STATE")
        managed = format(int(wid, 16), "#x") in run("xprop", "-root", "_NET_CLIENT_LIST")
        maxed = "MAXIMIZED_HORZ" in run("xprop", "-id", wid, "_NET_WM_STATE")
        return mapped, iconic_or_normal, managed, maxed

    bad = []
    try:
        wid = None
        for _ in range(40):
            time.sleep(0.5)
            ids = run("xdotool", "search", "--onlyvisible", "--pid", str(app.pid)).split()
            if ids:
                wid = hex(int(ids[-1]))
                break
        if not wid:
            sys.exit("the window never showed")
        time.sleep(2)
        def check(name, ok):
            s = seen(wid)
            good = ok(s)
            print("%-34s %s  mapped=%s managed=%s maximised=%s" % (name, "ok " if good else "BAD", s[0], s[2], s[3]))
            if not good:
                bad.append(name)
        run("wmctrl", "-i", "-r", wid, "-b", "remove,maximized_vert,maximized_horz")
        time.sleep(1.5)
        for maxed in (False, True):
            word = "maximised" if maxed else "normal"
            run("xdotool", "windowminimize", wid)
            time.sleep(2)
            check("%s: minimised leaves the screen" % word, lambda s: not s[0] and not s[2])
            subprocess.run(cmd, env=env, capture_output=True, timeout=15)   # a second start asks for "show"
            time.sleep(2)
            check("%s: show brings it back" % word, lambda s: s[0] and s[1] and s[2] and s[3] == maxed)
            run("wmctrl", "-i", "-r", wid, "-b", "add,maximized_vert,maximized_horz")
            time.sleep(1.5)

        def press_x_then(key):
            # shortcut: the X sits 57 px from the right and 28 px down on this 1600 px wide window; measure again if the header changes
            run("xdotool", "mousemove", "--window", wid, "1543", "28", "click", "1")
            time.sleep(2)
            box = run("xdotool", "search", "--onlyvisible", "--name", "^Quit Art Lab$").split()
            if box:
                run("xdotool", "windowactivate", "--sync", box[-1], "key", key)
            time.sleep(2)
            return bool(box)
        asked = press_x_then("Escape")
        check("X asks, Cancel keeps the window", lambda s: asked and s[0] and s[2] and app.poll() is None)
        asked = press_x_then("Return")
        ended = app.poll() is not None
        print("%-34s %s  asked=%s app_ended=%s" % ("X asks, Quit ends the app", "ok " if asked and ended else "BAD", asked, ended))
        if not (asked and ended):
            bad.append("X quits")
    finally:
        for p in reversed(procs):
            try:
                os.killpg(p.pid, 9)
            except ProcessLookupError:
                pass
        shutil.rmtree(d, ignore_errors=True)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
