#!/bin/bash
# Packs a built desktop app with the atom CLI next to it, so it works on first start.
#   package.sh NAME TARGET   (run from the repo root after both release builds)
# Linux:   Atom-NAME.tar.gz  (atom-app, atom, atom.desktop, icon)
# macOS:   Atom-NAME.zip     (Atom.app, ad-hoc signed; the CLI in Contents/Resources)
# Windows: Atom-NAME.zip     (atom-app.exe, atom.exe)
set -euo pipefail
name=$1 target=$2
here=$(cd "$(dirname "$0")" && pwd)
version=$(grep -m1 '^version' apps/atom-app/Cargo.toml | cut -d'"' -f2)
app=apps/atom-app/target/$target/release
cli=target/$target/release
out=dist && rm -rf "$out" && mkdir -p "$out"
case "$target" in
  *-linux-*)
    d=$out/atom-app && mkdir -p "$d"
    cp "$app/atom-app" "$cli/atom" "$d/"
    cp "$here/icon-256.png" "$d/atom.png"
    cat > "$d/atom.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=Atom
Comment=Coding agent on your computers
Exec=atom-app
Icon=atom
Categories=Development;
DESK
    cat > "$d/install.sh" <<'INST'
#!/bin/sh
# Installs the app for this user: ~/.local/bin and a menu entry.
set -e
cd "$(dirname "$0")"
mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons/hicolor/256x256/apps
cp atom-app ~/.local/bin/ && { command -v atom >/dev/null || cp atom ~/.local/bin/; }
cp atom.png ~/.local/share/icons/hicolor/256x256/apps/atom.png
sed "s|Exec=atom-app|Exec=$HOME/.local/bin/atom-app|" atom.desktop > ~/.local/share/applications/atom.desktop
echo "Installed. Start Atom from your app menu, or run ~/.local/bin/atom-app"
INST
    chmod +x "$d/install.sh" "$d/atom-app" "$d/atom"
    tar -C "$out" -czf "Atom-$name.tar.gz" atom-app
    echo "Atom-$name.tar.gz" ;;
  *-apple-darwin)
    b=$out/Atom.app/Contents && mkdir -p "$b/MacOS" "$b/Resources"
    cp "$app/atom-app" "$b/MacOS/Atom"
    cp "$cli/atom" "$b/Resources/atom"
    set=$out/Atom.iconset && mkdir -p "$set"
    for s in 16 32 128 256 512; do
      sips -z $s $s "$here/icon-1024.png" --out "$set/icon_${s}x${s}.png" >/dev/null
      sips -z $((s * 2)) $((s * 2)) "$here/icon-1024.png" --out "$set/icon_${s}x${s}@2x.png" >/dev/null
    done
    iconutil -c icns "$set" -o "$b/Resources/Atom.icns" && rm -rf "$set"
    sed "s/@VERSION@/$version/g" "$here/Info-macos.plist" > "$b/Info.plist"
    codesign --force --deep -s - "$out/Atom.app"
    (cd "$out" && ditto -c -k --keepParent Atom.app "../Atom-$name.zip")
    echo "Atom-$name.zip" ;;
  *-windows-*)
    d=$out/Atom && mkdir -p "$d"
    cp "$app/atom-app.exe" "$cli/atom.exe" "$d/"
    (cd "$out" && 7z a -tzip -bso0 "../Atom-$name.zip" Atom)
    echo "Atom-$name.zip" ;;
  *) echo "unknown target $target" >&2; exit 1 ;;
esac
