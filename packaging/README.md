# Linux packages

CI builds on Ubuntu 24.04. Packages require Ubuntu 24.04 or a compatible system
with glibc 2.39 or newer. Other distributions and operating systems need separate
builds and validation. Media tools are downloaded automatically into the user's private Cliptera data folder on first launch; system GUI libraries remain OS dependencies.

For a Debian package, install dependencies with:

```sh
sudo apt install ./cliptera_0.1.0_amd64.deb
cliptera
```

Cliptera updates itself from inside the app: apt installs the new `.deb`
after pkexec asks for the password (the package recommends `pkexec`).

From a source tree, `bash packaging/install-user.sh` installs a build for the
current user: the program in `~/.local/bin`, its entry in the applications menu and
**Open with**, and its icon. `bash packaging/install-user.sh --remove` takes them away.

For the archive, unpack it into a folder of its own and start `bin/cliptera`:

```sh
mkdir -p ~/Applications/cliptera
tar -xzf cliptera-*-linux-x86_64.tar.gz -C ~/Applications/cliptera --strip-components=1
~/Applications/cliptera/bin/cliptera
```

It needs fontconfig, FreeType, libxkbcommon (with its X11 part) and the Wayland
client library, which desktop systems have already (Debian and Ubuntu:
libfontconfig1, libfreetype6, libxkbcommon0, libxkbcommon-x11-0,
libwayland-client0; Fedora: fontconfig, freetype, libxkbcommon,
libxkbcommon-x11, libwayland-client). An XDG desktop portal or zenity provides
native file dialogs.

On its first start, Cliptera adds itself to the applications menu and
**Open with**: it writes `~/.local/share/applications/cliptera.desktop`, which
starts this folder's program and uses its icon. The dock and the window
switcher then show Cliptera's name and icon. The entry moves along when the
folder moves; an entry written by hand is kept as long as the program it
starts is there. Deleting the folder hides the entry; to remove it as well,
delete that file.

Cliptera updates the folder it was unpacked to by itself, when the user may
write to it. The `.cliptera-archive` file in it marks the folder as unpacked
from the archive: without it, an update opens the download page instead and
no menu entry is made.

To build packages locally, from the repository root:

```sh
cargo build --release --locked
bash packaging/build-linux.sh target/release/cliptera dist
```

The script always produces a `.tar.gz`; with `dpkg-deb` on x86_64 or aarch64 it
also produces a `.deb`. Package installation and live-platform behavior still
need a manual check on a clean desktop before a public release.

See [automatic media tools](../docs/automatic-tools.md) for sources, updates and offline behavior.

# Windows installer (beta)

`packaging/windows/build-windows.sh` cross-compiles Cliptera for 64-bit
Windows with MinGW (`x86_64-pc-windows-gnu`) and packs it with NSIS into
`dist/Cliptera-<version>-windows-x64-setup.exe`, plus a `.sha256` file. Once:

```sh
sudo dnf install mingw64-gcc mingw64-winpthreads-static mingw32-nsis
rustup target add x86_64-pc-windows-gnu
```

The script stops if `cliptera.exe` needs MinGW DLLs or lacks its icon. The
installer (`packaging/windows/cliptera.nsi`):

- installs for the current user into `%LOCALAPPDATA%\Programs\Cliptera`, with
  no administrator rights
- adds a Start menu entry, an optional desktop shortcut, **Open with** for
  common video types (under HKCU only) and an entry in Settings > Apps
- runs `cliptera.exe --prepare-tools` and shows its progress. If that fails
  (no internet), the installation still finishes and Cliptera retries at its
  first start.

Run with `/S /UPDATE`, as Cliptera does when it updates itself, the installer
asks nothing, waits until Cliptera has closed, keeps the desktop shortcut
choice, and with `/RESTART` starts the new version afterwards.

The uninstaller removes all of this and asks, defaulting to No, whether to
delete the downloaded media tools too. `packaging/windows/BETA-NOTES.txt` is
installed beside the program for testers. The installer isn't code-signed yet.

## Releasing an update

`bash packaging/release.sh [notes.md]` publishes the version in `Cargo.toml`:
it checks that everything is committed and pushed and that the tag is new,
builds the installer, waits for the "Linux build and tests" run of the same
commit and downloads its packages, and creates the GitHub release
`v<version>` (a pre-release when the version has a `-beta`-style suffix) with
the installer, the `.deb` and the `.tar.gz` attached, each with a `.sha256`.
The Linux packages come from that CI run on Ubuntu 24.04 rather than from this
machine, so they start on every system with glibc 2.39 or newer. The `.deb`
writes a beta as `0.1.0~beta.1`, which Debian sorts before `0.1.0`. Running Cliptera finds the release through the
GitHub API and offers it. The files must keep their names
(`Cliptera-<version>-windows-x64-setup.exe`, `cliptera_<version>_amd64.deb`,
`cliptera-<version>-linux-x86_64.tar.gz`) and GitHub's SHA-256 digests.
