# Installation

Check the [project download table](../README.md#download) for current verification and availability. Choose the installer for your operating system and CPU. Not every release has a package for every system.

## Verify a download

Each release includes `SHA256SUMS.txt`. The packages have no publisher signature, so compare the checksum before installing. GitHub replaces spaces in uploaded filenames with dots, for example `ONYX.Transfer_0.10.0-beta_x64-setup.exe`. `SHA256SUMS.txt` uses the names on the release page. If you build a package yourself, its name contains a space.

On Windows PowerShell, compare the output with the matching line.

```powershell
Get-FileHash .\ONYX.Transfer_0.10.0-beta_x64-setup.exe -Algorithm SHA256
```

On Linux, run the check in the download directory. On macOS, use `shasum -a 256 --ignore-missing -c SHA256SUMS.txt`.

```sh
sha256sum --ignore-missing -c SHA256SUMS.txt
```

## Install on Windows

The installer targets Windows 10 and Windows 11 x64. Run `ONYX.Transfer_0.10.0-beta_x64-setup.exe` to install for the current Windows user and add **ONYX Transfer** to the Start menu. It also adds **Send with ONYX** to the context menu of files and folders, for the same user and without administrator rights. Remove it through **Settings → Apps → Installed apps**.

The application includes its Python runtime, backend and transfer engine. It requires Microsoft Edge WebView2 Runtime. If WebView2 is missing, the installer runs the embedded Microsoft bootstrapper, which needs internet access to download the runtime. The installer is unsigned, so Windows may display a SmartScreen prompt.

The installed app uses the same profile as development, `%USERPROFILE%\.onyx-transfer` by default, and generates the device identity there on first launch. `ONYX_DATA_DIR` can select an existing profile or an isolated profile by absolute path. Close any other ONYX backend using that profile before launch. The profile and receive directory live outside the installation folder and survive application updates and standard uninstall.

## Install on Linux x86_64

The portable AppImage includes WebKitGTK and the ONYX runtime. The DEB and RPM use the distribution's GTK 3 and WebKitGTK 4.1 packages. All three include the Python backend, its interpreter and the Rust engine. They run as a regular desktop user and require glibc 2.35 or later.

Run the AppImage from a directory of your choice.

```sh
chmod +x ONYX.Transfer_0.10.0-beta_amd64.AppImage
./ONYX.Transfer_0.10.0-beta_amd64.AppImage
```

The AppImage uses the host graphics stack. On a minimal Fedora installation with Mesa, install `mesa-libEGL` and `libglvnd-gles` if `libEGL.so.1` or `libGLESv2.so.2` is missing.

If FUSE is unavailable, extract the image in an empty directory and launch its entry point. FUSE 2 packages for systems that use the shared FUSE 2 library include `libfuse2` on Ubuntu 22.04 and Debian 12, `libfuse2t64` on Ubuntu 24.04, and `fuse-libs` on Fedora. See the [AppImage FUSE guide](https://docs.appimage.org/user-guide/troubleshooting/fuse.html).

```sh
image="$(realpath ONYX.Transfer_0.10.0-beta_amd64.AppImage)"
cd "$(mktemp -d)"
"$image" --appimage-extract
./squashfs-root/AppRun
```

On Ubuntu or Debian with WebKitGTK 4.1 available, install the DEB with APT so it can resolve dependencies. On Ubuntu 22.04 the WebKitGTK packages are in Universe.

```sh
sudo apt install ./ONYX.Transfer_0.10.0-beta_amd64.deb
onyx-transfer-desktop
```

On Fedora, install the RPM with DNF.

```sh
sudo dnf install ./ONYX.Transfer-0.10.0-beta-1.x86_64.rpm
onyx-transfer-desktop
```

The DEB and RPM packages also install a Dolphin service menu for **Send with ONYX** and recommend the Ayatana AppIndicator library, `libayatana-appindicator3-1` or `libayatana-appindicator-gtk3`, which the tray icon needs. Without it the app runs without a tray icon. GNOME shows tray icons only with an extension. The AppImage does not add entries to file managers.

The installed packages also add **ONYX Transfer** to the desktop application menu. Identity, settings, history and partial transfers use the existing `~/.onyx-transfer` profile by default. The default receive directory is `~/ONYX-Received`. Set `ONYX_DATA_DIR` to an absolute path outside the installation or extracted AppImage to use a different backend profile. For an isolated desktop test, also set `HOME` and the XDG data, config and cache directories to temporary paths to isolate the WebView and the default receive directory.

## Install on macOS

The packages target **macOS 15 or later**. Use `ONYX.Transfer_0.10.0-beta_aarch64.dmg` on Apple Silicon or `ONYX.Transfer_0.10.0-beta_x64.dmg` on Intel. Open the DMG in Finder, drag **ONYX Transfer** to **Applications**, eject the image and launch the installed copy. You can also use `~/Applications` for a per-user installation. The app includes the Python runtime, backend and Rust engine.

The beta DMGs come from GitHub Actions and contain ad-hoc-signed test apps. Gatekeeper can block downloaded copies because they lack a Developer ID signature and notarization. If macOS offers an app-specific **Open Anyway** option in **System Settings → Privacy & Security**, use it only for a test build you trust. If your Mac's policy disallows that option, use a local build or a Developer ID-signed, notarized package. A stable release requires Developer ID signing and notarization. [Tauri macOS signing guide](https://v2.tauri.app/distribute/sign/macos/).

Allow **ONYX Transfer** to access the local network if macOS prompts on first use of discovery, pairing or transfers. You can change the choice under **System Settings → Privacy & Security → Local Network**. The app declares local network use for UDP discovery, TCP pairing and TCP transfers handled by its managed helpers. Ad-hoc signing can make macOS remember that choice inconsistently across builds. [Apple local network privacy guidance](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy).

The profile defaults to `~/.onyx-transfer` and the receive directory to `~/ONYX-Received`. As on the other platforms, `ONYX_DATA_DIR` can select an existing or temporary profile by absolute path outside the installation. Identity, settings, history and partial transfers remain in the profile when you replace the app.

## Allow LAN traffic

ONYX Transfer uses these ports on the private IPv4 network. Allow them on every computer that should be discovered, accept pairing requests or receive files.

| Port | Purpose |
| --- | --- |
| TCP 7878 | File transfers |
| TCP 7881 | Pairing requests |
| UDP 7880 | Automatic discovery over multicast `239.255.79.88` |
| UDP 7879 | Manual discovery refresh for older versions |

On Windows, allow **ONYX Transfer** on private networks if Windows Security asks. The prompts can name `engine.exe` and `onyx-backend.exe`, which handle transfers and pairing. Set the network profile to **Private** for the connection you use.

On Fedora with firewalld, open the ports in the active zone. These rules last until the firewall reloads or the computer restarts. Add `--permanent` and run `sudo firewall-cmd --reload` to keep them.

```sh
sudo firewall-cmd --add-port=7878/tcp --add-port=7881/tcp --add-port=7879/udp --add-port=7880/udp
```

Guest Wi-Fi and access points with client isolation block traffic between devices.

## Upgrade

Close ONYX Transfer, then install the new package over the old one. On Fedora use `sudo dnf install` and on Debian or Ubuntu `sudo apt install` with the new file. For an AppImage, replace the old file. The device identity, paired devices, settings and history stay in the profile directory. Back up `.onyx-transfer` first if you may want to return to the older version, because a newer version can update the profile database.

Inside the RPM, the version of a beta is written as `0.10.0~beta`, so that DNF treats the later `0.10.0` as an upgrade.
