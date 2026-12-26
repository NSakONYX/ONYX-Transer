# ONYX Transfer for Android

The Android app sends and receives files and folders directly between a phone and paired computers or other phones in the same local network, without an account or a server. It has been part of the releases since version 1.0.0. [Installation](installation.md#install-on-android).

It uses the same engine, protocol, ports and pairing as the desktop app. It also works with desktop version 0.10.0-beta, which knows no speed tests, no requests for files and no choice of files in a set. The app recognizes this and says what the other device lacks.

There is no app for iOS. The core is independent of the operating system, but nothing has been built or tested there.

## Pairing

**Devices → Scan QR code** opens the camera and reads the code that a computer shows under **Pair with QR code**, or another phone under **Show QR code**. The scan only finds the device. You still accept the request there, enter its one-time code and confirm on both sides. [What the code contains](pairing.md#starting-with-a-qr-code).

Android asks for access to the camera when you open the scanner for the first time, not before. The camera runs only while the scanner is visible and stops as soon as a code was read. The app stores no picture and sends none. If you refuse the access, use **Pair** beside a discovered device or **Connect by IP**.

## Structure

```text
engine/                      Rust engine of all apps, now a library and the desktop executable
mobile/core/                 What the app does, independent of the operating system
mobile/src-tauri/            Tauri 2 application: commands, state updates, access to Android
mobile/src-tauri/gen/android Android project with the Kotlin code
mobile/src/                  User interface: React and TypeScript
mobile/scripts/              Test against a real desktop, creation of the release key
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

- **Engine** — TLS 1.3 with mutual authentication, the transfer protocol, SHA-256, resume records, OPAQUE, multicast discovery, speed tests, rules for left out files and the comparison with digests are the same code as on the desktop. An application embeds it once per process with `host::embed` and gets events through a callback instead of standard output.
- **Core** — keeps the identity, paired devices and their profiles, settings, selection, requests, the queue, transfers, history and statistics. It also contains requests for files, presets, integrity checks and reports. The [pairing protocol](pairing.md) is implemented here in Rust, while the desktop has it in Python.
- **Platform** — the trait [`Platform`](../mobile/core/src/platform.rs) is all that the core needs from an operating system: protect a secret, open a document, save a file, stay alive, notify. Kotlin implements it for Android. An app for iOS would implement it in Swift.
- **Bridge** — Tauri can call Kotlin only while the app has a window. The core therefore uses its own small bridge ([`bridge.rs`](../mobile/src-tauri/src/bridge.rs), [`Bridge.kt`](../mobile/src-tauri/gen/android/app/src/main/java/app/onyxtransfer/mobile/Bridge.kt)), which also works in the background.

## Security

- Every phone creates its own ECDSA P-256 identity. The private key is encrypted with an AES-256-GCM key in the **Android Keystore** and stored in the private directory of the app, which is excluded from backups and device transfers. The engine needs the decrypted key in memory while the app runs, because the Keystore cannot do the TLS handshakes of the engine.
- Only paired devices can ask to send files. The phone refuses others during the TLS handshake, whatever name or address they have. Every transfer needs an answer on the phone, unless the user has turned on [Auto-Accept](#devices-groups-and-auto-accept) for that device.
- Files arrive in a private directory. After the engine has verified the size and the SHA-256 checksum, the app saves them where the user wants them. Until then no other app sees them. The app never replaces an existing file, and numbers the new one instead.
- The app asks for no access to the storage. It reads only documents that the user selects or shares.
- The camera is used only to scan a QR code, and only after the user has opened the scanner.

## ONYX Link

**ONYX Link** in the details of a paired device shows the phone, the other device and the connection between them. **Check** verifies the identities and measures the response time, and **Run connection test** also measures the speed in both directions. The other device has to allow a speed test. The [usage guide](usage.md#check-a-connection-with-onyx-link) explains the results, and the [architecture notes](architecture.md#onyx-link) the protocol and its limits.

- The other way round, the phone asks before another device can test it. **Speed tests** in the details of a device changes this to always or never. A device whose pairing is not confirmed is always refused.
- Android tells the type of the network, the Wi-Fi band and the nominal speed of the Wi-Fi link. This needs no access to the location, so the app does not know the name of the network.
- The test of the phone writes 64 MiB of temporary data to the private storage of the app and deletes it. It does not measure a memory card or another save folder.
- A report is saved to the save location and can then be shared. Without **Include names and addresses** it does not contain names, addresses, identities and paths.

## Requests for files

**Request files** in the details of a device asks the person there for files. If another device asks the phone, a notification shows it, also while the app runs in the background. **Choose files** opens the usual selection with this device as the only recipient. The other device never sees what is on the phone, and nothing is sent before you press **Send**. The files arrive as an ordinary transfer that has to be accepted.

A request is valid for 24 hours and survives a restart of the app. The phone only receives one while it is reachable, see [below](#receiving-in-the-background).

## Files and folders

Android gives an app a *content URI* and no path. The app opens it as a file descriptor and streams it. Some documents, for example from a cloud storage, cannot be read twice, which the protocol needs. The app then makes a private copy first, checks the free space for it and deletes it after the transfer.

A **folder to send** is chosen in the picker of Android, which gives access to this folder only. The app lists it, shows the name, the size, the number of files and everything that it has to skip, and sends it with the folder protocol of the desktop (`ONB6`). Hidden files and empty folders are included. The app never changes the source. Android does not let any app select the whole storage or the `Download` folder itself, only folders inside it.

**Leave out files** excludes parts of the selected folders by rules, for example `node_modules` or `*.log`. The rules are those of the [desktop](usage.md#leave-out-files). They apply while the app lists the folder, before anything is sent, and stay the same when the transfer is resumed or sent again.

You can select several devices or a [group](#devices-groups-and-auto-accept) for one transfer, up to 32 devices. Each of them gets a transfer of its own, which waits in the queue, is approved there and has its own result. One card shows them together: the progress of all, and at the end how many devices got everything. It opens to a list with every device, where you can cancel or repeat a single one. **Cancel all** and **Send again** apply to all devices that have not got everything.

A **preset** remembers a selection with its devices, mode and rules. It only fills in the form. Android can end the access to single files, and the app then says which ones it cannot read any more. Saving under an existing name replaces the preset.

**Received files** go to `Download/ONYX Transfer`, to a folder that the user chooses in the settings, or to a folder that belongs to one device. **Subfolders** can sort them by day, month, device, file type or a combination, for all devices or for one. The question before a transfer shows the real folder. The app never replaces anything: a taken name gets a number. For single files, a chosen folder has to allow renaming, since an incomplete file must not look like a complete one.

If the sender supports it, you can accept **only some files** of a set. The others are not transferred, and the sender is told so.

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

### Smart Folder Update

**Only send changes** compares the folder with an earlier version on the other device, which the person there chooses. It works between phones and computers in both directions and uses the [same protocol](architecture.md#smart-folder-update) (`ONB8`) as between two computers. The [usage guide](usage.md#smart-folder-update) explains the steps.

### Receiving a Smart Folder Update

If a device offers a new version of a folder, the phone lists the versions that it has received from this device under this name and that still exist. You choose one of them, pick **another folder** with the picker of Android, or receive everything again.

- **The earlier version is only read.** The new one is always a complete folder of its own with a free name. Nothing is ever replaced, merged or deleted. The app therefore checks that there is space for the whole folder, also if only a little is transferred.
- Files count as the same if their path, size and SHA-256 checksum are equal. Names, dates and what Android tells about a document are not trusted. Renamed and moved files are transferred again.
- The folder is assembled in the private directory of the app and compared with all checksums there. Only then it is copied to its destination, as described above, with the same guarantees for each kind of destination.
- A document of the earlier version that cannot be opened, or comes from an online storage as a stream, is transferred like a changed one.
- Pausing, a lost connection or the end of the app do not lose what was copied or transferred. After a continuation, all of it is verified again. Cancelling deletes the unfinished folder.
- Access to a folder that you have picked only for the comparison ends with the transfer.

During the transfer, the card shows how much is copied on the phone and how much crosses the network. The details show the size of the whole folder, the transferred data, the number of unchanged, changed and new files, what was saved, and the final check.

## Devices, groups and Auto-Accept

A paired device can have a name on this phone, be a favourite, and have its own save folder. **Groups** collect several devices under a name, so that they can be chosen as recipients at once. All of this stays on the phone and belongs to the cryptographic identity of the device, not to its name or address. A group gives no rights and is never sent to other devices. Deleting a group keeps its devices paired. Removing a device takes it out of all groups and ends its queued and paused transfers.

**Auto-Accept** follows the rules of the desktop. It is off by default and possible only for paired devices. Removing or pairing a device again turns it off. If **Receive files** is off, nothing is accepted at all. The phone still asks if

- the save folder is not available,
- a name exists already,
- the size limit is exceeded, also together with other transfers that have been accepted automatically (1 GiB by default),
- the space is not sufficient for all accepted transfers together,
- the transfer is a Smart Folder Update, or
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

The history can be searched, filtered and sorted. It keeps the last 500 transfers. Removing an entry never deletes a file. The details show the stages of a transfer with their times, the speeds and the network data. **Send again** checks whether the app still has access to the source and otherwise asks for the file. Files are opened and shared through content URIs that other apps can only read.

Statistics are calculated on the phone and sent nowhere. A transfer counts once, after its end, however often it was paused or repeated. Transfers of older versions have no measured speed, and the app says so instead of guessing.

**Verify integrity** compares received files and folders with the SHA-256 checksums from their transfer and changes nothing. A set or a folder of which something is left counts as **Modified** if files are missing, and the result names them. Additional files are counted only in a folder that you have chosen yourself, because Android hides what other apps have added to `Download`. For folders from test versions before 0.3.0 there are no checksums, and the app says that it cannot verify them.

## Limits

| Topic | Behaviour |
| --- | --- |
| Storage | An update needs the space of the whole folder, and for a moment twice in the save location and in the app. Android limits what an app can promise about [publishing a folder](#files-and-folders). |
| Cloud folders | A provider that streams its files cannot serve as an earlier version. The files are then transferred. |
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

The version comes from `tauri.conf.json`, and Android gets the number *major × 1,000,000 + minor × 1,000 + patch*, for example 1000000 for 1.0.0. It has to grow with every build that is given away.

### Sign a release

**Android updates an app only if the signature stays the same.** All public versions therefore need the same key, for as long as the app exists. If the key is lost, nobody can publish an update any more. If somebody else gets it, they can sign apps that Android takes for ONYX Transfer.

The owner of the project creates the key once, in a private directory **outside the repository**:

```sh
bash mobile/scripts/create-release-key.sh /path/to/a/private/directory
```

The script creates a 4096-bit RSA key in a PKCS #12 store with a random password, and a file `keystore.properties` that the build reads. It never shows the password, and it never replaces an existing key. **Back up both files right away**, for example on an encrypted medium that is not connected to the computer, or in a password manager.

Then name the file for the build:

```sh
export ONYX_ANDROID_SIGNING=/path/to/a/private/directory/keystore.properties
npm run tauri android build -- --apk --split-per-abi --target aarch64
```

Without the variable, the build uses `src-tauri/gen/android/keystore.properties` if that exists, and otherwise creates an unsigned APK. Git ignores keystores and `keystore.properties` everywhere in the repository. Do not copy the key to a CI service without need. If you do, use the encrypted secrets of the service and never print them.

Compare the certificate of every release with the one before:

```sh
"$ANDROID_HOME/build-tools/36.0.0/apksigner" verify --print-certs app-arm64-release.apk
```

Test builds before 1.0.0 were signed with a debug key. Version 1.0.0 cannot be installed over them, see the [installation guide](installation.md#install-on-android).

`npm run tauri dev` opens the user interface in a window of the computer, with a temporary profile and with other ports than the desktop app. It cannot open the pickers of Android.

Connect a phone with USB debugging and run `adb install -r` with the APK to install your own build. Installing over an older build with the same signature keeps settings, history and paired devices.

## Test

```sh
cargo test --locked --manifest-path engine/Cargo.toml
cargo test --locked --manifest-path mobile/Cargo.toml -p onyx-mobile-core
```

The second command also runs two complete phones against each other over loopback. [`interop.py`](../mobile/scripts/interop.py) tests the core against a real desktop, for example an exported release, in two network namespaces of Linux. Against a current desktop it covers speed tests with consent, refusal and cancellation, requests for files in both directions, the choice of files, subfolders, left out files and integrity checks. `--features` limits it to these. Against version 0.10.0-beta it checks that the older desktop is recognized and gets nothing that it does not know. In both cases it covers pairing from both sides, files, folders and Smart Folder Updates in both directions, a killed app in the middle of an update, Auto-Accept, names that are already taken, limits, decline, pause, cancel, killed apps, the queue, Connect by IP and missing trust.
