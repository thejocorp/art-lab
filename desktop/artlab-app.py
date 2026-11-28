#!/usr/bin/python3
"""Art Lab as a desktop app ("full glass frame", start in the tray, minimise into the
tray, its own icon, a start that feels premium).

A frameless Qt window with rounded corners (solid; KWin's blur only matters at the corners) shows http://127.0.0.1:8642/ (the page draws the
glass and the window buttons when <html> has the class "shell"). Minimise sends it to the tray; close and the
tray menu ask, then quit. One copy runs at a time: starting it again shows the window. The Art Lab server is started
(sudo -n run-artlab) when it is not running. Nothing here starts at boot.

    artlab-app           open the window (and the tray icon)
    artlab-app --tray    start in the tray only
    artlab-app #/live    open a room

Installed by desktop/install.sh as ~/.local/bin/artlab-app.
"""
import math
import os
import socket
import subprocess
import sys
import time

from PyQt6.QtCore import QRect, QSettings, Qt, QTimer, QUrl
from PyQt6.QtGui import QAction, QColor, QDesktopServices, QFont, QIcon, QLinearGradient, QPainter, QPainterPath, QPen, QPixmap
from PyQt6.QtNetwork import QLocalServer, QLocalSocket
from PyQt6.QtWebEngineCore import QWebEnginePage, QWebEngineProfile, QWebEngineScript
from PyQt6.QtWebEngineWidgets import QWebEngineView
from PyQt6.QtWidgets import QApplication, QMenu, QMessageBox, QSystemTrayIcon, QWidget

BASE = "http://127.0.0.1:8642/"
HOME = os.path.expanduser("~")
ICON = os.path.join(HOME, ".local/share/icons/hicolor/256x256/apps/art-lab-black.png")  # name: install.sh
SPLASH = os.path.join(HOME, ".local/share/artlab-app/splash.png")   # the big flask render; the icon if missing
SOCKET = "artlab-app-%d" % os.getuid()
RADIUS = 12   # window corners; 0 when maximised
GRIP = 6      # resize edge, px
BG = QColor(9, 13, 26)   # solid; the page draws the glass look


def server_up():
    try:
        with socket.create_connection(("127.0.0.1", 8642), timeout=0.3):
            return True
    except OSError:
        return False


def blur_rects(w, h, r):
    """KWin blur region as rows that follow the rounded corners (x, y, w, h each)."""
    if r <= 0:
        return [0, 0, w, h]
    out = []
    for y in range(r):
        d = r - math.sqrt(max(0.0, r * r - (r - y - 0.5) ** 2))
        dx = int(math.ceil(d))
        out += [dx, y, w - 2 * dx, 1, dx, h - 1 - y, w - 2 * dx, 1]
    return out + [0, r, w, h - 2 * r]


assert blur_rects(100, 50, 0) == [0, 0, 100, 50]
assert blur_rects(100, 50, 4)[-4:] == [0, 4, 100, 42] and len(blur_rects(100, 50, 4)) == 4 * 8 + 4


class Page(QWebEnginePage):
    """Our pages stay in the window; every other address opens in the normal browser. The page asks the window
    for a move or a button through console lines "artlab-shell:<command>"."""

    def __init__(self, profile, win):
        super().__init__(profile, win)
        self.win = win

    def acceptNavigationRequest(self, url, kind, main):
        if url.toString().startswith(BASE) or url.scheme() in ("data", "blob", "about"):
            return True
        QDesktopServices.openUrl(url)
        return False

    def createWindow(self, kind):
        # target=_blank: a throwaway page whose first address goes to the browser
        page = Page(self.profile(), self.win)
        page.urlChanged.connect(lambda u: (QDesktopServices.openUrl(u), page.deleteLater()))
        return page

    def javaScriptConsoleMessage(self, level, message, line, source):
        # the line comes from the injected artlabShell (source "userscript:artlab-shell"; checking the
        # source for BASE would drop every move and button), so the page's own address is what is checked
        if message.startswith("artlab-shell:") and self.url().toString().startswith(BASE):
            self.win.command(message.split(":", 1)[1])


class Grip(QWidget):
    """An invisible strip on a window edge that hands a resize to the window manager."""

    def __init__(self, win, edges, cursor):
        super().__init__(win)
        self.edges = edges
        self.setCursor(cursor)

    def mousePressEvent(self, e):
        if e.button() == Qt.MouseButton.LeftButton:
            self.window().windowHandle().startSystemResize(self.edges)


class Window(QWidget):
    def __init__(self, profile, start_path):
        super().__init__()
        self.quitting = False
        self.shown_at = 0.0
        self.loaded = False
        self.started = False
        self.splash_alpha = 1.0
        self.tick = 0
        self.tries = 0
        self.setWindowTitle("Art Lab")
        self.setWindowFlag(Qt.WindowType.FramelessWindowHint)
        self.setAttribute(Qt.WidgetAttribute.WA_TranslucentBackground)
        self.setMinimumSize(720, 480)
        self.icon = QPixmap(SPLASH if os.path.exists(SPLASH) else ICON)

        self.view = QWebEngineView(self)
        self.page = Page(profile, self)
        self.page.setBackgroundColor(Qt.GlobalColor.transparent)
        self.view.setPage(self.page)
        self.view.hide()
        self.page.loadFinished.connect(self.on_loaded)
        self.target = BASE + start_path.lstrip("/")

        E, C = Qt.Edge, Qt.CursorShape
        self.grips = [
            (Grip(self, E.LeftEdge, C.SizeHorCursor), "l"), (Grip(self, E.RightEdge, C.SizeHorCursor), "r"),
            (Grip(self, E.TopEdge, C.SizeVerCursor), "t"), (Grip(self, E.BottomEdge, C.SizeVerCursor), "b"),
            (Grip(self, E.TopEdge | E.LeftEdge, C.SizeFDiagCursor), "tl"),
            (Grip(self, E.BottomEdge | E.RightEdge, C.SizeFDiagCursor), "br"),
            (Grip(self, E.TopEdge | E.RightEdge, C.SizeBDiagCursor), "tr"),
            (Grip(self, E.BottomEdge | E.LeftEdge, C.SizeBDiagCursor), "bl"),
        ]
        self.anim = QTimer(self, interval=16, timeout=self.step)
        self.fade = QTimer(self, interval=16, timeout=self.fade_step)
        self.blur_timer = QTimer(self, singleShot=True, interval=60, timeout=self.set_blur)

        if not self.restoreGeometry(QSettings("artlab", "app").value("geometry", b"")):
            self.resize(1600, 1000)

    # ---- start: the glass with the flask until the page is ready ----
    def begin(self):
        if self.started:
            return
        self.started = True
        self.anim.start()
        if not server_up():
            subprocess.Popen(["sudo", "-n", "/usr/local/sbin/run-artlab"], stdout=subprocess.DEVNULL,
                             stderr=subprocess.DEVNULL, start_new_session=True)
        # the voice worker takes the speech jobs; without it a voice line waits for a worker forever
        subprocess.Popen(["systemctl", "--user", "start", "artlab-voice"], stdout=subprocess.DEVNULL,
                         stderr=subprocess.DEVNULL, start_new_session=True)
        self.load()

    def load(self):
        if server_up():
            self.page.load(QUrl(self.target))
        else:
            self.retry()

    def retry(self):
        self.tries += 1
        if self.tries < 60:
            QTimer.singleShot(250, self.load)

    def on_loaded(self, ok):
        if self.loaded:   # a reload (Art Lab restarted): the page fades in again
            self.page.runJavaScript("document.documentElement.classList.add('arrived')")
            return
        if not ok:
            return self.retry()
        self.loaded = True
        self.fade.start()

    def fade_step(self):
        self.splash_alpha = max(0.0, self.splash_alpha - 0.07)
        self.update()
        if self.splash_alpha <= 0:
            self.fade.stop()
            self.anim.stop()
            self.view.show()
            self.view.setFocus()
            self.page.runJavaScript("document.documentElement.classList.add('arrived')")

    def step(self):
        self.tick += 1
        if self.isVisible():
            self.update()

    def paintEvent(self, _):
        if self.view.isVisible():
            return
        p = QPainter(self)
        p.setRenderHint(QPainter.RenderHint.Antialiasing)
        r = self.radius()
        path = QPainterPath()
        path.addRoundedRect(0.5, 0.5, self.width() - 1, self.height() - 1, r, r)
        p.fillPath(path, BG)
        p.setPen(QPen(QColor(255, 255, 255, 46), 1))
        p.drawPath(path)
        a = self.splash_alpha
        if a <= 0:
            return
        cx, cy = self.width() / 2, self.height() / 2 - 30
        # just the clean flask, nothing behind it
        p.setOpacity(a)
        if not self.icon.isNull():
            s = 240
            p.drawPixmap(QRect(int(cx - s / 2), int(cy - s / 2), s, s), self.icon)
        f = QFont("Geist", 22)
        f.setWeight(QFont.Weight.Medium)
        p.setFont(f)
        p.setPen(QColor(238, 241, 248))
        p.drawText(QRect(0, int(cy + 128), self.width(), 40), Qt.AlignmentFlag.AlignHCenter, "Art Lab")
        # a burette mark that fills while the lab opens
        w = 160
        x0, y0 = int(cx - w / 2), int(cy + 180)
        p.setPen(Qt.PenStyle.NoPen)
        p.setBrush(QColor(255, 255, 255, 30))
        p.drawRoundedRect(x0, y0, w, 2, 1, 1)
        fill = 1.0 if self.loaded else (self.tick % 90) / 90
        g = QLinearGradient(x0, 0, x0 + w, 0)
        g.setColorAt(0, QColor(79, 151, 255))
        g.setColorAt(1, QColor(109, 108, 255))
        p.setBrush(g)
        p.drawRoundedRect(x0, y0, int(w * fill), 2, 1, 1)

    # ---- window: glass, edges, buttons ----
    def radius(self):
        return 0 if self.isMaximized() else RADIUS

    def resizeEvent(self, e):
        self.view.setGeometry(self.rect())
        w, h, g = self.width(), self.height(), GRIP
        places = {"l": (0, g, g, h - 2 * g), "r": (w - g, g, g, h - 2 * g), "t": (g, 0, w - 2 * g, g),
                  "b": (g, h - g, w - 2 * g, g), "tl": (0, 0, g, g), "br": (w - g, h - g, g, g),
                  "tr": (w - g, 0, g, g), "bl": (0, h - g, g, g)}
        for grip, k in self.grips:
            grip.setGeometry(*places[k])
            grip.setVisible(not self.isMaximized())
            grip.raise_()
        self.blur_timer.start()

    def set_blur(self):
        if not self.isVisible():
            return
        rects = ",".join(str(v) for v in blur_rects(self.width(), self.height(), self.radius()))
        subprocess.run(["xprop", "-id", str(int(self.winId())), "-f", "_KDE_NET_WM_BLUR_BEHIND_REGION", "32c",
                        "-set", "_KDE_NET_WM_BLUR_BEHIND_REGION", rects], check=False)
        self.page.runJavaScript("document.documentElement.classList.toggle('max', %s)"
                                % ("true" if self.isMaximized() else "false"))

    def showEvent(self, e):
        self.blur_timer.start()

    def changeEvent(self, e):
        if e.type() == e.Type.WindowStateChange:
            # minimise means: into the tray. Decide a moment later, and only if it is still minimised: while the
            # window comes back, KWin can report "minimised" for a few milliseconds
            if self.isMinimized() and time.monotonic() - self.shown_at > 1:
                QTimer.singleShot(200, lambda: self.isMinimized() and self.to_tray())
            self.resizeEvent(None)

    def closeEvent(self, e):
        if self.quitting:
            QSettings("artlab", "app").setValue("geometry", self.saveGeometry())
            return e.accept()
        e.ignore()
        self.ask_quit()

    def ask_quit(self):
        # the X asks the same as the tray's Quit. Quitting closes the window and the tray icon; the Art
        # Lab server keeps running
        box = QMessageBox()
        box.setWindowTitle("Quit Art Lab")
        box.setText("Quit Art Lab?")
        box.setInformativeText("The window and the tray icon close. Jobs that run keep going on the Art Lab server. "
                               "To keep Art Lab in the tray, minimise the window instead.")
        yes = box.addButton("Quit", QMessageBox.ButtonRole.AcceptRole)
        box.addButton("Cancel", QMessageBox.ButtonRole.RejectRole)
        box.setDefaultButton(yes)
        box.exec()
        if box.clickedButton() is not yes:
            return
        self.quitting = True
        self.close()
        QApplication.quit()

    def to_tray(self):
        QSettings("artlab", "app").setValue("geometry", self.saveGeometry())
        # only hide. Clearing "minimised" on a hidden window makes Qt on X11 map it again behind its own back:
        # a dead copy stayed on screen and took no clicks (desktop/test_window_minimise.py)
        self.hide()

    def bring(self, path=None):
        self.shown_at = time.monotonic()
        if path:
            self.page.runJavaScript("location.hash = %r" % ("#" + path.split("#", 1)[-1]))
        # leave "minimised" first, then show: one normal map, and a maximised window comes back maximised
        self.setWindowState(self.windowState() & ~Qt.WindowState.WindowMinimized)
        self.show()
        self.raise_()
        self.activateWindow()
        self.begin()

    def command(self, c):
        h = self.windowHandle()
        if c == "move" and h:
            h.startSystemMove()
        elif c == "min":
            self.to_tray()
        elif c == "close":
            self.ask_quit()
        elif c == "max":
            self.showNormal() if self.isMaximized() else self.showMaximized()


def main():
    args = sys.argv[1:]
    tray_only = "--tray" in args
    path = next((a for a in args if a.startswith("#") or a.startswith("/")), "")

    QApplication.setApplicationName("artlab")
    QApplication.setDesktopFileName("art-lab")   # KWin and the taskbar take the icon from art-lab.desktop
    app = QApplication(["artlab"] + args)

    # one copy: a second start shows the open window
    probe = QLocalSocket()
    probe.connectToServer(SOCKET)
    if probe.waitForConnected(300):
        probe.write(("tray" if tray_only else "show " + path).encode())
        probe.flush()
        probe.waitForDisconnected(2000)   # the open copy hangs up once it has read the message
        return 0

    app.setQuitOnLastWindowClosed(False)
    icon = QIcon(ICON)
    app.setWindowIcon(icon)

    profile = QWebEngineProfile("artlab", app)   # its own storage (the night or day choice)
    # no disk cache: a restart always loads the page Art Lab serves now (an old app.css stayed an hour)
    profile.setHttpCacheType(QWebEngineProfile.HttpCacheType.MemoryHttpCache)
    profile.downloadRequested.connect(lambda d: (d.setDownloadDirectory(os.path.join(HOME, "Downloads")), d.accept()))
    shell = QWebEngineScript()
    shell.setName("artlab-shell")
    shell.setInjectionPoint(QWebEngineScript.InjectionPoint.DocumentCreation)
    shell.setWorldId(QWebEngineScript.ScriptWorldId.MainWorld)
    # the page's head script sees artlabShell and marks itself (html.shell); <html> does not exist yet at this point
    shell.setSourceCode("window.artlabShell={cmd:function(c){console.log('artlab-shell:'+c)}};")
    profile.scripts().insert(shell)

    win = Window(profile, path)
    server = QLocalServer()
    QLocalServer.removeServer(SOCKET)
    server.listen(SOCKET)

    def incoming():
        # read when the bytes arrive, never block the window waiting for them
        while server.hasPendingConnections():
            c = server.nextPendingConnection()

            def read(c=c):
                msg = bytes(c.readAll()).decode(errors="replace")
                if msg.startswith("show"):
                    win.bring(msg[5:].strip() or None)
                c.disconnectFromServer()
            c.readyRead.connect(read)
            c.disconnected.connect(c.deleteLater)
            if c.bytesAvailable():
                read()
    server.newConnection.connect(incoming)

    tray = QSystemTrayIcon(icon)
    tray.setToolTip("Art Lab")
    menu = QMenu()

    def room(p):
        return lambda: win.bring(p)
    for label, p in (("Open Art Lab", "#/"), ("Social & Live", "#/live"), ("Images", "#/images")):
        a = QAction(label, menu)
        a.triggered.connect(room(p))
        menu.addAction(a)
    menu.addSeparator()
    quit_ = QAction("Quit Art Lab", menu)
    quit_.triggered.connect(win.ask_quit)
    menu.addAction(quit_)
    tray.setContextMenu(menu)

    def clicked(why):
        if why == QSystemTrayIcon.ActivationReason.Trigger:
            win.to_tray() if win.isVisible() and win.isActiveWindow() else win.bring()
    tray.activated.connect(clicked)
    tray.show()

    win.begin()          # in the tray too: the page loads in the background, so opening is instant
    if not tray_only:
        win.show()
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())
