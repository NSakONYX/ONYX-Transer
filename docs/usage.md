# Using ONYX Transfer

Install the desktop application using the [installation guide](installation.md), then pair the devices you want to use.

## Pair two devices

1. In **Devices**, find the other computer under **Discovered devices** and select **Pair device**.
2. On the other computer, accept the pairing request. Read the eight-digit code and enter it on the first computer within two minutes. Use a private channel or read the code directly from the other screen.
3. After verification, select **Confirm** on the first computer and then **Confirm** on the other computer. Both devices save trust in their profiles.
4. Choose **Use for transfer** or select the device in **Transfer**. It is available while the other app is open and allows incoming transfers. The recipient must accept each incoming transfer in the dialog that opens on any tab. If a device has multiple discovered addresses, choose one in **Details** or **Transfer**.

The pairing panel appears on every tab. **Allow incoming LAN pairing requests** in **Settings** controls the pairing listener. The file receiver and incoming pairing have separate settings.

## Send files and folders

In **Transfer**, drop files and folders on the window or use **Select files** and **Select folders**. Both can be combined in one selection. Selected files share one session with up to 256 files. Every folder is sent in a session of its own, which counts towards the outgoing session limit in **Settings**. Sessions above the limit wait in the [queue](#queue-transfers).

File names can contain spaces, brackets and Unicode characters and can start with a dot. As in folders, a name must be valid on Windows, Linux and macOS. The app never renames a file. If a name is not allowed, the list explains why. Two files with the same name cannot share a session. Older versions of ONYX Transfer accept fewer names. If the other device cannot receive one of the selected names, the transfer stops before anything is sent.

A folder is scanned when you add it and again when you send it. The list shows its size, the number of files and the links and special files that will be skipped, because links are never followed. A folder cannot be sent if it contains a name that Windows, Linux and macOS cannot all store, or an entry that cannot be read. The list names the first such entry. Empty folders and modification times of files are kept. File permissions and other attributes are not. A folder can hold up to 100,000 entries and 1 TiB in at most 64 levels.

The recipient accepts a folder once. If its name is already taken in the receive directory, the folder is saved with a number after the name. Nothing is ever merged or replaced. Both devices need a version of ONYX Transfer that supports folders.

An interrupted transfer stays under **Partial transfers** for seven days. The sender can resume it, also after both apps have been restarted, and the recipient must accept it again. Saved data is checked before the transfer continues. A folder can be resumed only while its contents are unchanged. **Discard** deletes the saved data.

## Pause and resume

**Pause** stops an active transfer that this device sends and keeps everything that has already arrived. The status changes to **Paused** on this device and to **Paused by sender** on the other one. **Resume** continues the transfer. The recipient must accept it again, and the saved data is checked first, as after an interruption. A paused transfer also survives closing the app on both devices, for up to seven days. Only the sender can pause and resume. The recipient can cancel an active transfer or discard a paused one.

If several files share a session, **Pause** stops the current file and keeps the list of files that have not been sent. **Resume** first continues the paused file and then sends the others in a new session, which needs its own approval.

The statuses have different meanings:

- **Paused**: the sender stopped the transfer on purpose. It continues only when you select **Resume**.
- **Interrupted**: the connection was lost or an app was closed. The saved data stays under **Partial transfers**.
- **Cancelled**: the transfer was given up with **Cancel** or **Discard**, and its saved data was deleted.

## Queue transfers

When all outgoing sessions are in use, new and resumed transfers are listed as **Queued** with their position. The next one starts as soon as a session is free. **Remove** takes a transfer out of the queue. The queue is saved in the profile, so it continues after a restart. Closing the app does not wait for it.

A queued transfer also waits while its device is offline, does not allow incoming transfers or is busy with other transfers. Meanwhile, transfers to other devices can go ahead. This needs **Automatic LAN discovery**. Without it, a queued transfer uses the last known address and fails if the device cannot be reached there. If a device is visible but refuses three connections in a row, the transfer fails and shows the reason.

A transfer that has reached the other device is never sent again automatically, whatever its result. Removing trust in a device also removes its queued transfers.

## Receive files

The app receives files from paired devices while it is open. **Transfer** and **Devices** show the current status under **Incoming transfers**. Unpaired devices are refused before a request appears, and nothing is saved without your approval. A request expires after 60 seconds.

Several files that are sent together arrive as one request. It lists their names and sizes and the total size. **Accept all** and **Decline all** apply to the whole set. If the sender uses an older version, every file has its own request.

A request shows where the transfer will be saved. The default is the folder from **Settings**. **Change folder** selects another one for this transfer only and restarts the 60 seconds. A resumed transfer keeps its folder. Existing files are never replaced. If a file with the same name is already there, the request names it and you can accept the transfer only after you choose another folder.

After a file or folder has been received, **Open location** shows it in the file manager. The button is also in **History**. It never opens the file itself. If the file was moved or deleted, its folder opens instead and a note says so. Transfers from before this feature have no recorded location.

While the window is minimized or in the background, a system notification announces each transfer or pairing request. It does not name the file or the device. Click it to open the request, then answer it in the app. Turn off **Notify me about incoming requests** in **Settings** to stop these notifications. A note under the setting tells you if your system blocks them.

Turn off **Allow incoming transfers** in **Settings** to stop receiving. New connections are refused at once and transfers in progress can finish. The setting is saved in the profile.

If the receiver stops unexpectedly, the app restarts it up to three times. If it still cannot run, for example because another application uses TCP 7878, a notice on every tab shows the reason with a **Try again** button.

To revoke local trust, let transfers finish. Open the paired device's **Details**, choose **Remove trust** and confirm. The receiver restarts briefly to apply the change. To remove trust in both directions, repeat on the other device.

### Pair manually with identity files

1. On each device, open **Devices → This device** and select **Export public identity**. Choose a new `.onyxidentity` filename in the native save dialog.
2. Exchange the two public files. On each device, select **Devices → Paired devices → Import public identity** and choose the other device's file.
3. Independently compare the imported fingerprint against the full fingerprint shown in **This device** on the other device, either in person or through a trusted channel. Enter that independently verified fingerprint and select **Pair device**. Complete this on both devices, because each side checks the other's TLS certificate.

An `.onyxidentity` file is a versioned JSON document with `format: "onyx-identity"`, `version: 1`, `name`, a 64-digit SHA-256 `fingerprint`, `certificate_pem`, and `ca_pem`. Import accepts at most 128 KiB. The document contains public certificates only and exchanging it does not establish trust. The trust list is stored in the local profile and survives restart.

Automatic LAN discovery starts with the app and runs even while incoming transfers are turned off. **Online** indicates a recent announcement or current authenticated transfer activity. Announcements expire after about 16 seconds. Paired devices stay in the saved list when offline. UDP names, addresses, fingerprints and availability flags are unverified. Pairing verifies the selected identity and the transfer connection checks the saved certificate.

Turn off **Automatic LAN discovery** in **Settings** to stop background discovery and announcements. **Refresh devices** remains available. Discovery uses IPv4 on the local network and requires multicast for automatic updates. Older ONYX receivers can still be found with a manual refresh while they are listening.

## Transfer history and settings

**History** shows 50 transfers per page from the local SQLite database. Search matches file names, recorded device names and peer addresses regardless of case. Direction, status and chronological order can be combined with search. Select a filename to see the recorded timestamps, duration, error and SHA-256 checksum when available. The device name comes from the authenticated peer's trust entry at transfer time. Older records with only an address continue to show that address. Removing trust leaves the recorded history intact.

An open History page refreshes after a terminal record is committed or the WebSocket reconnects. It keeps the selected filters and page number and returns to the last available page if the result count shrinks. New matching records can move individual rows between pages as the result set changes.

Use **Settings** to edit the device name, receive directory, maximum concurrent outgoing sessions (1–16) and bandwidth limits. **Browse** opens the system directory picker on Windows and Linux. You can also enter an absolute path. On save, the backend creates missing directories and checks that it can create a temporary file there. **Cancel** discards the draft. Changes to the device name or receive directory apply at once. Transfers in progress keep their original folder. A higher outgoing session limit starts queued transfers at once, and a lower one does not stop active transfers. The ONYX, Dark and Light themes take effect immediately and persist locally in the desktop interface. About shows the version from the Tauri configuration.

**Send limit** and **Receive limit** restrict the bandwidth in whole MiB/s from 1 to 10,000. All transfers in one direction share its limit. An empty field means **Unlimited**, which is the default. A change also applies to active transfers, and the estimated time adapts to the new speed.
