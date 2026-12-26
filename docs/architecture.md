# Desktop architecture

See the [component diagram](../README.md#architecture) for the application boundaries.

## Desktop communication and lifecycle

React uses named Tauri IPC commands. Rust supervises the Python child, verifies its stdout readiness announcement with an authenticated REST request, then subscribes to the existing WebSocket stream. The managed backend binds an OS-assigned port on `127.0.0.1`. Rust supplies a fresh token through `ONYX_API_TOKEN` and uses it for the Bearer header and the WebSocket subprotocol handshake. The token stays outside the WebView. The REST client bypasses proxies and rejects redirects.

The WebSocket client reconnects with bounded backoff. React applies versioned snapshots and clears live data during disconnection. A notice above every page reports startup, a lost connection or a failure, and offers **Restart backend** after a failure. A working connection shows no status there. **Settings → About** always shows the state of the backend and of the file receiver.

During normal exit, the backend asks the engine to stop accepting work. If the receiver has a connection or a transfer is in progress, the desktop prompts before interrupting it. Closing the ownership pipe also stops Python if Tauri disappears. The engine already exits when it loses its Python owner's pipe. Tauri waits for cleanup and terminates its own child if the timeout expires.

The tray icon exists while the app runs. The host updates its menu from the same snapshots as the interface. With `minimize_to_tray` it hides the window when the window is minimized. This changes nothing in the backend, so the receiver, the queue and active transfers continue. **Quit** in the menu ends the app like the close button of the window, with the same confirmation during a transfer and the same orderly stop of the backend and the engine. If the desktop offers no tray, for example without an AppIndicator library, the app starts without an icon and never hides its window.

### Files from a file manager

The file manager integrations start `onyx-transfer-desktop --send PATH...`. Everything after `--send` is a path, also if it begins with a hyphen. No shell is involved, and a control character or a quote in a name has no meaning. If the app already runs, `tauri-plugin-single-instance` hands the arguments to the first instance through the window system on Windows, the session bus on Linux and a socket file on macOS. No network port is opened. The host keeps the paths until the interface takes them with `take_shared_paths` and inspects them like a dropped selection. Only the user can send them.

The integrations are `src-tauri/integration/windows/hooks.nsh`, which writes and removes two verbs under `HKCU\Software\Classes`, and `src-tauri/integration/linux/onyx-transfer-send.desktop`, a service menu that the DEB and RPM packages install.

If startup fails in development, check the selected interpreter, its dependencies, and the profile path. End the other backend normally or select a different profile if the lock is held. Use **Restart backend** after a failed startup or an unexpected exit. A receiver failure can also indicate a missing engine executable or a conflict on TCP 7878. The standalone backend remains available with `python -m backend.main` on loopback port 8000.

Development builds can use an absolute `ONYX_BACKEND_EXECUTABLE` for testing the managed backend. The installed desktop locates the packaged backend relative to Tauri's resource directory. The backend resolves the engine beside its own executable.

## Protocol versions

The TLS handshake selects what a connection is for. The client offers the application protocols that it needs, and the server picks the first one that it knows. All of them use the same port, TLS 1.3 and the certificates of both devices.

| Application protocol | Format | Purpose |
| --- | --- | --- |
| `onyx-folder-update/1` | `ONB8` | Smart Folder Update |
| `onyx-folders/1` | `ONB6` | Folders |
| `onyx-files/2` | `ONB9`, `ONB5` | Several files, of which the receiver can choose some |
| `onyx-files/1` | `ONB7`, `ONB5` | Several files with one approval |
| `onyx-link/1` | messages | [Connection checks and speed tests](#onyx-link) |
| `onyx-requests/1` | messages | [Requests for files](#requests-for-files) |
| `onyx-receipts/1` | `ONB4`, `ONB5` | Single files, known to all versions since 0.9.0 |

No format has changed since it was introduced. A client always offers `onyx-receipts/1` as well. An older device selects that one, and the newer device then either uses the older format or stops before it sends anything and says what the other device lacks.

### Compatibility between versions

| Other device | What works with 1.0.0 |
| --- | --- |
| 1.0.0, desktop or Android | Everything |
| 0.10.0-beta | Pairing, files, folders and Smart Folder Update. Missing there are ONYX Link, requests for files, the choice of single files and the display of a QR code. |
| 0.9.0 | Pairing and files. Every file has a request of its own. |
| Test versions of the Android app | Everything except receiving Smart Folder Updates and pairing with a QR code, depending on the version |

A pairing stays valid when either side is updated. The only exception is the change from a test version of the Android app to 1.0.0, which [needs a new installation](installation.md#install-on-android).

A QR code only replaces the search for a device. The [pairing protocol](pairing.md) behind it is version 1 as before.

## Folder transfers

A folder uses an `ONB6` session, which the engine negotiates through the TLS application protocol `onyx-folders/1`. A sender that finds no folder support on the other device stops before it sends anything.

The sender scans the folder and builds a manifest with the path, size and modification time of every entry. The receiver compares it with the digest from the offer, applies the same name and path rules as the sender, checks the free disk space and then asks the user once. File contents follow as one stream without an archive. Every file ends with its SHA-256 digest. The sender compares each source file with the manifest before and after reading it.

The receiver puts the folder together in a private `.onyx-*.part` directory inside the receive directory. It creates every file and directory itself, never opens links there and refuses a folder with names that the disk treats as equal. Another thread makes the files durable and then saves the progress in the resume store. At the end the receiver reads everything again, compares it with the saved digests and moves the folder to its name in one step that cannot replace an existing entry.

The resume store treats a folder as one transfer with the usual limits, locks, receipts and expiry. Its state is bound to the peer's certificate fingerprint, the transfer ID and the manifest digest. When a transfer is resumed, the receiver checks the complete files and the saved part of the next one, and continues at the first file that is missing or damaged. If the final confirmation is lost, the receipt answers the next attempt without another copy.

Deleting the data of a large folder can take longer than the API waits. `resume-discard` therefore only marks it, and the backend runs the engine's `resume-clean` command in the background after a discard, at startup and every 15 minutes.

### Exclusions

`exclusions` in `POST /api/transfers/send` holds rules for `directories`, `files`, `extensions` and `patterns`, up to 200 together. The scan applies them while it lists the folder, so a left out file never enters the manifest, and everything after it, including a Smart Folder Update and the digests, only knows the selected files. The receiver learns nothing about the rules.

Rules compare names below the source folder without letter case. The source folder is the root of every rule, also of one that begins with `/`. `..`, drive letters and control characters are refused, so a rule cannot refer to anything outside. The comparison has no recursion and no regular expressions. Without a rule nothing is left out.

The rules are saved with the queued task, the operation, the history record and the resume entry. A resumed transfer scans the folder with the same rules and continues only if the manifest is the same. The scan reports `excluded_files`, `excluded_bytes` and the share of each rule. A left out directory is walked only to count it, within the limits of a scan, and the interface shows if the count is not complete.

`POST /api/transfers/send` accepts `files` and `folders`. It creates one task for the files and one for every folder. Tasks above the session limit wait in the [queue](#transfer-queue). Transfers, requests, partial transfers and history records of a folder carry `file_count`, and those with progress `files_done`. Both are `null` for a file.

## Smart Folder Update

An `ONB8` session transfers only the files that an earlier version of a folder lacks. The engine negotiates it through the application protocol `onyx-folder-update/1`. If the receiver selects another protocol, the sender stops before it sends anything. A receiver of this version still accepts all earlier formats, which have not changed, and an ordinary folder still uses `ONB6`.

The session begins like `ONB6` with the digest of the manifest, the manifest, all checks and one approval. The approval carries the base, a local folder that the receiving user has chosen. The rest of the protocol is:

1. The receiver tells whether there is a base. Without one, the session continues as an ordinary folder.
2. The sender reads every file and transmits its SHA-256 digest in the order of the manifest. A zero byte every few seconds shows that it is still reading.
3. The receiver looks in the base for files with the same relative path and size, computes their digests while it copies them into its private `.onyx-*.part` directory, and keeps the copies that match. It answers with a bitmap of these files.
4. Both sides order the files with the copied ones first. The transfer then continues like `ONB6` behind them, so saved positions, pausing and receipts work as before.
5. The receiver reads the whole folder again and compares it with the digests before the folder appears under a free name.

The receiver opens base files read-only, does not follow links and never writes to the base. It makes real copies and no hard links, so later changes to one folder cannot affect the other. The check of the free space covers the whole folder. A resumed session computes the digests of the source again and checks all copies against them. It needs neither the base nor another choice.

The sender learns which offered files the receiver already has, and nothing else. It cannot name a path, list folders or ask about a digest without the approval and a base. The receiver's paths never leave its computer. `GET /api/requests/{id}/versions` lists received folders with the same name from the same device on the loopback API only, and the decision takes the chosen `base`, which must be an existing folder outside the profile.

The Android app contains the same engine and speaks the same format in both directions. Its base can be a folder without a path, which only the document provider of Android can open. [How the phone handles this](mobile.md#receiving-a-smart-folder-update).

Both engines report the steps as `phase` with `analysing`, `copying` or `verifying` and their own progress. Speed is measured only while contents cross the network. `folder_compared` provides the `update_summary`. The number of new and changed files is known only to the receiver.

## File sets and names

A sender of files offers the application protocols `onyx-receipts/1` and `onyx-files/1`. A receiver that knows `onyx-files/1` selects it. Older receivers select `onyx-receipts/1` and get an unchanged `ONB5` session with a request for every file.

With `onyx-files/1`, two or more files use an `ONB7` session. The sender first transmits a list in the format of a folder manifest that contains only files. The receiver checks the names and the number of files, asks the user once and makes sure that every name is free. Each file then follows exactly as in an `ONB5` session, with its own checksum, resume entry, receipt and history record, but without another question. The receiver refuses a file whose name or size differs from the accepted list. Single files and resumed transfers use `ONB5`. The formats of `ONB4`, `ONB5` and `ONB6` have not changed.

### Accepting some of the files

With `onyx-files/2`, an `ONB9` session begins like `ONB7`. After the approval the receiver sends the digest of the list and the numbers of the files that its user has chosen. The sender refuses a different digest, unknown or repeated numbers and an empty choice, and then transmits only these files. Each of them follows as before, with its own checksum, resume entry, receipt and history record. The names that are free, the space and the limits are checked for the chosen files only.

`POST /api/requests/{id}/decision` takes the choice as `files`. The backend accepts it only if the request has `selectable`. The sender reports `files_selected` with the names that were not wanted. They get neither a session nor a history record, so they never count as transferred, and they are not sent again when the transfer is resumed. A folder is still accepted as a whole, because its manifest and its digests describe all of it.

A file is received into a private `.onyx-*.part` file in the receive directory. When its checksum has been verified, the engine gives it the final name with a hard link, which cannot replace an existing file, and removes the private name after the receipt is saved. On volumes without hard links, such as exFAT, FAT32 and some network shares, it moves the file to a name that is still free instead.

File names follow the rules for the name of a folder on connections with `onyx-files/1`. Both sides apply the stricter rules of older versions on all other connections. The sender checks this before it sends the session header.

## Pausing

Only the sender can resume a transfer, so only the sender can pause one. `POST /api/sessions/{id}/pause` is available once a session has `can_pause`. The engine stops at the next chunk, ends the TLS connection with a `close_notify` alert and waits up to 30 seconds until the receiver has read the data on the way and closed the connection. The receiver saves a checkpoint as after any interruption. The alert, which only the authenticated sender can produce, tells it that this was a pause. Neither the wire formats nor the resume entries have changed. An older receiver reports a pause as an interruption, and the transfer can be resumed all the same.

Both sides emit `transfer_paused`, and `session_finished` carries `paused`. A pause that arrives after the last byte loses against the completion. `Cancel` works during a pause and removes the saved data as before. Resuming uses the existing resume protocol with a new approval, the comparison of the saved prefix and the final SHA-256 check.

A paused transfer has the status `paused` in the live state and in the history. The next start of the application shows it again if its resume entry still exists and otherwise marks it as `interrupted`. The record is replaced when the transfer continues. Files of an `ONB7` session that had not started become a paused task in the queue. Its `resume_key` names the paused file, and resuming that file releases the task.

## Transfer queue

`TransferQueue` in the backend holds the outgoing tasks that have no session yet. The state messages list them in `queue` with their `state`, `position`, `priority` and the reason for `waiting`: `session` (no free session), `earlier` (tasks before it take the free sessions first), `device` (not available), `busy` or `connection` (both are tried again later). The queue wakes when a process ends, the settings change or discovery reports a device. It starts tasks in order and skips those whose device is not available. `DELETE /api/queue/{id}` removes a task, `DELETE /api/queue` removes all that wait, and `POST /api/queue/{id}/resume` releases a paused one.

Tasks start by priority and by their order within a priority. `PUT /api/queue/{id}/priority` changes the priority and `POST /api/queue/{id}/move` the place (`up`, `down` or `first`). A task that waits for a session counts how many later ones have overtaken it, and four of them raise it by one priority. A priority never stops a running transfer.

The `queue` table in SQLite contains only tasks that have not started. A task is deleted there before its engine process starts, so a crash can never send it twice. It returns to the queue only if the engine reports that the connection could not be opened (`connect`) or was closed before the receiver answered the session header (`busy`). Nothing has been offered to the receiver in either case. All tasks for that device then wait until discovery reports it again, 15 seconds later at the earliest if it was busy. The third failed connection attempt of a task is final. A transfer that the user starts while a session is free reports its failure directly.

### Several devices

`POST /api/transfers/send` accepts up to 32 `recipients` by fingerprint, an optional `priority` and `update`. Each combination of a device and a session becomes an ordinary task, so the session limit, the queue, the shared bandwidth schedule, the approval and the certificate check apply without exceptions. With more than one recipient, the tasks share an `operation_id`.

An operation only records which tasks belong together, with the status of each part. It is saved in the `operations` table and listed in `operations` in the state messages. `POST /api/operations/{id}/cancel` cancels all parts that have not finished, and `POST /api/operations/{id}/retry` with a `peer_id` sends the failed parts for one device again. Saved data is resumed if it exists, and files that were already confirmed are left out. The backend keeps the latest 24 operations.

Every session scans and reads the source itself. A shared scan would save some time, but each engine compares the source with its own manifest before and after reading, and this protection against changes stays independent for every recipient.

### Trust and restarts

Removing trust stays refused while transfers are being sent. Otherwise it also removes the queued tasks of the device and records them as failed. A queued task never bypasses the approval of the receiver or the certificate check.

## Bandwidth limits

`send_limit` and `receive_limit` in the settings are whole MiB/s or `null`. The backend passes the limit of its direction to every engine process at the start and sends changes with the `configure` command.

The engine applies the limit in the transport below TLS, so it covers all protocol versions and the encryption overhead. Each outgoing session is a process of its own. The sessions therefore share a schedule, a small locked file in the resume directory that holds the time when the next bytes may pass. A session reserves a slice of 50 milliseconds, sleeps until it begins and transfers the bytes that the limit allows for it. Slices are taken in turn, which gives parallel transfers equal shares. Unused time is not saved up. Without a limit the engine never opens the file.

The sleep happens before a read or write starts its timeout, and cancelling or pausing ends it at once. A receiver that reads slowly slows the sender down through TCP. The minimum of 1 MiB/s keeps four parallel transfers well within the timeouts.

## Device profiles and groups

The tables `device_profiles` and `device_groups` hold what the user has chosen for a paired device. The key is always the certificate fingerprint. `PUT /api/peers/{fingerprint}/profile` changes single fields, and `POST /api/groups`, `PUT /api/groups/{id}` and `DELETE /api/groups/{id}` manage groups. The state messages carry both as `device_profiles` and `device_groups`. None of this is sent to other devices. Removing trust deletes the profile and the memberships, so a device that is paired again starts without its former permissions. At startup the backend also removes entries of devices that an older version has unpaired. The Android app keeps its own profiles and groups under the same rules.

The profile stores the last address from an announcement or a direct connection, and the last activity with a precision of five minutes. Both are only hints. A wrong address leads to a connection that fails the certificate check.

## Connect by IP

`POST /api/connection` takes a private, link-local or loopback IPv4 address and returns an ID at once. The state messages report the result in `connection`. `POST /api/connection/cancel` stops the attempt. Only one runs at a time.

The backend opens a TLS 1.3 connection to the receiver at the address and computes the fingerprint of its certificate. The handshake proves that the device holds the private key. The connection carries no other data and is closed. If the fingerprint is one of a paired device, the result is `paired`, and the address is used like a discovered one. Every transfer then performs mutual TLS with the saved certificate as always. Otherwise the device can only be paired through the usual [pairing protocol](pairing.md) with its code, its attempt limits and its timeouts. If the address belonged to a paired device, or the user wanted to reach a certain one, a different fingerprint gives `mismatch`. If the receiver is turned off, the backend asks the pairing listener for its public identity instead.

While automatic discovery is on, the backend also asks paired devices that no announcement reaches for their status at the last known address, with the UDP request of older versions. An answer is as unverified as an announcement.

## Automatic approval

The rules of a device are applied in the backend before a request is shown. The request has the status `preparing` until then. If the profile has a folder, the engine first repeats the request with that directory. With `auto_accept`, the backend answers the request in place of the user unless one of these conditions fails:

- The device is still paired, and the pairing was confirmed by both sides.
- The receiver is turned on and is not stopping.
- The transfer is neither resumed nor a Smart Folder Update.
- No file name is taken.
- Its size and that of all running transfers that were accepted automatically from the device stay within `auto_accept_limit`.
- The disk can hold it together with everything that accepted transfers will still write there, and keeps 256 MiB free.

Decisions are made one after another under the backend lock, so simultaneous requests cannot share the same allowance. A failed condition turns the request into an ordinary one, and `notice` explains why. The engine validates an automatically accepted transfer exactly like any other: the admission limits, names, paths, manifest, free space, digests and the rule never to replace a file are not part of the approval. `auto_accepted` in the state messages lists the latest 16 decisions, and the history marks them.

## ONYX Link

`onyx-link/1` checks the connection between two paired devices. [`link.rs`](../engine/src/link.rs) contains both sides and is the same code on the desktop and on the phone.

1. Both devices send their version, platform, protocols, bandwidth limits and the number of active transfers.
2. The client measures the round trip of twelve small messages.
3. It can ask for a speed test. After the consent of the other device, random data travels to it for five seconds and then back.

The data uses the connection of a transfer with its encryption and its bandwidth limits, and the side that receives it counts and discards it. The result is therefore what ONYX Transfer reaches without storage. It is neither the speed of the internet nor the nominal speed of the network card.

A paired device gets no additional rights through this:

- The profile of a device has `link_tests` with `ask`, `always` or `never`. The default is `ask`, and a question expires after 45 seconds. A device whose pairing was not confirmed is always refused.
- The other device limits a test to 10 seconds and 1 GiB in each direction, whatever it is asked for. This version asks for 5 seconds and 512 MiB. A device that sends more is disconnected.
- Only one test runs at a time, and none begins while a transfer is active on either device.
- After a test a device has to wait 10 seconds, and 60 seconds after a refusal.
- Removing the trust in a device ends its running test and its open question at once.
- The check before the test ends after 15 seconds. Both sides can cancel at any time.

`POST /api/peers/{fingerprint}/link` starts a check, with `test` for a speed test. The state messages carry `link`, with the last result of each device, the running check, questions and tests that others run here. The last result of each device is saved in SQLite and deleted together with the trust in it.

If a check fails, the engine reports a code for what it has observed, such as `refused`, `timeout`, `identity` or `incompatible`. The interface turns it into possible explanations. A connection without an answer looks the same whether a device is off or a firewall discards the packets, so the app never names one of them as the cause.

`POST /api/local-test` measures this computer: it writes up to 256 MiB of random data to a new file in the receive directory for at most three seconds, reads it back and hashes data in memory. The file has no name that a user could have chosen, and the operating system deletes it when the engine closes it or ends. On Windows and Linux the test bypasses the cache where the file system allows it. If the test cannot, it says so. It does not run at the same time as a speed test, because each would slow down the other.

`POST /api/peers/{fingerprint}/link/report` writes a report as text or JSON to a file that the user has chosen. By default names, addresses, identities and paths are removed, also from error messages. Keys, tokens and codes are not available to the module that writes it.

## Requests for files

`onyx-requests/1` carries a short message about files that one user would like to have. A request consists of an ID, up to 500 characters of text and the time for which it is valid, which is at most 24 hours. It cannot name files, and no answer says anything about the files of the other device.

The other user chooses files and folders in the usual form. `POST /api/file-requests/{id}/send` then starts an ordinary transfer, which the first device still has to approve. The messages `cancel`, `decline` and `accept` only update the state of a request. They are sent once. If one is lost, the request ends with its validity.

- Only paired devices with a confirmed pairing can ask. A device can have five open requests, and the engine accepts six new ones and 60 messages from it within ten minutes.
- A closed request stays known for two days, so that nobody can deliver it a second time.
- Open requests are saved and continue after a restart. Removing trust ends them.

## Integrity check

The history keeps the SHA-256 digest of every received file. For a folder the engine saves the manifest and the digests of its files in the `integrity` directory of the profile when the folder arrives. `POST /api/history/{id}/verify` compares the saved files with them and reports `verified`, `modified`, `missing` or `unable`. For a folder it counts matching, changed, missing and additional files and lists up to 50 names of each kind.

The check only reads, uses one buffer of a fixed size and does not follow links. Without the digests from the transfer the result is `unable`. The app never computes a new digest and presents it as a confirmation. Records without a history entry are deleted.

## Presets

A preset holds rules for exclusions or a prepared transfer with its sources, recipients, priority and mode. It is saved in SQLite, up to 64 of each kind, and belongs to this device only. Using one fills in the form on the Transfer page after a check of the sources, the devices and their protocols. The user starts the transfer, and the receiver approves it as always. A preset cannot contain a directory of the receiver.

## Steps and speeds of a transfer

At the end of a transfer the engine reports `transfer_steps` with the time of each step: preparing, scanning, hashing, waiting for the approval, comparing, transferring and finishing. The steps follow each other, and one that did not happen is missing. Reading, hashing, network and writing overlap within a step. They are reported separately as `during` and are never added up. The backend adds the time in the queue. SQLite stores these totals.

The interface keeps the speed of the last two minutes, or three on the phone, in memory while a transfer is listed. These samples are not written to the database.

## Receive location

`organize` in the settings and in the profile of a device puts received files into subfolders by `day`, `month`, `device`, `type`, `device_day` or `device_day_type`. The default is `none`. The backend builds the path from its own date and from a cleaned name of the device, in which everything except letters, digits and a few signs becomes a hyphen. A name that is empty or reserved on Windows becomes `Device-` with the start of the fingerprint. The type comes from the file name, never from the contents. The sender has no influence on the choice, and the request shows the resulting folder before the approval. Files that are already there stay where they are.

`POST /api/requests/{id}/location` with a `receive_directory` changes where one pending transfer is saved. The backend prepares the directory like the one in the settings and refuses directories inside the profile. The engine then repeats the request with the new directory, the existing files in `taken_names` and, for a folder, the name it will get. It checks the free names and the space again after the approval.

A completed incoming transfer has the directory in `location`, which is `null` for other records. `GET /api/transfers/{id}/location` returns it with the saved name. The desktop command `open_location` takes only the transfer ID, reads the path from this endpoint and lets the file manager select the item. It never opens the item.

## File receiver

The backend starts the engine's receiver when it becomes ready and keeps it in the state of the `incoming_transfers` setting. After a failed start or an unexpected exit it retries after 1, 5 and 15 seconds and then stays stopped. A receiver that listened for 60 seconds earns a new set of retries. `POST /api/server/restart` or turning the setting on again starts over. The `receiver` object in the state messages carries a `status` of `starting`, `listening`, `stopping`, `disabled`, `retrying` or `failed` and the last `error`. Discovery announces the receiver as available only while it is listening.

Turning the setting off sends the engine a draining stop. It closes the listener at once and exits after its active connections finish. Adding a trusted peer leaves the receiver running, because it reads the saved peers for each connection. Removing a peer is refused while a paired device is connected. Otherwise it stops the receiver for the change and starts it again. Connections that have not authenticated never delay a stop. The receiver checks the saved record again after the handshake, so a peer removed in the meantime is refused. Lifecycle, trust and shutdown operations share the backend lock.

The backend sends a changed device name, receive directory or receive limit to the running receiver as a `configure` command, so no restart is needed. A transfer keeps the directory that was set when its session began. If the command cannot be sent, the backend tries again after five seconds.

### Admission limits

A connection has 10 seconds to complete the mutual TLS handshake and send the session header. Partial traffic does not extend this deadline. Until then it counts against a separate limit of 16 connections, at most 4 from one address, and cannot occupy one of the 4 transfer slots. When the limit is reached, the oldest waiting connection of the address with the most connections is closed in favor of the new one. An address with 30 failed attempts within 60 seconds is refused until that window ends, and a successful authentication clears its count. Further connections wait in the operating system's bounded queue.

An authenticated peer takes a transfer slot. If all 4 are in use, its connection is closed.

## Request notifications

The desktop shows a system notification when a transfer, a pairing request, a request for files or the question about a speed test arrives while its window is minimized or unfocused. The text is fixed and contains no file or device name. Clicking it opens the window and focuses the request. The notification has no action that answers the request. It is withdrawn when the request is answered or expires, when the window gains focus and when the `notifications` setting is turned off.

Windows uses toast notifications, macOS the UserNotifications framework and Linux the `org.freedesktop.Notifications` service. The settings page shows a note if the system blocks them. Windows needs the Start menu shortcut that the installer creates, and macOS needs the application bundle. A Wayland compositor may highlight the window instead of raising it.

## LAN discovery

The backend owns a separate Rust discovery process while automatic discovery is enabled. It announces the device name, public identity fingerprint, file receiver availability and incoming pairing availability on IPv4 multicast group `239.255.79.88:7880` every five seconds. It sends both the capability-bearing `ONX6_DEVICE` format and the compatible `ONX5_DEVICE` format. Multicast traffic uses a one-hop TTL. The worker rechecks active IPv4 interfaces every five seconds and listens for immediate refresh queries. Manual refresh also probes the legacy UDP port 7879, which older applications listen on while their receiver is running.

The backend publishes observations through the existing WebSocket snapshot. It retains up to 256 fingerprint and address combinations and expires each address 16 seconds after its most recent announcement. The source IP comes from the datagram and the advertised capabilities are claims. Disabling automatic discovery or closing the backend closes its worker's ownership pipe.

## Interactive pairing

The Python backend runs a dedicated pairing listener on TCP 7881 when incoming pairing is enabled. It is independent of the Rust file receiver on TCP 7878 and the loopback administrative API. The desktop uses its authenticated local IPC path for pairing actions and the incoming code. The receiver builds its trust configuration from the saved peer records for each new TLS connection. Existing TLS connections retain their established trust for the duration of the session. See the [LAN pairing protocol](pairing.md) for wire and storage details.

## History API and live state

The authenticated `GET /api/history` endpoint retains the `items`, `total`, `limit` and `offset` response and the 50-record default. It accepts `limit` from 1 to 200, a nonnegative `offset`, `search` up to 128 characters, `direction=send|receive`, `status=active|completed|failed|interrupted|cancelled|paused`, `peer`, `mode=file|folder|update`, the local days `first` and `last`, `sort=date|size|name|device|duration` and `order=desc|asc`. Filtering, sorting and paging happen in SQLite. SQLite reads the total and the page in one transaction. The index on `(started_at DESC, id DESC)` preserves a deterministic order for equal timestamps in either direction.

A resumed transfer replaces the record of its earlier attempt and adds the network bytes, the active time and the number of that attempt to its own. One transfer therefore stays one record, and data that crossed the network twice is counted twice in `network_bytes` but once in `total_bytes`.

`GET /api/history/{id}/source` tells whether a sent file or folder still exists. A file counts as unchanged if its size and modification time are the same. For a folder the answer stays open, because only a new scan could tell. `DELETE /api/history/{id}` deletes a finished record and never touches files. `POST /api/history/export` writes the matching records to a CSV or JSON file that the user has chosen in the save dialog. The file replaces an existing one only when it is complete. The fields are a fixed list without fingerprints and resume keys.

`GET /api/statistics` aggregates the finished records of `today`, `week`, `month`, `all` or a `custom` range in SQLite. It returns totals, a series by hour, day or month and one row per device. The interface asks again only when `history_revision` changes, never on progress. The [usage guide](usage.md#statistics) defines the numbers. Values that older versions did not record are `null`, and `unmeasured` counts such records.

`PUT /api/settings` persists the configuration and returns the saved `settings`. The receiver applies them on its own. `POST /api/server/restart` starts a receiver that has stopped or failed. It returns 202 when the new process is accepted and 409 if the receiver is already running. The next state updates report when the receiver is listening.

Live state and the current transfer list retain all active and paused transfers, queued tasks, pending requests and running jobs plus 64 committed terminal transfers and 32 finished jobs. The job limit reserves the most recent finished receiver and discovery entries if present. Terminal database writes retry while the backend is running. During a persistent storage failure, the affected watcher waits for SQLite before consuming further events. Successfully committed terminal records increment `history_revision` in the existing WebSocket state message. SQLite retains the full history across restarts.

## Snapshot measurement

This measurement was recorded during the previous history implementation work.

The table shows UTF-8 bytes for the serialized `state_updated` message, including the envelope, using the same synthetic single-file sessions with one finished job per transfer. The measurement excludes WebSocket framing and compression.

| Finished transfers | Previous bytes | Current bytes |
| ---: | ---: | ---: |
| 100 | 88,118 | 45,977 |
| 1,000 | 882,818 | 46,202 |
| 6,000 | 5,317,818 | 46,426 |

In a temporary 6,000-record database, the median deep-page query at offset 5,900 went from 15.6 ms to 4.2 ms across 31 reads after replacing the timestamp-only index. SQLite no longer reports a temporary sort for equal timestamps. The combined name and status filter took about 18 ms on the same dataset.
