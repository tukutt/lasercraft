# Local identity transport foundation

`app/src/transport.rs` provides one synchronous, short-lived identity exchange. `exchange_identity_local` remains restricted to an explicit **loopback** TLS/WebSocket endpoint. The separately named `qualify_identity_once` accepts only an explicitly configured literal IP endpoint for an experimental one-shot identity check. Both call `identity::start_identity`, send that fixed binary request once, and wait for the matching response. Neither exposes a generic device-command sender or connects to the GUI, ordinary CLI, or MCP adapters.

The caller supplies the socket address, TLS server name, exact SHA-256 pin of that endpoint's DER leaf certificate, opaque session ID, and full `Origin` value. The transport constructs `/websocket?function=instruction&id=<percent-encoded session ID>`, uses TLS with a pin verifier, and delegates TLS 1.2 and 1.3 handshake-signature verification to rustls's supported algorithms. Exact-leaf pinning intentionally replaces ordinary root/hostname, certificate-date and OCSP checks for this narrow endpoint; it does **not** waive proof of the private key. There is no accept-all or unpinned fallback.

The caller also supplies connect, socket I/O, and overall deadlines. An overall watchdog closes the socket at its deadline, even if a peer keeps a blocking read active. Incoming WebSocket messages are limited to 65,545 bytes (ten envelope bytes plus a 16-bit body); text and malformed binary messages fail. Up to 32 unsolicited binary events or control messages may precede the matching identity response. Tungstenite may answer an incoming WebSocket Ping with a protocol Pong; that is not another identity application request. A disconnect, timeout, invalid response, or device error ends the one-shot exchange. No retry occurs.

The qualification entry point derives TLS and HTTP authority from its literal IP, requires a caller-supplied UUIDv4 session ID and the observed `atomm://renderer` Origin, rejects an all-zero pin, and caps each deadline at eight seconds. These checks run before opening a socket. It does not perform DNS lookup, parity/account or cloud setup, runtime queries, startup POSTs, retries, or fallback commands. The observed shared-worker session key uses a fresh UUIDv4 for a new independent connection; the operator supplies that value rather than letting the transport invent one. Success, refusal and timeout are all experimental outcomes. Local fake TLS/WebSocket server tests exercise the contract; they do not establish real-device compatibility or safety.

The separate Unix verification tool `verification/src/qualification/identity_qualification.rs` reads one private JSON configuration file (regular file, permission bits no broader than `0600`, at most 16 KiB). It requires `ip` as a literal address, `port`, a 64-character hex `leaf_sha256`, `origin`, `session_id`, and `connect_timeout_ms`, `io_timeout_ms`, `overall_timeout_ms`. It derives the current Unix-millisecond timestamp and uses one transaction ID. The optional absolute `raw_output_path` is preflighted by creating a private temporary file **before** networking; a matching or nonzero-code device reply is written there and atomically linked to a new `0600` destination without overwriting an existing path. The temporary file is removed on failure or timeout. Standard output contains only a JSON outcome, machine type and firmware when successful, and a raw-output saved/failed status. A storage failure does not hide a successful or device-error network outcome. Errors and storage warnings are category-only on standard error. No device address, session ID, certificate pin, serial, or raw reply is printed.

Example shape, with placeholders that must be replaced in a private file:

```json
{
  "ip": "192.0.2.1",
  "port": 28900,
  "leaf_sha256": "<64 hexadecimal characters from the chosen endpoint leaf certificate>",
  "origin": "atomm://renderer",
  "session_id": "<fresh UUIDv4 for this independent session>",
  "connect_timeout_ms": 2000,
  "io_timeout_ms": 2000,
  "overall_timeout_ms": 8000,
  "raw_output_path": "/absolute/private/path/identity-response.json"
}
```

Run it only with an owned, explicitly configured endpoint: `cargo run -p lasercraft-verification --bin identity_qualification -- /absolute/private/path/config.json`. Omit `raw_output_path` to retain no full reply. A GUI or routine adapter must not invoke this qualification path implicitly.

Library/API references: [rustls certificate-verifier contract](https://docs.rs/rustls/0.23.45/rustls/client/danger/trait.ServerCertVerifier.html), [rustls TLS 1.2 signature verifier](https://docs.rs/rustls/0.23.45/rustls/crypto/fn.verify_tls12_signature.html), and [Tungstenite WebSocket limits](https://docs.rs/tungstenite/0.30.0/tungstenite/protocol/struct.WebSocketConfig.html).

## Offline paired upload qualification

`transport::upload_session::upload_synthetic_guest_local` composes the upload
reducer, pinned instruction/file pair and pending-write owner against loopback
fake peers. It admits only the explicit synthetic guest profile with empty
returned token, verifies fresh expected identity before opening the file role,
and keeps the instruction role for abort acknowledgement when cancelling file
work. Cancellation is latched before file setup and can interrupt its handshake.
Reducer retirement discards pending writes before further socket work.

Completion is explicitly transfer-only or configuration acknowledgement. Neither
means machine readiness, physical start or successful cutting. No ambiguous
operation is retried. Bounded framing and a whole-call watchdog limit peer work;
the conservative 25 ms per-I/O-call watchdog may retire slow peers. Errors retain
uncertain outcomes rather than implying a remote stop. Fake TLS tests reconstruct
and inspect an actual ZIP with an independent bulk-frame parser. This is offline
qualification, not a production GUI/CLI/MCP upload path: file heartbeat behavior,
real admission and physical lifecycle still require further evidence.

## Discovered physical devices — 24 October 2026

The normal device picker supports M1 Ultra first-use enrollment. The 20 W
(head code 3 or 16) and 10 W (head code 15) modules are supported alike: Studio
1.9.36 uses one G-code, one set of offsets and one set of limits for both. A job
runs only while the module read at connection is still fitted. Discovery does not report the
module, so its power is read from the device at each connection and then pinned
for that connection. The laser last read is remembered with the machine and only
chooses the settings proposed, also with the machine off; a connection without a
laser leaves it as it was. A remembered machine is its certificate, not its
address: seen at another one, by **IP connection** or typed in My machine, it
keeps its record and needs no new review. An address typed there waits beside
the old one. Each connection first observes the certificate at the waiting
address, sends nothing if it is not the machine's, and then uses the old one;
the record moves once the machine is connected at the new one. The head is read right after the identity: with the
multi-function carriage (code 29) a second request names its tool, and the
connection is pinned to no laser. The machine measures, homes an axis and takes
seconds to answer that request, so it is only sent to an idle machine, when a
person connects, chooses **Read the blade again**, confirms a tool or sends a cut,
and never by a repeated read. An answer without a known tool leaves the connection
up with the reason in `blade_unread`, and one line on standard error. Laser jobs, laser frames, marking and automatic
Distance are then refused with `laser_module_required`; Home and movement stay
available. A sheet made with the cutting or the rotary blade is framed and cut
with the carriage. A frame needs only the carriage, locked and without a fault:
its program never moves the blade's height. For a cut, its position, height and angle are read
(`crossred_Offset`, `drivingCut`, points 1, 3 and 4) when the job is prepared,
and the head, the carriage's tool and the baseplate are read again before
anything is sent. The blade comes first, since the machine moves for it; the
other checks follow once it is idle again. Another tool is refused with
`cutting_blade_not_fitted` or `rotary_blade_not_fitted`, an unnamed one with
`blade_not_read`. Frames and marking also read the head again before
they start. UDP
names, serials and firmware remain unverified metadata. Selecting a new physical
endpoint performs a bounded TLS certificate observation (3-second connect/I/O,
5-second overall deadline) whose verifier deliberately rejects the certificate:
it cannot complete TLS or send WebSocket/application data. The native review
shows the endpoint and observed SHA-256 fingerprint; **Trust and connect** accepts
an opaque, single-use 60-second review ticket bound to discovery generation and
connection epoch. No caller can replace the ticket's endpoint or pin.

The device window's **Device library** lists these records, whether or not the
machine is on, with the name last seen on the network, the last laser and the
address. Connecting from it is an ordinary connection to a trusted machine: same
certificate and identity checks, so being listed admits nothing. An address can
be typed there for any of them, under the rule above. Removing a machine deletes
its record, so that connecting it again needs a review; it is refused while that
machine is connected and while the end of a job sent to it is unknown. The
library is for the window only: no command, MCP tool or log carries it.

Acceptance configures the existing fixed-credential guest profile and opens a
new, exactly pinned connection. Its normal TLS signature and model/power/firmware
checks remain mandatory. Discovery serials are not authenticated identity fields.
After successful admission, guest trust is saved in the application SQLite store.
A bounded list of at most 16 endpoints retains certificate pin, timezone and
expected model/power/firmware; no credentials or operation authority are stored.
An immediate transaction reads, validates and updates the list, preserving pins
even across concurrent app sessions. The last selected device is restored on
ordinary startup. Synthetic runs and firmware recovery bypass this restoration.
Selecting either a matching configured endpoint or an older saved endpoint uses
its retained pin; a mismatch never silently enrolls a replacement certificate.
Unreadable storage fails closed, and failed persistence is visible as a warning.
Endpoint migration and explicit certificate replacement are not automatic.
This flow grants neither simulator authority nor physical processing admission.

Discovery rows remain visible until a new search replaces them. They represent
search results, not a live connectivity claim. Generation and connection-epoch
checks still reject obsolete selections; the actual pinned connection establishes
current availability. A new search invalidates pending certificate review.
