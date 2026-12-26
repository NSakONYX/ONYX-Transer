# Using ONYX Transfer

Install ONYX Transfer using the [installation guide](installation.md), then pair the devices you want to use. This guide describes the desktop app. The Android app works the same way, and its [own page](mobile.md) explains what is different on a phone.

## Pair two devices

1. In **Devices**, find the other computer under **Discovered devices** and select **Pair device**.
2. On the other computer, accept the pairing request. Read the eight-digit code and enter it on the first computer within two minutes. Use a private channel or read the code directly from the other screen.
3. After verification, select **Confirm** on the first computer and then **Confirm** on the other computer. Both devices save trust in their profiles.
4. Choose **Send** next to the device or select it in **Transfer**. It is available while the other app is open and allows incoming transfers. The recipient must accept each incoming transfer in the dialog that opens on any tab, unless the recipient has set up [Auto-Accept](#accept-transfers-automatically) for your device.

The pairing panel appears on every tab. **Allow incoming LAN pairing requests** in **Settings** controls the pairing listener. The file receiver and incoming pairing have separate settings.

### Pair a phone with a QR code

1. On the computer, open **Devices** and select **Pair with QR code**.
2. On the phone, open **Devices**, choose **Scan QR code** and point the camera at the screen. Android asks for access to the camera the first time.
3. Accept the request on the computer, enter its eight-digit code on the phone, and confirm on both devices.

The QR code only tells the phone where the computer is and which identity to expect. Scanning alone pairs nothing. The code contains no secret and does not expire, but **Allow incoming LAN pairing requests** has to be on in the settings of the computer, and both devices have to be in the same network. To pair two phones, choose **Show QR code** on one of them.

If the phone does not reach the computer, check the network and the [firewall ports](installation.md#allow-lan-traffic). Pairing without a camera stays possible with the list of discovered devices or with **Connect by IP**.

### Connect by IP

If automatic discovery is off or does not reach a computer, select **Connect by IP** in **Devices** and enter its local IPv4 address, for example `192.168.1.20`. The attempt can be cancelled and ends on its own after a few seconds. The result is one of these:

- **Paired device found**: the device has proved the identity from an earlier pairing. Select **Use for transfer**.
- **Unknown device found**: compare its fingerprint, or select **Pair device** and continue with the one-time code as above.
- **A different device answers here**: another device now has the last address of a paired one. The app never sends to it instead.
- **Device not available**: nothing answers, another program answers or a firewall blocks the connection.
- **Unsupported version or settings**: the device runs ONYX Transfer but cannot be identified. Turn on incoming transfers there or update it.

An address never makes a device trusted. The app remembers the last address of a paired device and uses it to look for the device when announcements do not arrive. **Check connection** in the profile of a device tries that address again.

## Organize devices

The star in **Devices** marks a favorite. Favorites come first there and in **Transfer**. **Details** opens the profile of a paired device. It shows the trust state, the last address, the last activity and whether the device supports Smart Folder Update, as far as this is known. There you can also set:

- **Local name**: a name that only this computer shows. The name on the device stays visible in the profile.
- **Priority of transfers to it**: the default for new transfers to the device.
- **Folder** and **Subfolders**: where files from this device are saved, and whether they get [subfolders](#sort-received-files-into-subfolders). This replaces the receive folder from **Settings**. The folder that you choose in a request still takes precedence.
- **Speed tests**: whether the device can run a [speed test](#check-a-connection-with-onyx-link) with this computer. The default is to ask you.
- **Auto-Accept**: see [below](#accept-transfers-automatically).

**New group** collects several devices under a name, for example *Office computers*. A device can be in several groups. Groups, names and profiles stay on this computer and belong to the verified identity of a device, not to its address. Deleting a group keeps its devices paired. **Remove trust** deletes the profile of the device, its Auto-Accept rule and its place in groups.

You can drop files and folders on a device or a group in **Devices**. This only prepares the transfer in **Transfer**.

## Check a connection with ONYX Link

**ONYX Link** in the details of a paired device shows both devices, the connection between them and what is known about it. Opening it checks nothing by itself. **Check connection** connects to the device, verifies both identities and measures the response time. **Run connection test** also measures the speed in both directions.

The other person has to allow a speed test within 45 seconds, unless they have chosen something else for your device. It sends random data for about five seconds in each direction. Nothing is saved on either device, and the test does not appear in the history. It is not possible during a transfer, and both sides can stop it.

- **Upload** and **Download** are the speed of the encrypted connection of ONYX Transfer without storage. They are not the speed of your internet connection. A bandwidth limit from **Settings** applies to the test as well, and the view says so.
- **Response time** is the time that a small message takes to the other device and back.
- **Details** lists the version and the protocols of the other device, the negotiated protocol, the limits, the average, the highest speed and how steady the speed was.

If the connection fails, ONYX Link shows what was observed and **possible explanations**. ONYX Transfer cannot see a firewall or an antivirus program, so it never claims that one of them is the cause.

The test of **this computer** writes up to 256 MiB of temporary data to the receive folder, reads it back and calculates SHA-256. The data is deleted at the end, and no other file is touched. With both tests, the view estimates what probably limits a transfer. The speed of the storage of the other device is not known.

**Noticed** appears if the measurements contain something unusual for a local network: a long or strongly varying response time, a speed that varied a lot, or little free space. These are hints for a search and no diagnosis.

**Export report** saves the results as text or JSON on this computer. Without **Include names, addresses and paths** the report contains only versions, results, limits and errors. It never contains keys, tokens or pairing codes.

If you want to compare the results with other tools, follow the [LAN diagnostics](lan-diagnostics.md) (in Polish).

## Ask for files

**Request files** in the details of a paired device asks the person there to send you something, with a message if you like. They see the request, choose files or folders and send them, or decline. The files then arrive as a normal transfer, which you still have to accept.

A request gives you no access to the other device. You cannot see its files or name one of them, and nothing is sent without a decision there. It stays open for 24 hours, also after a restart, and you can cancel it earlier. Up to five requests can be open for each device.

If someone asks you, a notification appears and the request is shown under **Requests**. **Choose files** opens **Transfer** with this device as the only recipient. Both devices need a version that knows requests.

## Send files and folders

In **Transfer**, drop files and folders on the window or use **Select files** and **Select folders**. Then choose one or more devices under **Send to** and select **Send**. Files and folders can be combined in one selection. Selected files share one session with up to 256 files. Every folder is sent in a session of its own, which counts towards the outgoing session limit in **Settings**. Sessions above the limit wait in the [queue](#queue-transfers).

File names can contain spaces, brackets and Unicode characters and can start with a dot. As in folders, a name must be valid on Windows, Linux and macOS. The app never renames a file. If a name is not allowed, the list explains why. Two files with the same name cannot share a session. Older versions of ONYX Transfer accept fewer names. If the other device cannot receive one of the selected names, the transfer stops before anything is sent.

### Send to several devices

Select several devices or a group. A device that is in more than one selected group gets the files once. Up to 32 devices are possible. The line next to **Send** shows the number of files, the size and the recipients, and a note names the devices that are not available now. Their transfers wait in the [queue](#queue-transfers).

The transfers appear as one entry. **Details** lists every device with its own progress and result. A device that declines, fails or runs out of space does not affect the others. You can cancel a single transfer, **Cancel all** that have not finished or **Retry** a device whose transfer failed. Every recipient still approves its transfer. The session and bandwidth limits from **Settings** apply to all of them together.

### Send with ONYX

The installers for Windows and the DEB and RPM packages add **Send with ONYX** to the file manager. Select files or folders, open the context menu and choose the entry. The app opens or comes to the front and shows the selection in **Transfer**. Nothing is sent until you choose a device and select **Send**.

- **Windows Explorer**: on Windows 11 the entry is under **Show more options**. Explorer passes at most about 100 selected items this way. The entry belongs to your user account and is removed with the app.
- **Dolphin** on KDE Plasma: the entry is in the context menu or its **Actions** submenu.
- The AppImage and the macOS version do not add an entry. Drag files into the window there.

### Folder rules

A folder is scanned when you add it and again when you send it. The list shows its size, the number of files and the links and special files that will be skipped, because links are never followed. A folder cannot be sent if it contains a name that Windows, Linux and macOS cannot all store, or an entry that cannot be read. The list names the first such entry. Empty folders and modification times of files are kept. File permissions and other attributes are not. A folder can hold up to 100,000 entries and 1 TiB in at most 64 levels.

The recipient accepts a folder once. If its name is already taken in the receive directory, the folder is saved with a number after the name. Nothing is ever merged or replaced. Both devices need a version of ONYX Transfer that supports folders.

### Leave out files

**Leave out files** excludes a part of the selected folders, for example `node_modules` or `*.log`. A rule can name folders, files, extensions or paths in the folder. A name applies at any depth, and one with a leading `/` only directly in the folder. `*` and `?` stand for characters, and `**` for any number of folders. Letter case does not matter.

There are suggestions for Rust, Python, Node.js, .NET, Git data and caches. None of them is on by default. You can save your own rules as a preset.

The list then shows the size of the whole folder, what is sent, how many files are left out, the rules that apply and how much is saved. The rules delete nothing, neither on your computer nor on the other one. When you resume a transfer or send it again, the same rules apply. The other device does not see them, and only gets a folder without these files.

### Smart Folder Update

If the recipient already has an earlier version of a folder, select **Smart Folder Update** before you send it. Only new and changed files then cross the network.

1. The recipient sees that this is an update and chooses the earlier version. The request suggests folders that were received from your device under the same name. The recipient can choose another folder or **Receive the whole folder** instead. The choice stays on that computer, and you cannot see which folders exist there.
2. Your device reads the folder and sends a SHA-256 checksum of every file. The other device compares the files that have the same path and size. The status shows **Comparing files**.
3. Identical files are copied on the recipient's disk (**Copying identical files locally**), and the rest is transferred. The local copying is never shown as network speed.
4. The complete folder is checked against your list and checksums (**Verifying**) and then appears under a free name.

**Details** shows the number and size of identical, new and changed files, the data to transfer and the share that was saved.

The earlier version is only read. It is never changed, replaced or deleted, and files that you removed are simply missing in the new folder. The recipient therefore needs free space for the whole folder. Renamed and moved files count as new. Cancelling deletes only the unfinished new folder. An interrupted update can be resumed like any other folder, and all copied files are then checked again.

Both devices need a version that supports Smart Folder Update. An older version gets nothing, and the transfer ends with a message. Send the folder without the option in that case. If the recipient has no earlier version, the whole folder is transferred, and the app says so.

### Interrupted transfers

An interrupted transfer stays under **Partial transfers** for seven days. The sender can resume it, also after both apps have been restarted, and the recipient must accept it again. Saved data is checked before the transfer continues. A folder can be resumed only while its contents are unchanged. **Discard** deletes the saved data.

## Transfer presets

**Save as preset** in **Transfer** remembers the selected files and folders, the devices, the priority, Smart Folder Update and the rules for what is left out, under a name such as *Development backup*.

Choosing a preset first shows a summary. It checks whether the sources still exist, whether the devices are paired and available, and whether they support what the preset needs. **Prepare transfer** then fills in the form. Nothing is sent before you select **Send**, and the recipient approves the transfer as always. A preset stores no contents, and it cannot choose a folder on the other device. Presets can be renamed, replaced and deleted.

## Pause and resume

**Pause** stops an active transfer that this device sends and keeps everything that has already arrived. The status changes to **Paused** on this device and to **Paused by sender** on the other one. **Resume** continues the transfer. The recipient must accept it again, and the saved data is checked first, as after an interruption. A paused transfer also survives closing the app on both devices, for up to seven days. Only the sender can pause and resume. The recipient can cancel an active transfer or discard a paused one.

If several files share a session, **Pause** stops the current file and keeps the list of files that have not been sent. **Resume** first continues the paused file and then sends the others in a new session, which needs its own approval.

The statuses have different meanings:

- **Paused**: the sender stopped the transfer on purpose. It continues only when you select **Resume**.
- **Interrupted**: the connection was lost or an app was closed. The saved data stays under **Partial transfers**.
- **Cancelled**: the transfer was given up with **Cancel** or **Discard**, and its saved data was deleted.

## Queue transfers

When all outgoing sessions are in use, new and resumed transfers are listed under **Waiting** with their position and the reason. The next one starts as soon as a session is free. **Remove** takes a transfer out of the queue, and **Remove all** does so for every waiting transfer after a confirmation. The queue is saved in the profile with its order and priorities, so it continues after a restart. Closing the app does not wait for it.

A transfer has a **High**, **Normal** or **Low** priority. Choose it before sending or change it while the transfer waits. The arrows move a waiting transfer. Transfers with a higher priority start first, and the order counts within a priority. A priority never stops a transfer that is already running. So that low priorities are not postponed forever, a transfer moves up one priority after four others have overtaken it.

A queued transfer also waits while its device is offline, does not allow incoming transfers or is busy with other transfers. Meanwhile, transfers to other devices can go ahead. If **Automatic LAN discovery** is off, a queued transfer uses the last known address and fails if the device cannot be reached there. If a device is visible but refuses three connections in a row, the transfer fails and shows the reason.

A transfer that has reached the other device is never sent again automatically, whatever its result. Removing trust in a device also removes its queued transfers.

## Receive files

The app receives files from paired devices while it is open. **Transfer** and **Devices** show the current status under **Incoming transfers**. Unpaired devices are refused before a request appears, and nothing is saved without your approval or a rule that you have set up. A request expires after 60 seconds.

Several files that are sent together arrive as one request. It lists their names and sizes and the total size. **Accept all** and **Decline all** apply to the whole set. If the sender uses an older version, every file has its own request.

You can also accept only some of the files. Clear the files that you do not want, and select **Accept selected**. The request shows the size of your choice, and only these files are transferred. The sender is told which files were not accepted. They do not appear as sent, neither there nor in the history. This needs a version that supports it on both devices. A folder can only be accepted as a whole.

A request shows where the transfer will be saved. The default is the folder from the profile of the device or from **Settings**. **Change folder** selects another one for this transfer only and restarts the 60 seconds. A resumed transfer keeps its folder. Existing files are never replaced. If a file with the same name is already there, the request names it and you can accept the transfer only after you choose another folder. The receive folder can also be on an exFAT or FAT32 drive or a network share. FAT32 cannot store files of 4 GiB or more.

After a file or folder has been received, **Open location** shows it in the file manager. The button is also in **History**. It never opens the file itself. If the file was moved or deleted, its folder opens instead and a note says so. Transfers from before this feature have no recorded location.

While the window is minimized or in the background, a system notification announces each transfer, pairing request, request for files and speed test. It does not name the file or the device. Click it to open the request, then answer it in the app. Turn off **Notify me about incoming requests** in **Settings** to stop these notifications. A note under the setting tells you if your system blocks them.

### Accept transfers automatically

**Auto-Accept** in the profile of a paired device accepts its transfers without a question. It is off by default, also after an update of the app, and applies to that one device. You set the largest transfer that is accepted this way. A folder or a set of files counts as a whole, together with other transfers from the device that were accepted automatically and are still running.

You are still asked when:

- the transfer exceeds the limit,
- it resumes an earlier transfer or is a Smart Folder Update,
- a file with the same name already exists,
- the folder for the device is not available, or less than 256 MiB would stay free on its disk,
- the pairing was not confirmed by the other device.

The request then says why Auto-Accept did not apply. **Allow incoming transfers** must be on, and all checks of names, paths, limits and checksums stay the same. Received files are never opened or run. Every automatically accepted transfer shows a notice with its folder, and **Turn off Auto-Accept** there or in the profile ends the rule at once.

### Sort received files into subfolders

**Subfolders** in **Settings** sorts new files by day, month, device, file type or a combination of them, for example `Galaxy-S24-Ultra/2026-12-26/Photos`. It is off by default, and a device can have its own choice in its profile. The request shows the resulting folder before you accept.

The type depends on the file name: Photos, Videos, Audio, Documents, Archives and Other. Received folders stay complete and go to Folders. Files that you received earlier are never moved, and existing files are never replaced.

### Turn receiving off

Turn off **Allow incoming transfers** in **Settings** to stop receiving. New connections are refused at once and transfers in progress can finish. The setting is saved in the profile.

If the receiver stops unexpectedly, the app restarts it up to three times. If it still cannot run, for example because another application uses TCP 7878, a notice on every tab shows the reason with a **Try again** button.

To revoke local trust, let transfers finish. Open the paired device's **Details**, choose **Remove trust** and confirm. The receiver restarts briefly to apply the change. To remove trust in both directions, repeat on the other device.

### Pair manually with identity files

1. On each device, open **Devices → This device** and select **Export public identity**. Choose a new `.onyxidentity` filename in the native save dialog.
2. Exchange the two public files. On each device, select **Devices → Paired devices → Import public identity** and choose the other device's file.
3. Independently compare the imported fingerprint against the full fingerprint shown in **This device** on the other device, either in person or through a trusted channel. Enter that independently verified fingerprint and select **Pair device**. Complete this on both devices, because each side checks the other's TLS certificate.

An `.onyxidentity` file is a versioned JSON document with `format: "onyx-identity"`, `version: 1`, `name`, a 64-digit SHA-256 `fingerprint`, `certificate_pem`, and `ca_pem`. Import accepts at most 128 KiB. The document contains public certificates only and exchanging it does not establish trust. The trust list is stored in the local profile and survives restart.

Automatic LAN discovery starts with the app and runs even while incoming transfers are turned off. **Available** indicates a recent announcement or current authenticated transfer activity, and **Online, not receiving** a device whose receiver is turned off. Announcements expire after about 16 seconds. Paired devices stay in the saved list when they are not available. With automatic discovery turned off, the status of other devices is unknown. UDP names, addresses, fingerprints and availability flags are unverified. Pairing verifies the selected identity and the transfer connection checks the saved certificate.

Turn off **Automatic LAN discovery** in **Settings** to stop background discovery and announcements. **Refresh devices** remains available. Discovery uses IPv4 on the local network and requires multicast for automatic updates. Older ONYX receivers can still be found with a manual refresh while they are listening.

## Keep the app in the tray

The app has a tray icon while it runs. Its menu shows whether transfers are active and contains **Open ONYX Transfer** and **Quit**. A click on the icon opens the window on Windows. On Linux and macOS the click opens the menu.

Turn on **Minimize to tray** in **Settings** to hide a minimized window behind the icon. Receiving, active transfers, the queue and notifications continue. Closing the window still quits the app, and quitting during a transfer still asks first. The app does not start with the system.

On Linux the icon needs a desktop with a tray, such as KDE Plasma. GNOME needs an extension for it. Wayland does not tell apps that a window was minimized, so the menu also has **Hide window** there. If no icon is visible, start ONYX Transfer again to bring a hidden window back.

## Transfer history

**History** shows 50 transfers per page from the local SQLite database. Search matches file and folder names, device names, local names and addresses regardless of case. Filter by device, direction, status, type and date, and sort by date, size, name, device or duration. Select a name to see what was recorded: timestamps, duration, speeds, network data, how often the transfer was resumed, the result of a Smart Folder Update, the saved location, the error and the checksum. Values that an older version did not record are left out. The device name comes from the authenticated peer's trust entry at transfer time. Older records with only an address continue to show that address. Removing trust leaves the recorded history intact.

The **Transfer Inspector** in the details of a transfer shows its stages with their times, for example scanning, waiting for approval, transferring and verifying. A stage that did not happen is not shown. Reading, hashing, network and writing run at the same time, so their times are listed separately and do not add up to the total. It also shows the time in the queue, the average and the highest speed, and how often the transfer was resumed.

**Verify integrity** compares received files with the SHA-256 checksums from their transfer. It only reads them. The result is **Verified**, **Modified**, **Missing** or **Unable to verify**. For a folder, it lists changed and missing files and those that were added later. For folders from older versions there are no checksums to compare with. The app then says that it cannot verify them, instead of calculating new ones.

**Send again** in the details of a sent transfer checks whether the file or folder still exists and whether it has changed, as far as this can be told. It then adds the source and the device to **Transfer**, where you can change both. Nothing is sent before you select **Send**. For transfers from older versions the source is unknown.

**Remove entry** deletes the record from the history and the statistics. It never deletes the file.

**Export** writes the entire history or the entries that match the current filters to a CSV or JSON file. It contains names, sizes, times, devices, addresses, locations and checksums, but no fingerprints, keys, codes or tokens. In CSV files, text that a spreadsheet would run as a formula starts with an apostrophe.

An open History page refreshes after a terminal record is committed or the WebSocket reconnects. It keeps the selected filters and page number and returns to the last available page if the result count shrinks. New matching records can move individual rows between pages as the result set changes.

## Statistics

**Statistics** summarizes the history on this computer for today, the last 7 or 30 days, all time or a range of your choice. Nothing leaves the computer. Select a device in the table to open its profile, or its history if it is no longer paired.

- **Total sent** and **Total received** are the full sizes of completed transfers. A Smart Folder Update counts with the size of the whole folder.
- The **network data** under *How these numbers are counted* is the content that was actually transferred, including failed attempts and data that was sent again. Protocol overhead is not included.
- **Saved by Smart Folder Update** is the size of the files that were copied locally instead of being transferred, in both directions.
- A transfer counts once, when it finishes, no matter how often it was paused and resumed. Paused and active transfers are not included.
- **Failed** includes interrupted transfers and those that the recipient declined. Cancelled transfers have a number of their own.
- The **average speed** divides the network data by the time in which data was transferred. Pauses, waiting for approval and local copying do not count. The **peak speed** is the highest speed measured over at least one second.

Transfers from older versions count with their size and result, but they have no network data or speeds. A note shows how many there are.

## Settings

Use **Settings** to edit the device name, receive directory, maximum concurrent outgoing sessions (1–16) and bandwidth limits. **Browse** opens the system directory picker on Windows and Linux. You can also enter an absolute path. On save, the backend creates missing directories and checks that it can create a temporary file there. **Cancel** discards the draft. Changes to the device name or receive directory apply at once. Transfers in progress keep their original folder. A higher outgoing session limit starts queued transfers at once, and a lower one does not stop active transfers. The ONYX, Dark and Light themes take effect immediately and persist locally in the desktop interface. About shows the version from the Tauri configuration.

**Send limit** and **Receive limit** restrict the bandwidth in whole MiB/s from 1 to 10,000. All transfers in one direction share its limit, also those that send to several devices. An empty field means **Unlimited**, which is the default. A change also applies to active transfers, and the estimated time adapts to the new speed.
