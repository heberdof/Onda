#!/bin/sh
# Usage: scripts/appimage.sh <runtime-x86_64> <output folder>
# Builds Onda-<version>-x86_64.AppImage, for other distributions, from this tree's committed state.
# Run it on an up-to-date Arch Linux (a container is enough) with: base-devel cargo gettext gtk4
# gstreamer gst-plugins-base-libs gst-plugins-base gst-plugins-good adwaita-icon-theme squashfs-tools. The runtime is
# AppImage's type2-runtime, release 20251108 (https://github.com/AppImage/type2-runtime/releases),
# checked against its checksum below.
#
# What goes inside: the program, the libraries it and the GStreamer plugins it uses link (from the build
# machine), the GStreamer base and good plugins, the Adwaita icons, GTK's settings schemas and the
# translations. What stays the computer's own: the C library (so the AppImage needs one at least as new
# as the build machine's), the graphics drivers (libGL, libEGL, libgbm, libdrm; Vulkan's loader goes
# inside, the drivers it finds stay the computer's) and ALSA's
# library, which carry the computer's own drivers and sound configuration.
set -eu

RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

[ $# -eq 2 ] || { echo "usage: $0 <runtime-x86_64> <output folder>" >&2; exit 2; }
runtime=$(realpath "$1")
out=$(realpath "$2")
here=$(cd "$(dirname "$0")/.." && pwd)
[ "$(sha256sum "$runtime" | cut -d' ' -f1)" = "$RUNTIME_SHA256" ] || { echo "the runtime is not type2-runtime 20251108" >&2; exit 1; }
for tool in cargo msgfmt mksquashfs ldd; do
  command -v "$tool" >/dev/null || { echo "missing: $tool" >&2; exit 1; }
done
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/Cargo.toml" | head -1)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
git -C "$here" archive HEAD | tar -x -C "$work"
cd "$work"
CARGO_TARGET_DIR="$work/target" cargo build --release --locked -p koema-onda

app="$work/Onda.AppDir"
mkdir -p "$app/usr/bin" "$app/usr/lib/gstreamer-1.0" "$app/usr/libexec" "$app/usr/share/glib-2.0/schemas" \
  "$app/usr/share/icons" "$app/usr/share/applications"
install -m755 target/release/koema-onda "$app/usr/bin/"
for po in po/*.po; do
  lang=$(basename "$po" .po)
  mkdir -p "$app/usr/share/locale/$lang/LC_MESSAGES"
  msgfmt -o "$app/usr/share/locale/$lang/LC_MESSAGES/koema-onda.mo" "$po"
done

# GStreamer: every plugin of the base and good sets (they open the formats of the desktop file and
# make the elements Onda asks for by name), but the text-art video output, and the scanner that reads them
pacman -Qlq gst-plugins-base-libs gst-plugins-base gst-plugins-good gstreamer | grep '^/usr/lib/gstreamer-1.0/.*\.so$' |
  grep -v '/libgstcacasink\.so$' |
  while read -r plugin; do cp -L "$plugin" "$app/usr/lib/gstreamer-1.0/"; done
cp -L /usr/lib/gstreamer-1.0/gst-plugin-scanner "$app/usr/libexec/"

# the libraries all of these link, but the ones that must be the computer's own
kept_out='^(ld-linux.*|libc|libm|libdl|libpthread|librt|libresolv|libutil|libanl|libmvec|libnss_.*|libGL.*|libEGL|libOpenGL|libgbm|libdrm.*|libasound)\.so'
{ echo "$app/usr/bin/koema-onda"; echo "$app/usr/libexec/gst-plugin-scanner"; ls "$app"/usr/lib/gstreamer-1.0/*.so; } |
  while read -r elf; do ldd "$elf" | awk '$2 == "=>" && $3 ~ /^\// { print $3 }'; done | sort -u |
  while read -r lib; do
    basename "$lib" | grep -Eq "$kept_out" || cp -Ln "$lib" "$app/usr/lib/"
  done

# GTK's settings schemas, the icons its windows ask for, the desktop file and Onda's icon
cp /usr/share/glib-2.0/schemas/*.xml "$app/usr/share/glib-2.0/schemas/"
glib-compile-schemas "$app/usr/share/glib-2.0/schemas"
cp -a /usr/share/icons/Adwaita /usr/share/icons/hicolor "$app/usr/share/icons/"
install -Dm644 crates/koema-onda/data/org.koema.Onda.svg -t "$app/usr/share/icons/hicolor/scalable/apps"
install -Dm644 crates/koema-onda/data/org.koema.Onda-symbolic.svg -t "$app/usr/share/icons/hicolor/symbolic/apps"
install -m644 crates/koema-onda/data/org.koema.Onda.desktop "$app/usr/share/applications/"
cp crates/koema-onda/data/org.koema.Onda.desktop crates/koema-onda/data/org.koema.Onda.svg "$app/"
cp crates/koema-onda/data/org.koema.Onda.svg "$app/.DirIcon"
install -Dm644 LICENSE -t "$app/usr/share/licenses/koema-onda"

# the start: the bundled libraries, plugins, schemas, icons and translations first; the GStreamer
# registry kept per user, apart from the computer's own GStreamer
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
mkdir -p "$out"
image="$out/Onda-$version-x86_64.AppImage"
cat "$runtime" "$work/onda.squashfs" > "$image"
chmod 755 "$image"
echo "$image"
