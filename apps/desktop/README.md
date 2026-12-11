# HomeLibrary Linux Desktop (E4.1)

A local Tauri 2 + Svelte 5/TypeScript/Vite application using the existing core Runtime. No mock catalog, no web backend. First slice: native TXT file picker, paginated catalog, filter loaded books, verified text read and local UTF-8 byte checkpoint saved on each page navigation with expected revision. No automatic history publishing or LAN setup yet. Sidebar unavailable features are explicitly disabled.

Development: install Rust stable and Node 22 (>=22.12), Linux Tauri prerequisites (WebKitGTK 4.1, GTK3, AppIndicator, librsvg and build tools; see https://v2.tauri.app/start/prerequisites/). On Arch Linux use webkit2gtk-4.1, base-devel, curl, wget, file, openssl, appmenu-gtk-module, libappindicator-gtk3, librsvg, patchelf; consult Tauri prerequisites for current distro packages.

```sh
cd apps/desktop
npm install # npm ci once lock is committed
npm run check
npm test
npm run tauri dev
npm run tauri build -- --no-bundle
```

The desktop crate is separate from the core workspace to avoid GTK/WebKit dependencies on CLI/headless. The native app uses the OS app-data directory under identifier ru.vernoda.homelibrary, subdirectory library. Do not copy a live SQLite data root. The root lock prevents concurrent CLI/desktop ownership. No arbitrary path passed from JS to Rust; native picker selects TXT. Book text is rendered as escaped text, not HTML. No shell/fs plugin permission or exposed local HTTP port. CSP restricts web content. Core errors surfaced; startup error currently stderr. Local checkpoint is page-start position, not reading coverage/time. Page size 2400 Unicode code points; exact stored UTF-8 boundary preserved (including EOF), font/layout improvements later. Catalog filtering is over loaded pages only. Generic media, signed history, device enrollment/sync UI, settings, EPUB/FB2/PDF readers and audio player remain upcoming. G4 not closed. Initial CI resolves separate npm/Rust lockfiles; review and commit them before accepting reproducible desktop build. No package installer yet.

## E4.2 local media

Generic import supports EPUB/FB2/PDF and audio files offline, independent of enrollment. Non-TXT text formats are stored but not rendered yet. Native GStreamer file-only decode pipeline uses system codecs (Arch: gstreamer, gst-plugins-base, gst-plugins-good, gst-libav, plus appropriate audio output plugins). One player, play/pause/seek ±15 seconds, scrubber and local millisecond checkpoint, polled every 2.5 seconds while UI is active and saved on pause/switch/shutdown. No WebView asset protocol or local HTTP server. Actual codec/output support must be verified on Linux; CI WAV decode uses fakesink. Shared signed asset linkage, EPUB/FB2/PDF readers, playlist/MPRIS and synced audio history remain open. Portable backup refuses generic media roots until supported.

## E4.4 PDF and continue

Install Poppler command line tools (Arch: poppler; Debian/Ubuntu: poppler-utils). PDF opens from verified CAS, renders one page via /usr/bin/pdfinfo and /usr/bin/pdftoppm, no PDF document embedded in WebView. Local PDF position survives restart. Plain raster preview (up to 1600 px longest side), page navigation, no selectable text, annotations, password prompt, zoom or search yet. PDF <=256 MiB / 10000 pages, 30 sec child timeout per command, output size checks; not an OS sandbox. Keep Poppler updated. Home Continue remembers up to 12 recently opened items in local WebView storage; actual checkpoints remain in core, this is local navigation history, not synced or proof of coverage. Remove entries without deleting books.

## E4.5b manual LAN controls

Advanced already-enrolled nodes only. In Devices, independently verify library/epoch/authority UUID and authority public key, then select the native local Ed25519 seed file (32 raw bytes, owner-only permissions). Existing committed enrollment must match the local origin, device UUID and key. To receive connections select explicit concrete local IP:port, DER leaf certificate and PKCS#8 DER private key; default loopback. To synchronize select another enrolled device, explicit remote IP:port, certificate DNS/IP name, trusted DER CA and interval; optional file pull. No automatic discovery, public CA fallback, secret IPC, saved credential configuration, or autostart. Stop services before Runtime shutdown. Native key files must be provisioned separately; owner genesis/pairing and shared local import/publication UI are not yet implemented. Status is actual listener/task state and last pass receipts, not proof of complete synchronized library. Files may resume on the next pass. Polling while Devices open, service continues until explicitly stopped or app exits.

## E4.5c pairing wizard

On the main device, open Devices and create owner keys. On an empty second library paste the public invitation and compare the full SHA-256 fingerprint independently with the owner. Return the public signed request and compare its fingerprint on both screens. Owner approves and returns the signed grant; guest joins. Load saved keys on both devices, then configure the existing LAN TLS listener/endpoint. Maximum two nodes in this bootstrap. Native private pairing bundle lives in the OS application data directory, owner-only mode 0600, not encrypted. Preserve it securely along with library data; no reset, rotation or recovery wizard yet. TLS certificate files remain separately provisioned. Do not send private files. Existing local imports are not yet published automatically.


## E4.6b automatic TLS

Install OpenSSL (`/usr/bin/openssl`, Arch/Debian package `openssl`). After enrollment, load saved device keys, generate/show the public TLS code and start the listener on an explicit local IP:port. On the other device, select the enrolled peer and paste its public TLS code; enter IP:port and start synchronization. The code is signed by the enrolled device, and Rust verifies its scope, member key and expected peer before establishing TLS. The certificate name is derived from the UUID, so changing the LAN IP does not require a certificate change. Private leaf key is stored in a native mode-0600 bundle; CA key is temporary. Leaf validity is 365 days; renewal/rotation is not implemented. Manual DER mode remains available. No discovery, background startup or peer-code persistence yet.


## E4.6c TXT files and bookmarks

In Devices > Shared library, select a TXT book to publish, enable incoming file sync on the peer, refresh shared catalog, and attach the downloaded book. The original TXT reader and local checkpoints are reused. For an attached/published TXT, click Share position to publish the current local saved checkpoint; after LAN sync open Device bookmarks and explicitly apply the desired position. Local revision checks prevent applying a stale observation. This records a bookmark, not reading coverage. Other formats still have local-only positions. TXT bytes are retained in both generic transfer CAS and legacy reader CAS (bounded 16 MiB).


## E4.6d media positions

For EPUB, FB2, PDF and audio, enable the optional bookmark exchange in Devices > LAN sync on an updated peer. Share the saved position for an attached/published edition, allow a periodic exchange, then review Device bookmarks and explicitly apply one. The native shell checks the actual extracted-text fingerprint/UTF-8 boundary, PDF page count or decoded audio duration. Close the current audio player before applying its received position. This never automatically overwrites local progress or records reading coverage. Latest signed per-device heads are stored separately in media-bookmarks.db; portable backup is not supported for these roots. Both devices need this protocol version for the opt-in exchange. Local publication is still manual.


## E4.7a shared metadata and automatic attachment

In Devices > Shared library, open Shared details to edit the signed shared work title, author or description. If concurrent alternatives exist, review them and explicitly enter the final values. Save publishes a signed catalog patch, synchronized by ordinary LAN journal exchange. Existing local generic media can explicitly copy the resolved shared values; local revisions prevent overwriting a changed local record. TXT shared metadata is editable but the legacy physical TXT catalog retains its original title. In LAN sync enable file download and automatic attachment to add verified downloaded books/audio to the local collection. Previously downloaded files are also considered, exact retries do not reset progress. Attachment counts and failures appear in network status; return to Home/Library to refresh local pages. No automatic checkpoint publication/application yet.


## E4.7b automatic progress

After pairing, enable automatic publication in Devices > LAN sync. Only newly saved checkpoint changes for already published editions are eligible. Native worker coalesces positions, processes up to eight distinct editions each minute, and signs the actual current durable checkpoint; ordinary LAN sync sends TXT records, and optional bookmark exchange sends other formats. Receiving never automatically changes local progress. Session-only opt-in, disabled after restart. Disabling or closing discards queued but unprocessed publication intents; local positions remain durable, an in-flight signature may finish. Manual Share position remains available for an immediate publication or an older saved position. Counters/errors are visible in Devices. No persistent queue or automatic final flush.

## Android E5.1

Same Tauri package and Svelte UI, native mobile entry point and app-private Runtime. Offline TXT/EPUB/FB2 import through Android document picker, catalog, reader, saved checkpoints and generic metadata. PDF/audio/network/pairing are not registered on Android yet; capabilities gate them. See [E5.1 build and limitations](../../docs/e5.md). Android build is not confirmed until the APK CI succeeds; real device/SAF/lifecycle tests remain required.
