#!/bin/bash
# Installs the Art Lab desktop window for the current user: ~/.local/bin/artlab-app becomes
# desktop/artlab-app.py (glass window + tray). A launcher already there is kept in ~/.local/share/artlab-app/backup.
# Icons: desktop/icons/<size>.png (16..512) go to hicolor as $icon.png, desktop/icons/splash.png to the start
# screen. Nothing starts at boot. Undo: cp ~/.local/share/artlab-app/backup/artlab-app-chromium ~/.local/bin/artlab-app
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bak="$HOME/.local/share/artlab-app/backup"
# KDE caches an icon's picture by its name, so a new picture gets a new name
icon=art-lab-black  # black liquid
mkdir -p "$bak" "$HOME/.local/share/artlab-app"
python3 -c "import PyQt6.QtWebEngineWidgets" || { echo "needs: sudo apt install python3-pyqt6.qtwebengine"; exit 1; }

if [ -f "$HOME/.local/bin/artlab-app" ] && ! grep -q PyQt6 "$HOME/.local/bin/artlab-app"; then
    cp -p "$HOME/.local/bin/artlab-app" "$bak/artlab-app-chromium"
fi
install -m 755 "$here/artlab-app.py" "$HOME/.local/bin/artlab-app"
install -m 755 "$here/work-step" "$HOME/.local/bin/work-step"  # agents write the work board with it

if [ -d "$here/icons" ]; then
    for f in "$here"/icons/[0-9]*.png; do
        n=$(basename "$f" .png)
        install -D -m 644 "$f" "$HOME/.local/share/icons/hicolor/${n}x${n}/apps/$icon.png"
    done
    [ -f "$here/icons/splash.png" ] && install -m 644 "$here/icons/splash.png" "$HOME/.local/share/artlab-app/splash.png"
    # a PNG set wins only when no SVG of the same name sits in scalable/
    if [ -f "$HOME/.local/share/icons/hicolor/scalable/apps/art-lab.svg" ]; then
        mv "$HOME/.local/share/icons/hicolor/scalable/apps/art-lab.svg" "$bak/art-lab-scalable-$(date +%Y%m%d%H%M).svg"
    fi
    touch "$HOME/.local/share/icons/hicolor"
    gtk-update-icon-cache -q -t "$HOME/.local/share/icons/hicolor" 2>/dev/null || true
fi

# the window says it is art-lab.desktop and its class is artlab, so the taskbar shows this icon
for d in "$HOME/.local/share/applications/art-lab.desktop" "$HOME/Desktop/art-lab.desktop"; do
    [ -f "$d" ] || continue
    sed -i -e 's|^Exec=.*|Exec=artlab-app|' -e 's|^StartupWMClass=.*|StartupWMClass=artlab|' -e "s|^Icon=.*|Icon=$icon|" "$d"
done
kbuildsycoca6 >/dev/null 2>&1 || true
echo "Art Lab window installed: open it from the flask icon (artlab-app), or artlab-app --tray"
