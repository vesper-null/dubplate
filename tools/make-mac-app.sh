#!/bin/sh
# Makes dubplate.app around a Mac program, and next to it dubplate-macos.zip: the app, plus any other
# files given (the guide), to download or copy to a Mac. Used by tools/build-macos.sh and by the
# release build on GitHub.
#
#   sh tools/make-mac-app.sh PROGRAM ICON VERSION APP [FILE...]
#   e.g. sh tools/make-mac-app.sh target/universal/dubplate assets/icons/dubplate.icns 1.0.0 out/dubplate.app dubplate-guide.html
set -eu
BIN=$1 ICNS=$2 VERSION=$3 OUT=$4
shift 4

# the app: Contents/MacOS/dubplate is the program (the updater replaces it in place), started by
# Contents/MacOS/launch, the app's own program
NEW="$OUT.new"
rm -rf "$NEW"
mkdir -p "$NEW/Contents/MacOS" "$NEW/Contents/Resources"
cp "$BIN" "$NEW/Contents/MacOS/dubplate"
# the app icon: the Vesper Null crescent (made by tools/make-icons.py)
cp "$ICNS" "$NEW/Contents/Resources/dubplate.icns"
cat > "$NEW/Contents/MacOS/launch" <<'EOF'
#!/bin/sh
# dubplate.app, double-clicked: dubplate runs in a Terminal window, so there's a window to stop it
# with (close it, or Control-C); its page opens in the browser. Already running: its page opens.
if curl -fsm 1 http://127.0.0.1:8765/api/info >/dev/null 2>&1; then
    exec open http://localhost:8765
fi
exec open -a Terminal "$(dirname "$0")/dubplate"
EOF
chmod 755 "$NEW/Contents/MacOS/launch" "$NEW/Contents/MacOS/dubplate"
printf 'APPL????' > "$NEW/Contents/PkgInfo"
cat > "$NEW/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key>
	<string>dubplate</string>
	<key>CFBundleDisplayName</key>
	<string>dubplate</string>
	<key>CFBundleIdentifier</key>
	<string>io.github.vesper-null.dubplate</string>
	<key>CFBundleExecutable</key>
	<string>launch</string>
	<key>CFBundleIconFile</key>
	<string>dubplate</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleShortVersionString</key>
	<string>$VERSION</string>
	<key>CFBundleVersion</key>
	<string>$VERSION</string>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.music</string>
</dict>
</plist>
EOF
rm -rf "$OUT"
mv "$NEW" "$OUT"

# the zip: unix permissions kept, so both programs in it stay runnable (the Mac's Archive Utility
# honours them)
ZIP="$(dirname "$OUT")/dubplate-macos.zip"
python3 -I - "$OUT" "$ZIP" "$@" <<'EOF'
import os, sys, zipfile
app, out, extra = sys.argv[1], sys.argv[2], sys.argv[3:]
base = os.path.dirname(os.path.abspath(app))
with zipfile.ZipFile(out + ".new", "w", zipfile.ZIP_DEFLATED) as z:
    for root, dirs, files in os.walk(app):
        dirs.sort()
        for name in [""] + sorted(files):
            path = os.path.join(root, name) if name else root
            arc = os.path.relpath(path, base) + ("" if name else "/")
            info = zipfile.ZipInfo(arc, (1980, 1, 1, 0, 0, 0))
            info.create_system = 3  # unix, so the permissions below count
            info.external_attr = (os.stat(path).st_mode & 0xFFFF) << 16
            if name:
                info.compress_type = zipfile.ZIP_DEFLATED
                with open(path, "rb") as f:
                    z.writestr(info, f.read())
            else:
                z.writestr(info, b"")
    for path in extra:  # e.g. the guide, beside the app
        info = zipfile.ZipInfo(os.path.basename(path), (1980, 1, 1, 0, 0, 0))
        info.create_system = 3
        info.external_attr = 0o644 << 16
        info.compress_type = zipfile.ZIP_DEFLATED
        with open(path, "rb") as f:
            z.writestr(info, f.read())
os.replace(out + ".new", out)
EOF
