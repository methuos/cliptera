"""Updates Cliptera's media tools for real, as on a user's computer: after
Cliptera has closed, and again when an update was cut off.

Usage: python test-tool-updates.py PROGRAM [times an update is cut off, default 2]

CLIPTERA_TOOLS_DIR names the folder of the installed tools. This changes them:
never run it with your own.
"""
import json
import os
import subprocess
import sys
import time
from pathlib import Path

WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
PROGRAM = Path(sys.argv[1]).resolve().with_suffix(EXE)
CUTS = int(sys.argv[2]) if len(sys.argv) > 2 else 2
ROOT = Path(os.environ["CLIPTERA_TOOLS_DIR"]).resolve()
ENV = ROOT / "env"
# In a folder with more than ASCII letters, Cliptera uses a copy of its own.
ANY_NAME = "-utf8" if WINDOWS and not str(ROOT).isascii() else ""
MANAGER = ROOT / f"micromamba{ANY_NAME}{EXE}"
PACKAGES = ROOT / "cache" / "pkgs"
MARK = ROOT / "unfinished-update"
DAY = 24 * 60 * 60
if ROOT in Path(sys.executable).resolve().parents:
    sys.exit("Run this with another Python: the tools' own is replaced here")


def say(text):
    print(f"== {text}", flush=True)


def numbers(version):
    """2026.12.6 and 2026.12.06 are the same."""
    return tuple(int(part) for part in version.strip().split("."))


def recorded():
    [record] = (ENV / "conda-meta").glob("yt-dlp-[0-9]*.json")
    return json.loads(record.read_text(encoding="utf-8"))["version"]


def cliptera(*arguments, environment=None):
    subprocess.run([PROGRAM, *arguments], check=True, timeout=20 * 60, env=environment)


def all_work():
    """Every tool runs, which takes all its files and libraries, and so does
    the player's library, as Cliptera loads it. What yt-dlp says it is."""
    if WINDOWS:
        folders = ["ffmpeg/bin", "env/Library/bin", "env/Scripts", "env", "mpv"]
        library = ROOT / "mpv/libmpv-2.dll"
    else:
        folders = ["env/bin"]
        library = ENV / "lib/libmpv.so.2"
    folders = [str(ROOT / folder) for folder in folders]
    environment = dict(os.environ, CLIPTERA_MPV_LIBRARY=str(library))
    environment["PATH"] = os.pathsep.join([*folders, os.environ["PATH"]])
    if not WINDOWS:
        environment["LD_LIBRARY_PATH"] = str(ENV / "lib")

    def run(*command):
        told = subprocess.run(
            command, check=True, capture_output=True, text=True, env=environment
        )
        return told.stdout

    def tool(name):
        return next(filter(Path.is_file, (Path(folder, name + EXE) for folder in folders)))

    assert run(tool("ffmpeg"), "-version") and run(tool("ffprobe"), "-version")
    cliptera("--verify-managed-library", environment=environment)
    if WINDOWS:
        # As Cliptera starts it: yt-dlp.exe can't be in just any folder.
        return run(ENV / "python.exe", ENV / "Scripts/yt-dlp-script.py", "--version")
    return run(tool("yt-dlp"), "--version")


def downloads(folder=PACKAGES):
    """The packages downloaded, and their unpacked copies."""
    for path in folder.iterdir():
        if path.is_dir() and not (path / "info").is_dir():
            yield from downloads(path)
        elif path.name != "urls.txt":
            yield path


def make_older(newest):
    """An older yt-dlp, last checked two days ago."""
    subprocess.run(
        [MANAGER, "--no-rc", "--root-prefix", ROOT / "cache", "install", "--yes", "--quiet"]
        + ["--prefix", ENV, "--override-channels", "--channel", "conda-forge", f"yt-dlp<{newest}"],
        check=True,
        timeout=15 * 60,
    )
    assert numbers(recorded()) < numbers(newest), recorded()
    (ROOT / "checked-at").write_text(str(int(time.time()) - 2 * DAY))
    (ROOT / "newest-at").unlink(missing_ok=True)


def check(newest):
    assert numbers(recorded()) >= numbers(newest), f"still {recorded()}"
    said = all_work()
    assert numbers(said) == numbers(recorded()), f"{said} is not {recorded()}"
    assert not MARK.exists(), "the update isn't finished"
    age = time.time() - int((ROOT / "newest-at").read_text())
    assert age < DAY, f"found newest {age} seconds ago"


def end(process):
    """As when the computer is switched off: at once, with all it started."""
    if WINDOWS:
        subprocess.run(["taskkill", "/F", "/T", "/PID", str(process.pid)], capture_output=True)
    else:
        process.kill()
        for link in Path("/proc").glob("[0-9]*/exe"):
            try:
                if Path(os.readlink(link)) == MANAGER:
                    os.kill(int(link.parent.name), 9)
            except OSError:
                pass  # Not ours to see, or gone.
    process.wait()


newest = recorded()
say(f"yt-dlp {newest} is installed; an older one is updated after Cliptera closes")
make_older(newest)
old = time.time() - 8 * DAY
before = list(downloads())
for path in before:
    os.utime(path, (old, old))
cliptera("--background-tool-update")
left = [path for path in downloads() if path.stat().st_mtime < old + DAY]
assert before and not left, f"old downloads are left: {left}"
say(f"{len(before)} old downloads were deleted; the tools have to work without them")
check(newest)

for cut in range(CUTS):
    after = cut * 0.4
    say(f"An update is cut off {after:.1f} seconds after it began to replace the tools")
    make_older(newest)
    process = subprocess.Popen([PROGRAM, "--background-tool-update"])
    while not MARK.exists():
        assert process.poll() is None, "it ended before it replaced anything"
        time.sleep(0.005)
    time.sleep(after)
    end(process)
    say(f"Cut off: {'not finished' if MARK.exists() else 'it was done already'}")
    cliptera("--prepare-tools")
    check(newest)

say("An update that was cut off left yt-dlp without one of its files")
make_older(newest)
MARK.write_text("replacing")
next(ENV.rglob("yt_dlp/YoutubeDL.py")).unlink()
nowhere = "http://127.0.0.1:9"
offline = dict(os.environ, HTTPS_PROXY=nowhere, HTTP_PROXY=nowhere, ALL_PROXY=nowhere)
say("Without internet, Cliptera makes do with those that load, and only tries once")
cliptera("--prepare-tools", environment=offline)
assert MARK.read_text() == "tried"
say("With internet they are installed anew")
cliptera("--prepare-tools")
check(newest)
say("The media tools update, and are repaired")
