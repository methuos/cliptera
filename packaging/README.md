# Linux packages

CI builds on Ubuntu 24.04. Packages require Ubuntu 24.04 or a compatible system
with glibc 2.39 or newer. Other distributions and operating systems need separate
builds and validation. Media tools are downloaded automatically into the user's private Cliptera data folder on first launch; system GUI libraries remain OS dependencies.

For a Debian package, install dependencies with:

```sh
sudo apt install ./cliptera_*_amd64.deb
cliptera
```

Cliptera updates itself from inside the app: apt installs the new `.deb`
after pkexec asks for the password (the package recommends `pkexec`).

From a source tree, `bash packaging/install-user.sh` installs a build for the
current user: the program in `~/.local/bin`, its entry in the applications menu and
**Open with**, its icon and the file type of saved projects. `bash packaging/install-user.sh --remove` takes them away.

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
starts is there. With the entry it writes `~/.local/share/mime/packages/cliptera.xml`
(`packaging/cliptera.xml`), which makes saved projects (`.cliptera`) a file type that a
double-click opens in Cliptera; the `.deb` installs both. Deleting the folder hides
the entry; to remove it as well, delete the two files.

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

# Windows installer

`packaging/windows/build-windows.sh` cross-compiles Cliptera for 64-bit
Windows with MinGW (`x86_64-pc-windows-gnu`) and packs it with NSIS into
`dist/Cliptera-<version>-windows-x64-setup.exe`, plus a `.sha256` file. GitHub
Actions builds it the same way on Ubuntu for every push. Once, to build it
here:

```sh
sudo dnf install mingw64-gcc mingw64-winpthreads-static mingw32-nsis   # Ubuntu: gcc-mingw-w64-x86-64 nsis
rustup target add x86_64-pc-windows-gnu
cargo install --locked cargo-about --features cli
```

The script stops if `cliptera.exe` needs MinGW DLLs or lacks its icon. The
installer (`packaging/windows/cliptera.nsi`):

- installs for the current user into `%LOCALAPPDATA%\Programs\Cliptera`, with
  no administrator rights
- adds a Start menu entry, an optional desktop shortcut, **Open with** for
  common video types and the file type of saved projects (`.cliptera`), which a
  double-click opens (under HKCU only), and an entry in Settings > Apps
- runs `cliptera.exe --prepare-tools` and shows its progress. If that fails
  (no internet), the installation still finishes and Cliptera retries at its
  first start.

Run with `/S /UPDATE`, as Cliptera does when it updates itself, the installer
asks nothing, waits until Cliptera has closed, keeps the desktop shortcut
choice, and with `/RESTART` starts the new version afterwards.

The uninstaller removes all of this and asks, defaulting to No, whether to
delete the downloaded media tools too. `LICENSE.txt` and
`THIRD-PARTY-LICENSES.txt` (written by `packaging/third-party-licenses.sh`)
are installed beside the program. The installer isn't code-signed yet.

## Releasing an update

`bash packaging/release.sh` prepares the version in `Cargo.toml` as a draft
release. It checks that everything is committed and pushed, that the tag is
new and that [CHANGELOG.md](../CHANGELOG.md) has a dated section for the
version. Then it waits for the "Build and tests" run of the same commit, which
must pass as a whole: the Linux build and tests, the Windows installer and its
install test on Windows, and the dependency check; and for the "Automatic media
tools" run, which installs and updates the media tools on both systems. It downloads the installer,
the `.deb` and the `.tar.gz` that run built, checks each against its build
attestation, writes a `.sha256` for each, and creates the draft release
`v<version>` with the changelog section as its notes. Nothing is built on this
machine: the Linux packages come from Ubuntu 24.04, so they start on every
system with glibc 2.39 or newer.

Cliptera passes over drafts. Once the draft's files are tried,
`bash packaging/release.sh --publish` publishes it, as the latest release, or
as a pre-release when the version has a suffix such as `-rc.1`. The `.deb`
writes such a version as `0.2.0~rc.1`, which Debian sorts before `0.2.0`.
Running Cliptera finds the release through the GitHub API and offers it. The
files must keep their names (`Cliptera-<version>-windows-x64-setup.exe`,
`cliptera_<version>_amd64.deb`, `cliptera-<version>-linux-x86_64.tar.gz`) and
GitHub's SHA-256 digests.
