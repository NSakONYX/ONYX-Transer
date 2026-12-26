# Mobile app

ONYX Transfer for Android is a separate app in `mobile/`. It sends and receives files directly between a phone and paired computers in the same local network, without an account or a server. It is a **preview** and not part of a release yet.

It works with the desktop app **from version 0.10.0-beta** without any change there. It uses the existing protocol, ports and pairing.

## Structure

```text
engine/                      Rust engine of all apps, now a library and the desktop executable
mobile/core/                 What the app does, independent of the operating system
mobile/src-tauri/            Tauri 2 application: commands, state updates, access to Android
mobile/src-tauri/gen/android Android project with the Kotlin code
mobile/src/                  User interface: React and TypeScript
mobile/scripts/interop.py    Test of the core against a real desktop
```

```mermaid
flowchart LR
    UI["React user interface"] <-->|"Tauri commands and state"| APP["src-tauri"]
    APP <--> CORE["onyx-mobile-core"]
    CORE <--> ENGINE["onyx_engine: TLS, protocol, resume, discovery"]
    CORE <-->|"Platform trait"| KOTLIN["Kotlin: documents, Keystore, service, notifications"]
    ENGINE <-->|"TLS 1.3 in the local network"| PC["Desktop app"]
```

There is no Python and no local HTTP server on the phone. The page has no access to the network or to files: it can only call the commands in [`commands.rs`](../mobile/src-tauri/src/commands.rs).

- **Engine** — TLS 1.3 with mutual authentication, the transfer protocol, SHA-256, resume records, OPAQUE and multicast discovery are the same code as on the desktop. An application embeds it once per process with `host::embed` and gets events through a callback instead of standard output.
- **Core** — keeps the identity, paired devices, settings, selection, requests, transfers and history. It contains a Rust implementation of the [pairing protocol](pairing.md), which the desktop has in Python.
- **Platform** — the trait [`Platform`](../mobile/core/src/platform.rs) is all that the core needs from an operating system: protect a secret, open a document, save a file, stay alive, notify. Kotlin implements it for Android. An app for iOS would implement it in Swift.

## Security

- Every phone creates its own ECDSA P-256 identity. The private key is encrypted with an AES-256-GCM key in the **Android Keystore** and stored in the private directory of the app, which is excluded from backups and device transfers. The engine needs the decrypted key in memory while the app runs, because the Keystore cannot do the TLS handshakes of the engine.
- Only paired devices can ask to send files. The phone refuses others during the TLS handshake, whatever name or address they have. **Every transfer needs an answer on the phone.** There is no Auto-Accept.
- Files arrive in a private directory. After the engine has verified the size and the SHA-256 checksum, the app saves them where the user wants them. Until then no other app sees them. The app never replaces an existing file, and numbers the new one instead.
- The app asks for no access to the storage. It reads only documents that the user selects or shares.

## Files

Android gives an app a *content URI* and no path. The app opens it as a file descriptor and streams it. Some documents, for example from a cloud storage, cannot be read twice, which the protocol needs. The app then makes a private copy first, checks the free space for it and deletes it after the transfer.

Received files go to `Download/ONYX Transfer`, or to a folder that the user chooses in the settings. The folder has to allow renaming, since an incomplete file must not look like a complete one.

## Limits

| Topic | Behaviour |
| --- | --- |
| Folders | Not supported. A desktop that sends a folder gets the message that the other device cannot receive folders. |
| Smart Folder Update, statistics, device groups, Auto-Accept, queue, bandwidth limits | Only on the desktop. |
| Receiving | Only while the app is open, and about 10 seconds after it was left. Android stops hidden apps, and the app does not work around this. |
| Running transfers | Continue in the background with a foreground service and a visible notification. Android or the maker of the phone can still end them. The app then shows them as interrupted, and they continue from the last confirmed byte. |
| Pause | The sender can pause. Both sides can cancel. |
| Photos | Sent unchanged, which includes the location if the camera has saved one. |
| Networks | IPv4 in private networks, as on the desktop. Guest networks and some access points block connections between devices, and a VPN on the phone can do the same. |
| Android version | Android 10 or later. |

The app targets Android 16 (API 36). Android 17 lets apps with a higher target access the local network only with the permission `ACCESS_LOCAL_NETWORK`. The app has to ask for it before its target is raised.

Without announcements in the network, use **Connect by IP**. It needs TCP 7881 for the identity and the pairing of a device, and TCP 7878 for transfers. Announcements use UDP multicast `239.255.79.88:7880`.

## Build

The build needs Node.js 22.12 or newer, Rust, JDK 17 or newer, and from the Android SDK: platform 36, build tools 36, platform tools and an NDK. Set `JAVA_HOME`, `ANDROID_HOME` and `NDK_HOME`, then run:

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android i686-linux-android
cd mobile
npm ci
npm run tauri android build -- --debug --apk --target aarch64
```

The APK is in `src-tauri/gen/android/app/build/outputs/apk/`. Use `x86_64` for the emulator. `npm run tauri android dev` starts the app with live reload.

A release build is signed only if `src-tauri/gen/android/keystore.properties` exists. Never commit this file or the keystore:

```properties
storeFile=/absolute/path/to/release.jks
storePassword=…
keyAlias=…
keyPassword=…
```

`npm run tauri dev` opens the user interface in a window of the computer, with a temporary profile and with other ports than the desktop app. It cannot open the pickers of Android.

## Install a test build

1. Copy the APK to the phone and open it, or connect the phone with USB debugging and run `adb install app-universal-debug.apk`. Android asks for the permission to install unknown apps.
2. Connect the phone and the computer to the same network, and open ONYX Transfer on both.
3. On the phone, open **Devices** and press **Pair** beside the computer. If it is missing, use **Connect by IP** with the local IPv4 address of the computer. Windows shows it with `ipconfig`, Linux with `ip address`.
4. Accept the request on the computer, enter its code on the phone, and confirm on both devices.

If nothing connects, check the [firewall ports](installation.md#allow-lan-traffic) of the computer and whether the access point isolates its clients.

## Test

```sh
cargo test --locked --manifest-path engine/Cargo.toml
cargo test --locked --manifest-path mobile/Cargo.toml -p onyx-mobile-core
```

The second command also runs two complete phones against each other over loopback. [`interop.py`](../mobile/scripts/interop.py) tests the core against a real desktop, for example an exported release, in two network namespaces of Linux. It covers pairing from both sides, transfers in both directions, names that are already taken, decline, pause, cancel, killed apps, Connect by IP and missing trust.
