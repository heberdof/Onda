# The proof itself: provar.sh runs it inside the sandbox. The program is seen as a person sees it: by what it says
# to the desktop's media controls, and by the words of its window, as the screen reader gets them.
import contextlib
import glob
import os
import re
import shutil
import socket
import sqlite3
import subprocess
import sys
import threading
import time
import wave

APP = "/tmp/onda.AppImage"
SECONDS = 3
# what Onda must not have: sources of the network, or of a channel already open, and what plays streams
FAR = """fdsrc dataurisrc souphttpsrc curlhttpsrc neonhttpsrc giosrc rtspsrc sdpsrc rtpsrc udpsrc rtmpsrc rtmp2src
tcpclientsrc tcpserversrc socketsrc srtsrc srtclientsrc srtserversrc ristsrc rfbsrc webrtcbin sdpdemux hlsdemux
hlsdemux2 dashdemux dashdemux2 mssdemux mssdemux2""".split()

failed = 0
skipped = 0


def point(good, text):
    global failed
    failed += not good
    print("ok      " if good else "FAILED  ", text, flush=True)


def skip(text):
    global skipped
    skipped += 1
    print("SKIPPED ", text, "(NOT PROVED)", flush=True)


def wait(seconds, condition):
    end = time.monotonic() + seconds
    while time.monotonic() < end:
        found = condition()
        if found:
            return found
        time.sleep(0.05)
    return condition()


def start(command, log):
    return subprocess.Popen(command, stdout=open(log, "wb"), stderr=subprocess.STDOUT)


# --- the desktop: a bus with no services, the screen reader's bus, a screen in memory
with open("/tmp/bus.conf", "w") as f:
    f.write('<busconfig><type>session</type><listen>unix:path=/tmp/run/bus</listen><auth>EXTERNAL</auth>'
            '<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/>'
            '<allow own="*"/></policy></busconfig>')
start(["dbus-daemon", "--config-file=/tmp/bus.conf", "--nofork"], "/tmp/bus.log")
if not wait(10, lambda: os.path.exists("/tmp/run/bus")):
    sys.exit("cannot prove anything here: the bus did not start")
os.environ["DBUS_SESSION_BUS_ADDRESS"] = "unix:path=/tmp/run/bus"
for launcher in ["/usr/lib/at-spi-bus-launcher", "/usr/libexec/at-spi-bus-launcher"]:
    if os.path.exists(launcher):
        start([launcher, "--launch-immediately"], "/tmp/a11y.log")
        break
else:
    sys.exit("cannot prove anything here: at-spi-bus-launcher is not installed")
if shutil.which("kwin_wayland"):
    screen = "kwin_wayland --virtual --no-lockscreen --no-global-shortcuts --width 1280 --height 800 --socket prova"
else:
    screen = "weston --backend=headless --width=1280 --height=800 --socket=prova"
start(screen.split(), "/tmp/screen.log")
if not wait(20, lambda: os.path.exists("/tmp/run/prova")):
    sys.exit("cannot prove anything here: the screen did not start\n" + open("/tmp/screen.log").read())
os.environ.update(WAYLAND_DISPLAY="prova", GDK_BACKEND="wayland", GSK_RENDERER="cairo", APPIMAGE_EXTRACT_AND_RUN="1")

import gi  # noqa: E402  (after the buses are there)

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, Gio, GLib  # noqa: E402

bus = Gio.bus_get_sync(Gio.BusType.SESSION)


def names():
    reply = bus.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames",
                          None, None, 0, 2000, None)
    return [name for name in reply.unpack()[0] if name.startswith("org.mpris.MediaPlayer2.")]


def media(what):
    """What the program tells the media controls, or None."""
    try:
        reply = bus.call_sync(names()[0], "/org/mpris/MediaPlayer2", "org.freedesktop.DBus.Properties", "Get",
                              GLib.Variant("(ss)", ("org.mpris.MediaPlayer2.Player", what)), None, 0, 2000, None)
        return reply.unpack()[0]
    except (GLib.Error, IndexError):
        return None


def rows():
    """The rows of the list of songs, as the screen reader says them ("1. Song. Não toca: ...")."""
    found = []

    def look(thing):
        if thing is None:
            return
        if thing.get_role_name() == "list item" and re.match(r"\d+\. ", thing.get_name() or ""):
            found.append(thing.get_name())
        for at in range(thing.get_child_count()):
            look(thing.get_child_at_index(at))

    try:
        Atspi.get_desktop(0).clear_cache()
        look(Atspi.get_desktop(0))
    except GLib.Error:  # the window changed meanwhile
        return []
    return found


class Onda:
    """The program with one file open. The home folder is the same every time, as a person's is, so that all but
    the first start read the list of plugins that the first one wrote."""

    count = 0

    def __init__(self, path, empty=False):
        if empty:  # the Fila is kept from one start to the next: these points look at the rows of one file alone
            shutil.rmtree(os.path.expanduser("~/.local/share/onda"), ignore_errors=True)
        Onda.count += 1
        self.log = f"/tmp/onda-{Onda.count}.log"
        told = dict(os.environ, GST_DEBUG="GST_REGISTRY:5", GST_DEBUG_NO_COLOR="1",
                    GST_DEBUG_FILE=f"/tmp/registry-{Onda.count}.log")
        self.process = subprocess.Popen([APP, path], env=told, stdout=open(self.log, "wb"),
                                        stderr=subprocess.STDOUT, start_new_session=True)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        # (the runtime of the AppImage stays between this and the program)
        for signal in ["-TERM", "-KILL"]:
            subprocess.run(["kill", signal, "--", f"-{self.process.pid}"], stderr=subprocess.DEVNULL)
            if wait(5, lambda: not names()):
                break
        self.process.wait()

    def last_words(self):
        return open(self.log, errors="replace").read()[-800:]


# --- what the file says of itself
said = subprocess.run([APP, "--version"], capture_output=True, text=True).stdout
version = re.search(r"^koema-onda (\S+)$", said, re.M)
name = re.match(r"Onda-(.+)-x86_64\.AppImage$", sys.argv[1])
if version is None:
    point(False, f"the program says its version: {said!r}")
elif name is None:
    point(True, f"the program says its version, {version[1]} (the file's name has none to compare)")
else:
    point(version[1] == name[1], f"the program says version {version[1]}, the file's name {name[1]}")

subprocess.run([APP, "--appimage-extract", "usr/share/licenses/*"], cwd="/tmp", stdout=subprocess.DEVNULL)
sources = glob.glob("/tmp/squashfs-root/usr/share/licenses/koema-onda/crates/gst-plugin-gtk4*/SOURCE")
text = open(sources[0]).read().strip() if sources else ""
point("https://" in text, f"where the source of the MPL part is: {' '.join(text.split()) or 'no such file inside'}")

# (3.45.3: the oldest SQLite the crate that Onda uses asks for)
sqlite = re.search(r"^SQLite ((\d+)\.(\d+)\.(\d+))$", said, re.M)
point(sqlite is not None and tuple(map(int, sqlite.groups()[1:])) >= (3, 45, 3),
      f"the SQLite in use: {sqlite[1] if sqlite else 'the program does not say'}")
subprocess.run([APP, "--appimage-extract", "usr/bin/koema-onda"], cwd="/tmp", stdout=subprocess.DEVNULL)
asks = re.findall(r"\(NEEDED\).*\[(.+)\]", subprocess.run(
    ["readelf", "-d", "/tmp/squashfs-root/usr/bin/koema-onda"], capture_output=True, text=True).stdout)
# (GTK is always asked for: with no line for it, nothing was read)
point(any(lib.startswith("libgtk-4") for lib in asks) and not any("sqlite" in lib for lib in asks),
      f"SQLite is built into the program, which asks for {len(asks)} libraries: "
      + (", ".join(lib for lib in asks if "sqlite" in lib) or "none of them SQLite" if asks else "nothing was read"))
licence = "/tmp/squashfs-root/usr/share/licenses/sqlite/LICENSE"
text = open(licence).read().strip() if os.path.exists(licence) else ""
point(sqlite is not None and f"SQLite {sqlite[1]}," in text and "public domain" in text,
      f"the licence of SQLite: {text or 'no such file inside'}")

# --- the library: made in the first start, and the same one opened in the next. Before every other start: the program
# opens the library in each one, also with no folder of music
LIBRARY = "/tmp/home/.local/share/onda/library.db"


def library():
    """The songs in the library, in the order they came: the number and the moment each got there, and its name; None
    with no library yet."""
    try:
        with contextlib.closing(sqlite3.connect(f"file:{LIBRARY}?mode=ro", uri=True, timeout=2)) as db:
            return [(number, added, os.fsdecode(path).rsplit("/", 1)[1])
                    for number, added, path in db.execute("SELECT id, added, path FROM files ORDER BY id")]
    except sqlite3.Error:
        return None


def waveform(path):
    with wave.open(path, "wb") as f:
        f.setparams((1, 2, 8000, 0, "NONE", ""))
        f.writeframes(b"\1\0" * 8000)


os.makedirs("/tmp/home/Music")
os.makedirs("/tmp/home/.config", exist_ok=True)
with open("/tmp/home/.config/user-dirs.dirs", "w") as f:
    f.write('XDG_MUSIC_DIR="$HOME/Music"\n')
seen = []
before = os.path.exists(LIBRARY)
for song in ["one.wav", "two.wav"]:
    waveform(f"/tmp/home/Music/{song}")
    with Onda("/tmp/home/Music/one.wav") as onda:
        wait(40, lambda: song in [row[-1] for row in library() or []])
        seen.append((library(), os.path.exists(LIBRARY) and os.stat(LIBRARY).st_ino))
        words = onda.last_words()
(first, made), (second, opened) = seen
point(not before and [row[-1] for row in first or []] == ["one.wav"],
      f"the first start makes the library{', but one was there before' if before else ''}: {first}"
      + ("" if first else f"\n{words}"))
point(bool(first) and second[:-1] == first and second[-1][-1] == "two.wav" and made == opened,
      f"the next start opens the same one, and adds to it: {second}" + ("" if second else f"\n{words}"))

# --- it plays, from the first moment to the last
SONGS = [
    ("MP3", "song.mp3", ["lamemp3enc"], ""),
    ("FLAC", "song.flac", ["flacenc"], ""),
    ("Opus", "song.opus", ["opusenc"], "! oggmux"),
    ("AAC", "song.m4a", ["fdkaacenc", "avenc_aac", "faac", "voaacenc"], "! mp4mux"),
]
for kind, file, encoders, wrap in SONGS:
    has = [e for e in encoders if subprocess.run(["gst-inspect-1.0", "--exists", e]).returncode == 0]
    if not has:
        skip(f"{kind}: this computer has no encoder for it ({', '.join(encoders)})")
        continue
    path = f"/tmp/{file}"
    # 480 samples at a time, 48,000 a second
    line = (f"audiotestsrc num-buffers={SECONDS * 100} samplesperbuffer=480 volume=0.2 ! "
            f"audio/x-raw,rate=48000,channels=2 ! audioconvert ! audioresample ! {has[0]} {wrap} ! "
            f"filesink location={path}")
    made = subprocess.run(["gst-launch-1.0", "-q", *line.split()], capture_output=True, text=True)
    if made.returncode or not os.path.getsize(path):
        skip(f"{kind}: {has[0]} did not make the song: {made.stderr.strip()[-200:]}")
        continue
    with Onda(path, empty=True) as onda:
        began = wait(60, lambda: media("PlaybackStatus") == "Playing" and time.monotonic())
        reached = 0
        while began and media("PlaybackStatus") == "Playing" and time.monotonic() < began + 30:
            reached = max(reached, media("Position") or 0)
            time.sleep(0.02)
        took = time.monotonic() - began if began else 0
        ended = media("PlaybackStatus") == "Stopped"
        row = rows()
        good = (ended and reached / 1e6 > SECONDS - 0.4 and took > SECONDS - 0.6
                and len(row) == 1 and "Não toca" not in row[0])
        point(good, f"{kind} (made by {has[0]}): played up to {reached / 1e6:.2f} s of {SECONDS}, in {took:.2f} s"
              + ("" if good else f"; ended {ended}, rows {row}\n{onda.last_words()}"))

# --- it asks nothing of the network, whatever is in a file that says it is a song
asked = []
server = socket.create_server(("127.0.0.1", 0))
ADDRESS = "127.0.0.1:%d" % server.getsockname()[1]
datagrams = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
datagrams.bind(server.getsockname())


def listen():
    while True:
        client, _ = server.accept()
        client.settimeout(1)
        try:
            asked.append(client.recv(200).split(b"\r\n")[0].decode(errors="replace"))
        except OSError:
            asked.append("a connection")
        client.close()


def listen_to_datagrams():
    while True:
        asked.append(f"a datagram of {len(datagrams.recv(2000))} bytes")


threading.Thread(target=listen, daemon=True).start()
threading.Thread(target=listen_to_datagrams, daemon=True).start()
# the listener is seen to count, or its zero would say nothing
with socket.create_connection(server.getsockname()) as knock:
    knock.sendall(b"GET /knock\r\n")
socket.socket(socket.AF_INET, socket.SOCK_DGRAM).sendto(b"knock", server.getsockname())
point(bool(wait(5, lambda: len(asked) == 2)), f"the listener on {ADDRESS} counts what reaches it: {asked}")


def film(address):
    """A QuickTime film that is only the address of another."""
    def atom(kind, body):
        return (len(body) + 8).to_bytes(4, "big") + kind + body

    to = b"\0\0\0\0url " + (len(address) + 1).to_bytes(4, "big") + address.encode() + b"\0"
    return atom(b"moov", atom(b"rmra", atom(b"rmda", atom(b"rdrf", to))))


HLS = ("#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:4\n#EXT-X-MEDIA-SEQUENCE:0\n#EXTINF:4,\n"
       "http://ADDRESS/hls.ts\n#EXT-X-ENDLIST\n")
DASH = """<?xml version="1.0"?><MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static"
mediaPresentationDuration="PT4S" minBufferTime="PT1S" profiles="urn:mpeg:dash:profile:isoff-on-demand:2011"><Period>
<AdaptationSet mimeType="audio/mp4"><Representation id="1" bandwidth="1000"><BaseURL>http://ADDRESS/dash.mp4</BaseURL>
<SegmentBase indexRange="0-10"/></Representation></AdaptationSet></Period></MPD>"""
SMOOTH = """<?xml version="1.0"?><SmoothStreamingMedia MajorVersion="2" MinorVersion="0" Duration="40000000">
<StreamIndex Type="audio" Url="http://ADDRESS/{bitrate}/{start time}" QualityLevels="1" Chunks="1"><QualityLevel
Index="0" Bitrate="1000" FourCC="AACL" SamplingRate="44100" Channels="2" BitsPerSample="16" CodecPrivateData="1210"/>
<c d="40000000"/></StreamIndex></SmoothStreamingMedia>"""
SDP = "v=0\no=- 0 0 IN IP4 127.0.0.1\ns=x\nc=IN IP4 127.0.0.1\nt=0 0\nm=audio PORT RTP/AVP 0\n"
ASX = '<asx version="3.0"><entry><ref href="http://ADDRESS/asx.wma"/></entry></asx>'
HOSTILE = [
    ("a list of songs", "list.mp3", "#EXTM3U\n#EXTINF:3,Radio\nhttp://ADDRESS/a.mp3\n"),
    ("HLS", "hls.mp3", HLS),
    ("DASH", "dash.mp4", DASH),
    ("Smooth Streaming", "smooth.wma", SMOOTH),
    ("SDP", "sdp.mp3", SDP),
    ("ASX", "asx.wma", ASX),
    ("a QuickTime film", "film.mov", film("http://" + ADDRESS + "/film.mov")),
]
for kind, file, content in HOSTILE:
    if isinstance(content, str):
        content = content.replace("ADDRESS", ADDRESS).replace("PORT", ADDRESS.split(":")[1]).encode()
    with open(f"/tmp/{file}", "wb") as f:
        f.write(content)
    asked.clear()
    with Onda(f"/tmp/{file}", empty=True) as onda:
        refused = wait(40, lambda: next((row for row in rows() if "Não toca" in row), None))
        time.sleep(2)  # for a request that comes late
        point(bool(refused) and not asked,
              f"{kind} in {file}: {len(asked)} connections{' ' + str(asked[:3]) if asked else ''}; "
              + (f"the list says «{refused}»" if refused
                 else f"not told as refused, rows {rows()}\n{onda.last_words()}"))

# --- and has nothing that could ask, in any of these starts
last = {}
for log in sorted(glob.glob("/tmp/registry-*.log")):
    for line in open(log, errors="replace"):
        seen = re.search(r"(adding|removing) feature .*\((\w+)\)", line)
        if seen and seen[2] in FAR:
            last.setdefault(log, {})[seen[2]] = seen[1]
kept = sorted({name for log in last.values() for name, what in log.items() if what != "removing"})
inside = sorted({name for log in last.values() for name in log})
point(len(last) == Onda.count and not kept,
      f"what reaches the network, looked at in {len(last)} of {Onda.count} starts: "
      + (f"LEFT IN: {' '.join(kept)}" if kept else f"all taken out: {' '.join(inside) or 'none seen'}"))

print(f"{'FAILED' if failed else 'passed'}: {failed} points failed, {skipped} skipped", flush=True)
sys.exit(1 if failed else 0)
