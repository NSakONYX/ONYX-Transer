# Desktop architecture

See the [component diagram](../README.md#architecture) for the application boundaries.

## Desktop communication and lifecycle

React uses named Tauri IPC commands. Rust supervises the Python child, verifies its stdout readiness announcement with an authenticated REST request, then subscribes to the existing WebSocket stream. The managed backend binds an OS-assigned port on `127.0.0.1`. Rust supplies a fresh token through `ONYX_API_TOKEN` and uses it for the Bearer header and the WebSocket subprotocol handshake. The token stays outside the WebView. The REST client bypasses proxies and rejects redirects.

The WebSocket client reconnects with bounded backoff. React applies versioned snapshots and clears live data during disconnection. A notice above every page reports startup, a lost connection or a failure, and offers **Restart backend** after a failure. A working connection shows no status there. **Settings → About** always shows the state of the backend and of the file receiver.

During normal exit, the backend asks the engine to stop accepting work. If the receiver has a connection or a transfer is in progress, the desktop prompts before interrupting it. Closing the ownership pipe also stops Python if Tauri disappears. The engine already exits when it loses its Python owner's pipe. Tauri waits for cleanup and terminates its own child if the timeout expires.

If startup fails in development, check the selected interpreter, its dependencies, and the profile path. End the other backend normally or select a different profile if the lock is held. Use **Restart backend** after a failed startup or an unexpected exit. A receiver failure can also indicate a missing engine executable or a conflict on TCP 7878. The standalone backend remains available with `python -m backend.main` on loopback port 8000.

Development builds can use an absolute `ONYX_BACKEND_EXECUTABLE` for testing the managed backend. The installed desktop locates the packaged backend relative to Tauri's resource directory. The backend resolves the engine beside its own executable.

## Folder transfers

A folder uses an `ONB6` session, which the engine negotiates through the TLS application protocol `onyx-folders/1`. A sender that finds no folder support on the other device stops before it sends anything.

The sender scans the folder and builds a manifest with the path, size and modification time of every entry. The receiver compares it with the digest from the offer, applies the same name and path rules as the sender, checks the free disk space and then asks the user once. File contents follow as one stream without an archive. Every file ends with its SHA-256 digest. The sender compares each source file with the manifest before and after reading it.

The receiver puts the folder together in a private `.onyx-*.part` directory inside the receive directory. It creates every file and directory itself, never opens links there and refuses a folder with names that the disk treats as equal. Another thread makes the files durable and then saves the progress in the resume store. At the end the receiver reads everything again, compares it with the saved digests and moves the folder to its name in one step that cannot replace an existing entry.

The resume store treats a folder as one transfer with the usual limits, locks, receipts and expiry. Its state is bound to the peer's certificate fingerprint, the transfer ID and the manifest digest. When a transfer is resumed, the receiver checks the complete files and the saved part of the next one, and continues at the first file that is missing or damaged. If the final confirmation is lost, the receipt answers the next attempt without another copy.

Deleting the data of a large folder can take longer than the API waits. `resume-discard` therefore only marks it, and the backend runs the engine's `resume-clean` command in the background after a discard, at startup and every 15 minutes.

`POST /api/transfers/send` accepts `files` and `folders`. It creates one task for the files and one for every folder. Tasks above the session limit wait in the [queue](#transfer-queue). Transfers, requests, partial transfers and history records of a folder carry `file_count`, and those with progress `files_done`. Both are `null` for a file.

## File sets and names

A sender of files offers the application protocols `onyx-receipts/1` and `onyx-files/1`. A receiver that knows `onyx-files/1` selects it. Older receivers select `onyx-receipts/1` and get an unchanged `ONB5` session with a request for every file.

With `onyx-files/1`, two or more files use an `ONB7` session. The sender first transmits a list in the format of a folder manifest that contains only files. The receiver checks the names and the number of files, asks the user once and makes sure that every name is free. Each file then follows exactly as in an `ONB5` session, with its own checksum, resume entry, receipt and history record, but without another question. The receiver refuses a file whose name or size differs from the accepted list. Single files and resumed transfers use `ONB5`. The formats of `ONB4`, `ONB5` and `ONB6` have not changed.

File names follow the rules for the name of a folder on connections with `onyx-files/1`. Both sides apply the stricter rules of older versions on all other connections. The sender checks this before it sends the session header.

## Pausing

Only the sender can resume a transfer, so only the sender can pause one. `POST /api/sessions/{id}/pause` is available once a session has `can_pause`. The engine stops at the next chunk, ends the TLS connection with a `close_notify` alert and waits up to 30 seconds until the receiver has read the data on the way and closed the connection. The receiver saves a checkpoint as after any interruption. The alert, which only the authenticated sender can produce, tells it that this was a pause. Neither the wire formats nor the resume entries have changed. An older receiver reports a pause as an interruption, and the transfer can be resumed all the same.

Both sides emit `transfer_paused`, and `session_finished` carries `paused`. A pause that arrives after the last byte loses against the completion. `Cancel` works during a pause and removes the saved data as before. Resuming uses the existing resume protocol with a new approval, the comparison of the saved prefix and the final SHA-256 check.

A paused transfer has the status `paused` in the live state and in the history. The next start of the application shows it again if its resume entry still exists and otherwise marks it as `interrupted`. The record is replaced when the transfer continues. Files of an `ONB7` session that had not started become a paused task in the queue. Its `resume_key` names the paused file, and resuming that file releases the task.

## Transfer queue

`TransferQueue` in the backend holds the outgoing tasks that have no session yet. The state messages list them in `queue` with their `state`, `position` and the reason for `waiting`, which is `session` or `device`. The queue wakes when a process ends, the settings change or discovery reports a device. It starts tasks in order and skips those whose device is not available. `DELETE /api/queue/{id}` removes a task, and `POST /api/queue/{id}/resume` releases a paused one.

The `queue` table in SQLite contains only tasks that have not started. A task is deleted there before its engine process starts, so a crash can never send it twice. It returns to the queue only if the engine reports that the connection could not be opened (`connect`) or was closed before the receiver answered the session header (`busy`). Nothing has been offered to the receiver in either case. All tasks for that device then wait until discovery reports it again, 15 seconds later at the earliest if it was busy. The third failed connection attempt of a task is final. A transfer that the user starts while a session is free reports its failure directly.

Removing trust stays refused while transfers are being sent. Otherwise it also removes the queued tasks of the device and records them as failed. A queued task never bypasses the approval of the receiver or the certificate check.

## Bandwidth limits

`send_limit` and `receive_limit` in the settings are whole MiB/s or `null`. The backend passes the limit of its direction to every engine process at the start and sends changes with the `configure` command.

The engine applies the limit in the transport below TLS, so it covers all protocol versions and the encryption overhead. Each outgoing session is a process of its own. The sessions therefore share a schedule, a small locked file in the resume directory that holds the time when the next bytes may pass. A session reserves a slice of 50 milliseconds, sleeps until it begins and transfers the bytes that the limit allows for it. Slices are taken in turn, which gives parallel transfers equal shares. Unused time is not saved up. Without a limit the engine never opens the file.

The sleep happens before a read or write starts its timeout, and cancelling or pausing ends it at once. A receiver that reads slowly slows the sender down through TCP. The minimum of 1 MiB/s keeps four parallel transfers well within the timeouts.

## Receive location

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

The desktop shows a system notification when a transfer or pairing request arrives while its window is minimized or unfocused. The text is fixed and contains no file or device name. Clicking it opens the window and focuses the request. The notification has no action that answers the request. It is withdrawn when the request is answered or expires, when the window gains focus and when the `notifications` setting is turned off.

Windows uses toast notifications, macOS the UserNotifications framework and Linux the `org.freedesktop.Notifications` service. The settings page shows a note if the system blocks them. Windows needs the Start menu shortcut that the installer creates, and macOS needs the application bundle. A Wayland compositor may highlight the window instead of raising it.

## LAN discovery

The backend owns a separate Rust discovery process while automatic discovery is enabled. It announces the device name, public identity fingerprint, file receiver availability and incoming pairing availability on IPv4 multicast group `239.255.79.88:7880` every five seconds. It sends both the capability-bearing `ONX6_DEVICE` format and the compatible `ONX5_DEVICE` format. Multicast traffic uses a one-hop TTL. The worker rechecks active IPv4 interfaces every five seconds and listens for immediate refresh queries. Manual refresh also probes the legacy UDP port 7879, which older applications listen on while their receiver is running.

The backend publishes observations through the existing WebSocket snapshot. It retains up to 256 fingerprint and address combinations and expires each address 16 seconds after its most recent announcement. The source IP comes from the datagram and the advertised capabilities are claims. Disabling automatic discovery or closing the backend closes its worker's ownership pipe.

## Interactive pairing

The Python backend runs a dedicated pairing listener on TCP 7881 when incoming pairing is enabled. It is independent of the Rust file receiver on TCP 7878 and the loopback administrative API. The desktop uses its authenticated local IPC path for pairing actions and the incoming code. The receiver builds its trust configuration from the saved peer records for each new TLS connection. Existing TLS connections retain their established trust for the duration of the session. See the [LAN pairing protocol](pairing.md) for wire and storage details.

## History API and live state

The authenticated `GET /api/history` endpoint retains the `items`, `total`, `limit` and `offset` response and the 50-record default. It accepts `limit` from 1 to 200, a nonnegative `offset`, `search` up to 128 characters, `direction=send|receive`, `status=active|completed|failed|interrupted|cancelled|paused` and `order=desc|asc`. SQLite reads the total and the page in one transaction. The index on `(started_at DESC, id DESC)` preserves a deterministic order for equal timestamps in either direction.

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
