# Mobile app

ONYX Transfer for Android is a separate app in `mobile/`. It sends and receives files and folders directly between a phone and paired computers in the same local network, without an account or a server. It is a **preview** and not part of a release yet.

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
- **Core** — keeps the identity, paired devices and their profiles, settings, selection, requests, the queue, transfers, history and statistics. It contains a Rust implementation of the [pairing protocol](pairing.md), which the desktop has in Python.
- **Platform** — the trait [`Platform`](../mobile/core/src/platform.rs) is all that the core needs from an operating system: protect a secret, open a document, save a file, stay alive, notify. Kotlin implements it for Android. An app for iOS would implement it in Swift.
- **Bridge** — Tauri can call Kotlin only while the app has a window. The core therefore uses its own small bridge ([`bridge.rs`](../mobile/src-tauri/src/bridge.rs), [`Bridge.kt`](../mobile/src-tauri/gen/android/app/src/main/java/app/onyxtransfer/mobile/Bridge.kt)), which also works in the background.

## Security

- Every phone creates its own ECDSA P-256 identity. The private key is encrypted with an AES-256-GCM key in the **Android Keystore** and stored in the private directory of the app, which is excluded from backups and device transfers. The engine needs the decrypted key in memory while the app runs, because the Keystore cannot do the TLS handshakes of the engine.
- Only paired devices can ask to send files. The phone refuses others during the TLS handshake, whatever name or address they have. Every transfer needs an answer on the phone, unless the user has turned on [Auto-Accept](#devices-and-auto-accept) for that device.
- Files arrive in a private directory. After the engine has verified the size and the SHA-256 checksum, the app saves them where the user wants them. Until then no other app sees them. The app never replaces an existing file, and numbers the new one instead.
- The app asks for no access to the storage. It reads only documents that the user selects or shares.

## Files and folders

Android gives an app a *content URI* and no path. The app opens it as a file descriptor and streams it. Some documents, for example from a cloud storage, cannot be read twice, which the protocol needs. The app then makes a private copy first, checks the free space for it and deletes it after the transfer.

A **folder to send** is chosen in the picker of Android, which gives access to this folder only. The app lists it, shows the name, the size, the number of files and everything that it has to skip, and sends it with the folder protocol of the desktop (`ONB6`). Hidden files and empty folders are included. The app never changes the source. Android does not let any app select the whole storage or the `Download` folder itself, only folders inside it.

**Received files** go to `Download/ONYX Transfer`, to a folder that the user chooses in the settings, or to a folder that belongs to one device. The app never replaces anything: a taken name gets a number. For single files, a chosen folder has to allow renaming, since an incomplete file must not look like a complete one.

A **received folder** needs one answer for all of it:

1. It arrives in the private directory. The engine verifies every file, and an interrupted folder continues there.
2. The app copies it to its destination and compares the SHA-256 checksum of every file again. This needs the size of the folder twice for a moment, which is checked before the transfer is accepted.
3. The private copy is deleted only after the copy is complete and on the disk. If saving fails, the folder is shown as *Received, but not saved*, and **Save again** repeats only this step.

How the finished folder appears depends on the destination, and the app does not promise more than Android does:

| Destination | Publishing |
| --- | --- |
| `Download/ONYX Transfer`, Android 11 or later | The copy has a temporary name that starts with `.onyx-`, and is renamed in one step. |
| A chosen folder that can rename folders | The same, but Android does not guarantee that the provider renames in one step. |
| A chosen folder that cannot rename folders | The copy grows under its final name. It is visible before it is complete, and the app removes it after an error. |
| `Download/ONYX Transfer`, Android 10 | Not possible. The app explains that another save folder has to be chosen. |

**Send only what has changed** (Smart Folder Update, `ONB8`) works from the phone to a computer that has an earlier version of the folder. The phone does not receive such an update as one, because it cannot reliably read and replace a folder of the user. It asks for the whole folder instead.

## Devices and Auto-Accept

A paired device can have a name on this phone, be a favourite, and have its own save folder. All of this stays on the phone and belongs to the cryptographic identity of the device, not to its name or address.

**Auto-Accept** follows the rules of the desktop. It is off by default and possible only for paired devices. Removing or pairing a device again turns it off. If **Receive files** is off, nothing is accepted at all. The phone still asks if

- the save folder is not available,
- a name exists already,
- the size limit is exceeded, also together with other transfers that have been accepted automatically (1 GiB by default),
- the space is not sufficient for all accepted transfers together, or
- the transfer continues an earlier one.

The app never opens received files by itself.

## Receiving in the background

**Keep receiver available** in the settings is off by default. While it is on, a foreground service of the type `connectedDevice` keeps the app running, also after it was removed from the recent apps. Its notification shows whether other devices can really reach the phone, and **Stop** ends it. A request opens the matching question when it is pressed.

- The receiver holds no wake lock and no Wi-Fi lock while it waits. Both exist only during a transfer.
- It does not start after a restart of the phone. Android starts it again only when the user opens the app.
- Without this setting, other devices reach the phone while the app is open and for about 10 seconds after.

Android does not guarantee that a receiver is always available, and the app does not work around that:

- While the phone sleeps with its screen off, it can stop answering for a while. A computer then shows it as unavailable, or a connection takes longer.
- Android and the makers of phones can end apps to save energy. Samsung phones, for example, have lists of sleeping apps in the battery settings, and ONYX Transfer must not be on them. The settings of the app lead to the list of Android for apps without battery optimization.
- After the process was ended, nothing pretends to be available: the notification and the announcements in the network end with it.

## Queue and speed

At most two transfers send at the same time. If the phone saves power or becomes hot, it is one, and none if it is critically hot. Further transfers wait, start by themselves, can be cancelled, and survive a restart of the app. A transfer whose connection was lost is tried three times.

Sending and receiving can have a limit. Both are unlimited by default.

## History and statistics

The history can be searched, filtered and sorted. It keeps the last 500 transfers. Removing an entry never deletes a file. **Send again** checks whether the app still has access to the source and otherwise asks for the file. Files are opened and shared through content URIs that other apps can only read.

Statistics are calculated on the phone and sent nowhere. A transfer counts once, after its end, however often it was paused or repeated. Transfers of older versions have no measured speed, and the app says so instead of guessing.

## Limits

| Topic | Behaviour |
| --- | --- |
| Multi-device transfer, device groups | Only on the desktop. On the phone, send to one device after another; the queue does the waiting. |
| Smart Folder Update | The phone sends updates and receives whole folders. |
| Running transfers | Continue in the background with a visible notification, which can pause or cancel them. Android or the maker of the phone can still end them. The app then shows them as interrupted, and they continue from the last confirmed byte. |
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

A release build is signed only if `src-tauri/gen/android/keystore.properties` exists. Git ignores this file and all keystores. Never commit them:

```properties
storeFile=/absolute/path/to/release.jks
storePassword=…
keyAlias=…
keyPassword=…
```

The test builds are signed with a debug key. **Android updates an app only if the signature stays the same**, so the first release with a final key cannot be installed over a test build: the test build has to be removed first, together with its history and pairings. Before the first release, the owner of the project creates the key once, outside the repository, and keeps a copy of it in a safe place:

```sh
keytool -genkeypair -keystore release.jks -alias onyx -keyalg RSA -keysize 4096 -validity 10000
```

Nothing else changes: the build takes the key from `keystore.properties`. The version comes from `tauri.conf.json`, and Android gets the number *major × 1,000,000 + minor × 1,000 + patch*, so it has to grow with every build that is given away.

`npm run tauri dev` opens the user interface in a window of the computer, with a temporary profile and with other ports than the desktop app. It cannot open the pickers of Android.

## Install a test build

1. Copy the APK to the phone and open it, or connect the phone with USB debugging and run `adb install -r` with the APK. Android asks for the permission to install unknown apps. Installing over an older test build with the same signature keeps settings, history and paired devices.
2. Connect the phone and the computer to the same network, and open ONYX Transfer on both.
3. On the phone, open **Devices** and press **Pair** beside the computer. If it is missing, use **Connect by IP** with the local IPv4 address of the computer. Windows shows it with `ipconfig`, Linux with `ip address`.
4. Accept the request on the computer, enter its code on the phone, and confirm on both devices.

If nothing connects, check the [firewall ports](installation.md#allow-lan-traffic) of the computer and whether the access point isolates its clients.

## Test

```sh
cargo test --locked --manifest-path engine/Cargo.toml
cargo test --locked --manifest-path mobile/Cargo.toml -p onyx-mobile-core
```

The second command also runs two complete phones against each other over loopback. [`interop.py`](../mobile/scripts/interop.py) tests the core against a real desktop, for example an exported release, in two network namespaces of Linux. It covers pairing from both sides, files and folders in both directions, Smart Folder Update, Auto-Accept, names that are already taken, limits, decline, pause, cancel, killed apps, the queue, Connect by IP and missing trust.
