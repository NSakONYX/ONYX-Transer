# Using ONYX Transfer

Install the desktop application using the [installation guide](installation.md), then pair the devices you want to use.

## Pair two devices

1. On each device, open **Devices → This device** and select **Export public identity**. Choose a new `.onyxidentity` filename in the native save dialog.
2. Exchange the two public files. On each device, select **Devices → Paired devices → Add device** and choose the other device's file.
3. Independently compare the imported fingerprint against the full fingerprint shown in **This device** on the other device, either in person or through a trusted channel. Enter that independently verified fingerprint and select **Pair device**. Complete this on both devices, because each side checks the other's TLS certificate.
4. To receive files, select **Start receiver** on the receiving device. On the sender, select **Discover**, then **Use for transfer** for the paired device. If a device has multiple discovered addresses, choose one in **Details** or **Transfer**. The receiver must accept each incoming request.
5. To revoke trust, open **Details → Remove trust** and confirm. Trust changes require all local engine jobs to be stopped. Let transfers finish, then use **Stop receiver**. A receiver with an active connection refuses to stop. If you also want to remove the reverse trust entry, repeat on the other device.

An `.onyxidentity` file is a versioned JSON document with `format: "onyx-identity"`, `version: 1`, `name`, a 64-digit SHA-256 `fingerprint`, `certificate_pem`, and `ca_pem`. Import accepts at most 128 KiB. The document contains public certificates only and exchanging it does not establish trust. The trust list is stored in the local profile and survives restart.

Discovery reports the last observed local network addresses during the current backend run. These UDP announcements are unverified, including when a claimed fingerprint matches a local trust entry. A missed scan does not establish that a device is offline.

## Transfer history and settings

**History** shows 50 transfers per page from the local SQLite database. Search matches file names, recorded device names and peer addresses regardless of case. Direction, status and chronological order can be combined with search. Select a filename to see the recorded timestamps, duration, error and SHA-256 checksum when available. The device name comes from the authenticated peer's trust entry at transfer time. Older records with only an address continue to show that address. Removing trust leaves the recorded history intact.

An open History page refreshes after a terminal record is committed or the WebSocket reconnects. It keeps the selected filters and page number and returns to the last available page if the result count shrinks. New matching records can move individual rows between pages as the result set changes.

Use **Settings** to edit the device name, receive directory and maximum concurrent outgoing sessions (1–16). **Browse** opens the system directory picker on Windows and Linux. You can also enter an absolute path. On save, the backend creates missing directories and checks that it can create a temporary file there. **Cancel** discards the draft. Changes to the device name or receive directory apply to a running receiver after **Restart receiver**. A receiver with an active connection refuses to stop. The outgoing session limit applies to subsequent sends. The ONYX, Dark and Light themes take effect immediately and persist locally in the desktop interface. About shows the version from the Tauri configuration.
