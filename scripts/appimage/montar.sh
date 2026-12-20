#!/bin/sh
# Runs inside the image of scripts/appimage/Dockerfile (scripts/appimage.sh starts it): builds Onda from
# /src and puts Onda-<version>-x86_64.AppImage in /out, with the runtime /runtime.
#
# What goes inside: the program, GTK and what it was compiled with (/opt/onda), Ubuntu's GStreamer with the
# base, good, ugly, libav, ALSA and GL plugins and two of the bad set, every library these link, the Adwaita icons, the settings schemas and the
# translations. What stays the computer's own, because its graphics drivers link it too and a copy older
# than the computer's would break them, or because it carries the computer's own configuration: the C and
# C++ libraries, the graphics libraries (libGL, libEGL, libgbm, libdrm), ALSA's library, zlib, zstd, expat,
# fontconfig, FreeType and the X11 client libraries the graphics drivers use.
set -eu

version=$(sed -n 's/^version = "\(.*\)"/\1/p' /src/Cargo.toml | head -1)
work=$(mktemp -d)
cp -a /src/. "$work/src"
cd "$work/src"
CARGO_TARGET_DIR="$work/target" cargo build --release --locked -p koema-onda

app="$work/Onda.AppDir"
mkdir -p "$app/usr/bin" "$app/usr/lib/gstreamer-1.0" "$app/usr/libexec" "$app/usr/share/glib-2.0/schemas" \
  "$app/usr/share/icons" "$app/usr/share/applications" "$app/usr/lib/gio/modules"
install -m755 "$work/target/release/koema-onda" "$app/usr/bin/"
for po in po/*.po; do
  lang=$(basename "$po" .po)
  mkdir -p "$app/usr/share/locale/$lang/LC_MESSAGES"
  msgfmt -o "$app/usr/share/locale/$lang/LC_MESSAGES/koema-onda.mo" "$po"
done

# GStreamer: the plugins of these packages (ugly: the ASF of WMA and WMV), but the text-art video output and any whose libraries are not
# here; and the scanner that reads them
multiarch=/usr/lib/x86_64-linux-gnu
dpkg -L libgstreamer1.0-0 gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-libav gstreamer1.0-gl \
    gstreamer1.0-alsa gstreamer1.0-plugins-ugly |
  grep "^$multiarch/gstreamer-1.0/.*\.so$" | grep -v '/libgstcacasink\.so$' |
  while read -r plugin; do
    ldd "$plugin" | grep -q "not found" || { cp -L "$plugin" "$app/usr/lib/gstreamer-1.0/"; echo "$plugin" >> "$work/origins"; }
  done
# of the bad set, only the parsers the decoders need (H.264, H.265, MPEG video) and the MPEG-TS reader
dpkg -L gstreamer1.0-plugins-bad | grep -E '/libgst(videoparsersbad|mpegtsdemux)\.so$' |
  while read -r plugin; do cp -L "$plugin" "$app/usr/lib/gstreamer-1.0/"; echo "$plugin" >> "$work/origins"; done
cp -L "$multiarch/gstreamer1.0/gstreamer-1.0/gst-plugin-scanner" "$app/usr/libexec/"
echo "$multiarch/gstreamer1.0/gstreamer-1.0/gst-plugin-scanner" >> "$work/origins"

kept_out='^(ld-linux.*|libc|libm|libdl|libpthread|librt|libresolv|libutil|libanl|libmvec|libnss_.*|libstdc\+\+|libgcc_s|libGL.*|libEGL|libOpenGL|libgbm|libdrm.*|libasound|libz|libzstd|libexpat|libfontconfig|libfreetype|libX11|libX11-xcb|libxcb|libxcb-(dri2|dri3|glx|present|randr|shm|sync|xfixes)|libxshmfence|libXau|libXdmcp)\.so'
{ echo "$app/usr/bin/koema-onda"; echo "$app/usr/libexec/gst-plugin-scanner"; ls "$app"/usr/lib/gstreamer-1.0/*.so; } |
  while read -r elf; do ldd "$elf" | awk '$2 == "=>" && $3 ~ /^\// { print $3 }'; done | sort -u |
  while read -r lib; do
    basename "$lib" | grep -Eq "$kept_out" || { cp -L --update=none "$lib" "$app/usr/lib/"; echo "$lib" >> "$work/origins"; }
  done

# GTK's settings schemas and the computer-independent data: the icons, the desktop file, Onda's icon
cp /opt/onda/share/glib-2.0/schemas/*.xml "$app/usr/share/glib-2.0/schemas/"
glib-compile-schemas "$app/usr/share/glib-2.0/schemas"
cp -a /usr/share/icons/Adwaita /usr/share/icons/hicolor "$app/usr/share/icons/"
install -Dm644 crates/koema-onda/data/org.koema.Onda.svg -t "$app/usr/share/icons/hicolor/scalable/apps"
install -Dm644 crates/koema-onda/data/org.koema.Onda-symbolic.svg -t "$app/usr/share/icons/hicolor/symbolic/apps"
install -m644 crates/koema-onda/data/org.koema.Onda.desktop "$app/usr/share/applications/"
cp crates/koema-onda/data/org.koema.Onda.desktop crates/koema-onda/data/org.koema.Onda.svg "$app/"
cp crates/koema-onda/data/org.koema.Onda.svg "$app/.DirIcon"
install -Dm644 LICENSE -t "$app/usr/share/licenses/koema-onda"

# The licences of everything inside, in usr/share/licenses: what was compiled in the base (/opt/onda), Rust's
# standard library, every crate built into the program, and the copyright file of each Ubuntu package a
# file inside comes from. A file inside with no known origin stops the build.
lic="$app/usr/share/licenses"
cp -a /opt/onda/share/licenses/. "$lic/"
mkdir -p "$lic/rust" && cp -a /opt/rust/share/doc/rust/COPYRIGHT-library.html /opt/rust/share/doc/rust/licenses "$lic/rust/"
python3 - "$lic/koema-onda/crates" <<'PY'
import glob, os, shutil, subprocess, sys, tomllib
out = sys.argv[1]
tree = subprocess.run(["cargo", "tree", "-p", "koema-onda", "-e", "normal", "--prefix", "none", "--locked"],
                      check=True, capture_output=True, text=True).stdout.splitlines()
built = {tuple(line.split()[:2]) for line in tree if line.strip() and "(/" not in line}
home = os.environ.get("CARGO_HOME", os.path.expanduser("~/.cargo"))
missing = []
for name, version in sorted(built):
    folders = glob.glob(os.path.join(home, "registry", "src", "*", name + "-" + version[1:]))
    if not folders:
        sys.exit("no source folder for the crate " + name + " " + version)
    folder = folders[0]
    with open(os.path.join(folder, "Cargo.toml"), "rb") as f:
        expression = tomllib.load(f).get("package", {}).get("license", "")
    texts = [f for pattern in ("LICENSE*", "LICENCE*", "COPYING*", "NOTICE*", "UNLICENSE*", "license*")
             for f in glob.glob(os.path.join(folder, pattern)) if os.path.isfile(f)]
    target = os.path.join(out, name + "-" + version[1:])
    os.makedirs(target, exist_ok=True)
    with open(os.path.join(target, "LICENSE-EXPRESSION"), "w") as f:
        f.write(str(expression) + "\n")
    for text in texts:
        shutil.copy(text, target)
    if not texts:
        missing.append(name + " " + version + " (" + str(expression) + ")")
print(len(built), "crates; with no licence text of their own (the expression is kept; the texts are in usr/share/licenses/rust/licenses):")
for line in missing:
    print("  " + line)
PY
{ cat "$work/origins"; echo /usr/share/icons/Adwaita/index.theme; echo /usr/share/icons/hicolor/index.theme; } | sort -u |
  while read -r file; do
    real=$(readlink -f "$file")
    case "$real" in /opt/onda/*) continue ;; esac
    owner=$(dpkg -S "$real" 2>/dev/null || dpkg -S "${real#/usr}" 2>/dev/null || dpkg -S "$file" 2>/dev/null) ||
      { echo "no known origin, so no licence: $file" >&2; touch "$work/no-origin"; continue; }
    echo "$owner" | head -1 | cut -d: -f1
  done | sort -u > "$work/packages"
[ ! -e "$work/no-origin" ] || exit 1
while read -r package; do
  install -Dm644 "/usr/share/doc/$package/copyright" "$lic/ubuntu/$package/copyright"
done < "$work/packages"
echo "$(wc -l < "$work/packages") Ubuntu packages, $(ls /opt/onda/share/licenses | wc -l) compiled in the base"

# the start: what is inside first; GStreamer's registry kept per user, apart from the computer's own
cat > "$app/AppRun" <<'EOF'
#!/bin/sh
# shortcut: LD_LIBRARY_PATH reaches the programs Onda starts too; a library path written into the
# binaries (patchelf) instead, if one of them breaks
here=$(dirname "$(readlink -f "$0")")
export LD_LIBRARY_PATH="$here/usr/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
export GST_PLUGIN_SYSTEM_PATH_1_0="$here/usr/lib/gstreamer-1.0"
export GST_PLUGIN_PATH_1_0=""
export GST_PLUGIN_SCANNER_1_0="$here/usr/libexec/gst-plugin-scanner"
export GST_REGISTRY_1_0="${XDG_CACHE_HOME:-$HOME/.cache}/onda-appimage/gstreamer-registry.bin"
export GSETTINGS_SCHEMA_DIR="$here/usr/share/glib-2.0/schemas"
export GIO_MODULE_DIR="$here/usr/lib/gio/modules"
export XDG_DATA_DIRS="$here/usr/share:${XDG_DATA_DIRS:-/usr/local/share:/usr/share}"
export ONDA_LOCALEDIR="$here/usr/share/locale"
exec "$here/usr/bin/koema-onda" "$@"
EOF
chmod 755 "$app/AppRun"

mksquashfs "$app" "$work/onda.squashfs" -root-owned -noappend -comp zstd -quiet
image="/out/Onda-$version-x86_64.AppImage"
cat /runtime "$work/onda.squashfs" > "$image"
chmod 755 "$image"
rm -rf "$work"
echo "$image"
