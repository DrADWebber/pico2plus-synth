## Task 033b: AirLift (nina-fw) commands for the Wi-Fi driver  (PLAN M8.23, REQ NET-1)

### Goal
Task 033 gave the byte frames of nina-fw, the firmware of the Fruit Jam's ESP32-C6 Wi-Fi chip. This task adds, in
`synth-core` (no_std, no heap), the **commands the Wi-Fi driver needs**: firmware version, scan, WPA2 join,
status, IP address, DNS, TCP client (socket, connect, send, available, read, close, state) and UDP (listen, write,
send, sender's address). Each `Request` writes its own frame; small functions read the values out of a complete
reply. **All the code is given below; your work is the tests**, and a script plants 25 small bugs in the given code
that your tests must catch.

### Before you start (the person handing over does this)
Task 033 is done and checked in this copy (`net/airlift.rs` exists). Then `dev/task-start.sh 033b`.

### Read first
- `crates/synth-core/src/net/airlift.rs` (task 033): `LenWidth`, `write_request`, `ReplyParser` (`count`, `param`),
  `parse`. You call them; don't change them.
- `crates/synth-core/src/net/mod.rs` (the module list you add one line to).
- Nothing else. (The sources below were read by the task writer; you don't need the web.)

### Files
- Create: `crates/synth-core/src/net/airlift_cmd.rs` (the code below, then your tests at its end in
  `#[cfg(test)] mod tests`).
- Change: `crates/synth-core/src/net/mod.rs`: add the line `pub mod airlift_cmd;` directly after the line
  `pub mod airlift;` (leave every other line as it is).
- Your report: `docs/tasks/033b-airlift-commands-done.md`.
- Don't touch: anything else (`airlift.rs` included; `dev/task-check.sh` fails on any other file), and never
  `dev/mutations/033b-airlift-cmd.tsv`.

### The commands (from the sources; they are the judge)
Sources: nina-fw `main/CommandHandler.cpp` (the handler table `commandHandlers[]` and one function per command, which
reads the request at fixed offsets and writes the reply), https://github.com/adafruit/nina-fw; CircuitPython's
`adafruit_esp32spi.py` (what it sends), https://github.com/adafruit/Adafruit_CircuitPython_ESP32SPI. Frames as in
task 033: `E0 cmd count (len bytes)… EE` + padding to 4; the reply's command has bit 7 set. "W" = 16-bit
big-endian parameter lengths, otherwise 1 byte.

| Request | cmd | request parameters | reply parameters |
|---|---|---|---|
| `FirmwareVersion` | 0x37 | none | text with a NUL after it (`"3.3.0\0"`, 6 bytes) |
| `StartScan` | 0x36 | none | 1 byte: 1 |
| `ScanResults` | 0x27 | none | one per network: its name (SSID), 0–32 bytes |
| `Join` | 0x11 | SSID (≤ 32 bytes), passphrase (≤ 64) | 1 byte: 1 (then poll `Status`) |
| `Disconnect` | 0x30 | none | 1 byte: 1 |
| `Status` | 0x20 | none | 1 byte: 0 idle, 1 no SSID, 2 scan done, 3 **connected**, 4 failed, 5 lost, 6 disconnected, 255 no module |
| `IpAddress` | 0x21 | 1 dummy byte `FF` (as CircuitPython) | 3 × 4 bytes: address, netmask, gateway |
| `Resolve` | 0x34 | host name | 1 byte: 1 found, 0 not |
| `HostAddress` | 0x35 | none | 4 bytes: the address found |
| `GetSocket` | 0x3F | none | 1 byte: a free socket, 255 = none |
| `Connect` | 0x2D | IP (4), port (2, **big-endian**), socket (1), mode (1: 0 TCP, 1 UDP) | 1 byte: 1; **no parameters at all** when it failed |
| `Send` | 0x44 W | socket, data | 2 bytes: bytes written, **little-endian** |
| `Available` | 0x2B | socket | 2 bytes: bytes waiting, **little-endian** |
| `Read` | 0x45 W | socket, max bytes (2, **little-endian**) | **W**: the data |
| `Close` | 0x2E | socket | 1 byte: 1 |
| `ClientState` | 0x2F | socket | 1 byte: 4 connected, 0 not |
| `ListenUdp` | 0x28 | port (2, big-endian), socket, mode 1; multicast: group IP (4) first, mode 3 | 1 byte: 1 ok |
| `UdpWrite` | 0x46 W | socket, data | 1 byte: 1 ok |
| `UdpSend` | 0x39 | socket | 1 byte: 1 sent |
| `Remote` | 0x3A | socket | IP (4), port (2, **big-endian**) |

IP addresses are 4 bytes in the order written (192.168.1.1 is `C0 A8 01 01`). nina-fw copies the SSID and
passphrase into 33 and 65 bytes without checking their length, and `Read` writes up to "max" bytes into its
4092-byte buffer without checking: so `Join` refuses longer names, and `Read` asks for at most `MAX_READ` (4086)
bytes (6 + 4086 = 4092).

### Behaviour (what the given code does; your tests check it)
1. `Request::write(buf)` writes the frame as in the table (the length of `write_request` in task 033), `None` when
   it doesn't fit, and for `Join` with an SSID over 32 or a passphrase over 64 bytes.
2. `Read { max }` sends `min(max, 4086)`, little-endian. `ListenUdp` with `multicast: None` sends 3 parameters and
   mode 1; with `Some(group)` 4 parameters (the group first) and mode 3.
3. `cmd()` is the command number; `reply_width()` is `LenWidth::Word` for `Read` only.
4. `reply_ok`: no parameters → `Some(false)`; one 1-byte parameter → `Some(byte == 1)`; anything else → `None`.
   `reply_u8`/`reply_u16`: exactly one parameter of 1 / 2 bytes (u16 little-endian), else `None`. `reply_ip(r, i)`:
   parameter `i` if it is 4 bytes. `reply_remote`: exactly 2 parameters, 4 + 2 bytes, the port big-endian.
   `reply_version`: parameter 0 up to its first NUL, as UTF-8.

### The code (use it as given: `dev/mutations/033b-airlift-cmd.tsv` finds its lines by their exact text)
Copy each block into its file, then run `cargo fmt --all` (it should change nothing).

#### `crates/synth-core/src/net/airlift_cmd.rs` (then your `mod tests` after it)

```rust
//! The nina-fw ("AirLift") commands the Wi-Fi driver needs (PLAN M8.23, REQ NET-1), on top of `airlift`'s frames:
//! a `Request` writes its own frame, and the `reply_*` functions read a complete reply (`airlift::parse`). Numbers
//! and layouts from nina-fw's `main/CommandHandler.cpp` (the judge) and CircuitPython's `adafruit_esp32spi`.

use super::airlift::{LenWidth, ReplyParser, write_request};

pub const SET_PASSPHRASE: u8 = 0x11;
pub const GET_CONN_STATUS: u8 = 0x20;
pub const GET_IPADDR: u8 = 0x21;
pub const SCAN_NETWORKS: u8 = 0x27;
pub const START_SERVER_TCP: u8 = 0x28;
pub const AVAIL_DATA_TCP: u8 = 0x2B;
pub const START_CLIENT_TCP: u8 = 0x2D;
pub const STOP_CLIENT_TCP: u8 = 0x2E;
pub const GET_CLIENT_STATE_TCP: u8 = 0x2F;
pub const DISCONNECT: u8 = 0x30;
pub const REQ_HOST_BY_NAME: u8 = 0x34;
pub const GET_HOST_BY_NAME: u8 = 0x35;
pub const START_SCAN_NETWORKS: u8 = 0x36;
pub const GET_FW_VERSION: u8 = 0x37;
pub const SEND_UDP_DATA: u8 = 0x39;
pub const GET_REMOTE_DATA: u8 = 0x3A;
pub const GET_SOCKET: u8 = 0x3F;
pub const SEND_DATA_TCP: u8 = 0x44;
pub const GET_DATABUF_TCP: u8 = 0x45;
pub const INSERT_DATABUF: u8 = 0x46;

/// `GET_CONN_STATUS` answers (Arduino's `wl_status_t`).
pub const WL_IDLE_STATUS: u8 = 0;
pub const WL_NO_SSID_AVAIL: u8 = 1;
pub const WL_SCAN_COMPLETED: u8 = 2;
pub const WL_CONNECTED: u8 = 3;
pub const WL_CONNECT_FAILED: u8 = 4;
pub const WL_CONNECTION_LOST: u8 = 5;
pub const WL_DISCONNECTED: u8 = 6;
pub const WL_NO_MODULE: u8 = 255;
/// `GET_CLIENT_STATE_TCP` answers: connected, or not.
pub const SOCKET_CLOSED: u8 = 0;
pub const SOCKET_ESTABLISHED: u8 = 4;
/// `GET_SOCKET`'s answer when every socket is in use.
pub const NO_SOCKET: u8 = 255;

/// nina-fw copies the network name into 33 bytes and the passphrase into 65 (with their NULs) without checking.
pub const MAX_SSID: usize = 32;
pub const MAX_PASSPHRASE: usize = 64;
/// The most bytes one `Read` asks for: its reply (6 bytes + data, padded to 4) must fit nina-fw's 4092-byte buffer,
/// which nina-fw doesn't check either.
pub const MAX_READ: u16 = 4086;

/// What `Connect` opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Tcp = 0,
    /// The destination of the datagrams `UdpWrite` and `UdpSend` send.
    Udp = 1,
}

/// One command, with its parameters.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request<'a> {
    /// The firmware's version (`reply_version`).
    FirmwareVersion,
    /// Starts a scan (`reply_ok`).
    StartScan,
    /// The networks found: one parameter per network name (`ReplyParser::param`).
    ScanResults,
    /// Joins a WPA2 network (`reply_ok`); then poll `Status`.
    Join { ssid: &'a [u8], passphrase: &'a [u8] },
    /// Leaves the network (`reply_ok`).
    Disconnect,
    /// The connection status, a `WL_*` value (`reply_u8`).
    Status,
    /// Our address, netmask and gateway (`reply_ip` 0, 1, 2).
    IpAddress,
    /// Looks a host name up (`reply_ok`); then `HostAddress`.
    Resolve(&'a [u8]),
    /// The address found by `Resolve` (`reply_ip` 0).
    HostAddress,
    /// A free socket number, or `NO_SOCKET` (`reply_u8`).
    GetSocket,
    /// Opens a socket to `ip:port` (`reply_ok`).
    Connect {
        socket: u8,
        ip: [u8; 4],
        port: u16,
        mode: Mode,
    },
    /// Sends TCP data (`reply_u16`: the bytes written).
    Send { socket: u8, data: &'a [u8] },
    /// The bytes waiting to be read (`reply_u16`).
    Available { socket: u8 },
    /// Reads at most `max` bytes (cut to `MAX_READ`); the reply's parameter 0 is the data, with a 16-bit length.
    Read { socket: u8, max: u16 },
    /// Closes the socket (`reply_ok`).
    Close { socket: u8 },
    /// `SOCKET_ESTABLISHED` or `SOCKET_CLOSED` (`reply_u8`).
    ClientState { socket: u8 },
    /// Receives UDP on `port`, or on `port` of the multicast group (`reply_ok`).
    ListenUdp {
        socket: u8,
        port: u16,
        multicast: Option<[u8; 4]>,
    },
    /// Adds data to the datagram being built (`reply_ok`).
    UdpWrite { socket: u8, data: &'a [u8] },
    /// Sends the datagram (`reply_ok`).
    UdpSend { socket: u8 },
    /// Where the last datagram came from (`reply_remote`).
    Remote { socket: u8 },
}

impl Request<'_> {
    /// The command number.
    pub fn cmd(&self) -> u8 {
        match self {
            Request::FirmwareVersion => GET_FW_VERSION,
            Request::StartScan => START_SCAN_NETWORKS,
            Request::ScanResults => SCAN_NETWORKS,
            Request::Join { .. } => SET_PASSPHRASE,
            Request::Disconnect => DISCONNECT,
            Request::Status => GET_CONN_STATUS,
            Request::IpAddress => GET_IPADDR,
            Request::Resolve(_) => REQ_HOST_BY_NAME,
            Request::HostAddress => GET_HOST_BY_NAME,
            Request::GetSocket => GET_SOCKET,
            Request::Connect { .. } => START_CLIENT_TCP,
            Request::Send { .. } => SEND_DATA_TCP,
            Request::Available { .. } => AVAIL_DATA_TCP,
            Request::Read { .. } => GET_DATABUF_TCP,
            Request::Close { .. } => STOP_CLIENT_TCP,
            Request::ClientState { .. } => GET_CLIENT_STATE_TCP,
            Request::ListenUdp { .. } => START_SERVER_TCP,
            Request::UdpWrite { .. } => INSERT_DATABUF,
            Request::UdpSend { .. } => SEND_UDP_DATA,
            Request::Remote { .. } => GET_REMOTE_DATA,
        }
    }

    /// The length width of the reply's parameters (for `airlift::parse`): 16-bit only for `Read`.
    pub fn reply_width(&self) -> LenWidth {
        match self {
            Request::Read { .. } => LenWidth::Word,
            _ => LenWidth::Byte,
        }
    }

    /// Writes the request frame into `buf`; its length, or `None` if it doesn't fit (or the network name or
    /// passphrase is too long for nina-fw).
    pub fn write(&self, buf: &mut [u8]) -> Option<usize> {
        let cmd = self.cmd();
        let byte = LenWidth::Byte;
        match *self {
            Request::FirmwareVersion
            | Request::StartScan
            | Request::ScanResults
            | Request::Disconnect
            | Request::Status
            | Request::HostAddress
            | Request::GetSocket => write_request(buf, cmd, &[], byte),
            Request::IpAddress => write_request(buf, cmd, &[&[0xFF]], byte),
            Request::Join { ssid, passphrase } => {
                if ssid.len() > MAX_SSID || passphrase.len() > MAX_PASSPHRASE {
                    return None;
                }
                write_request(buf, cmd, &[ssid, passphrase], byte)
            }
            Request::Resolve(host) => write_request(buf, cmd, &[host], byte),
            Request::Connect { socket, ip, port, mode } => {
                write_request(buf, cmd, &[&ip, &port.to_be_bytes(), &[socket], &[mode as u8]], byte)
            }
            Request::Send { socket, data } | Request::UdpWrite { socket, data } => {
                write_request(buf, cmd, &[&[socket], data], LenWidth::Word)
            }
            Request::Read { socket, max } => {
                let max = max.min(MAX_READ).to_le_bytes();
                write_request(buf, cmd, &[&[socket], &max], LenWidth::Word)
            }
            Request::Available { socket }
            | Request::Close { socket }
            | Request::ClientState { socket }
            | Request::UdpSend { socket }
            | Request::Remote { socket } => write_request(buf, cmd, &[&[socket]], byte),
            Request::ListenUdp {
                socket,
                port,
                multicast: None,
            } => write_request(buf, cmd, &[&port.to_be_bytes(), &[socket], &[1]], byte),
            Request::ListenUdp {
                socket,
                port,
                multicast: Some(group),
            } => write_request(buf, cmd, &[&group, &port.to_be_bytes(), &[socket], &[3]], byte),
        }
    }
}

/// A reply of one 1-byte parameter, 1 meaning done: `Some(true)`; that byte not 1, or no parameters at all
/// (`Connect`'s failure): `Some(false)`; anything else: `None`.
pub fn reply_ok(r: &ReplyParser) -> Option<bool> {
    if r.count() == 0 {
        return Some(false);
    }
    Some(reply_u8(r)? == 1)
}

/// The value of a reply of one 1-byte parameter.
pub fn reply_u8(r: &ReplyParser) -> Option<u8> {
    match r.param(0)? {
        [b] if r.count() == 1 => Some(*b),
        _ => None,
    }
}

/// The value of a reply of one 2-byte parameter, little-endian (nina-fw copies its `uint16_t`).
pub fn reply_u16(r: &ReplyParser) -> Option<u16> {
    match r.param(0)? {
        [lo, hi] if r.count() == 1 => Some(u16::from_le_bytes([*lo, *hi])),
        _ => None,
    }
}

/// Parameter `i` as an IPv4 address (4 bytes, in the order written: 192.168.1.1 is `[192, 168, 1, 1]`).
pub fn reply_ip(r: &ReplyParser, i: usize) -> Option<[u8; 4]> {
    r.param(i)?.try_into().ok()
}

/// `Remote`'s reply: the address, and the port (big-endian, unlike `reply_u16`).
pub fn reply_remote(r: &ReplyParser) -> Option<([u8; 4], u16)> {
    if r.count() != 2 {
        return None;
    }
    let port: [u8; 2] = r.param(1)?.try_into().ok()?;
    Some((reply_ip(r, 0)?, u16::from_be_bytes(port)))
}

/// `FirmwareVersion`'s reply as text, without the NUL nina-fw sends after it (`"3.3.0"`).
pub fn reply_version<'r>(r: &'r ReplyParser) -> Option<&'r str> {
    let v = r.param(0)?;
    let v = v.split(|&b| b == 0).next().unwrap_or(v);
    core::str::from_utf8(v).ok()
}
```

#### `crates/synth-core/src/net/mod.rs`
After the line `pub mod airlift;` add:

```rust
pub mod airlift_cmd;
```

### Tests to add
Every test has `// REQ: NET-1` on the line above `#[test]` and uses the **exact names** below (the check looks for
them). Write every expected frame and every reply as bytes, byte by byte as below; no files. **Write the bytes as
numbers (`0x37`), never with the constants (`GET_FW_VERSION`)**: a test that uses the constant can't notice when the
constant is wrong. Exact values everywhere. Each reply gets a new `let mut data = [0u8; 16];`.

**At the end of `airlift_cmd.rs`, `#[cfg(test)] mod tests`**: start with these helpers, as given:

```rust
    use super::*;
    use crate::net::airlift::parse;

    /// `req`'s frame, written into a 128-byte buffer filled with 0xAA (checks the byte after it is untouched).
    fn frame(req: Request) -> Option<Vec<u8>> {
        let mut buf = [0xAA; 128];
        let n = req.write(&mut buf)?;
        assert_eq!(buf[n], 0xAA);
        Some(buf[..n].to_vec())
    }

    /// The complete reply to `req` in `bytes`, its parameters kept in `data`.
    fn reply<'d>(req: Request, bytes: &[u8], data: &'d mut [u8]) -> ReplyParser<'d> {
        parse(req.cmd(), req.reply_width(), bytes, data).unwrap()
    }
```

1. `frames_without_params`: for each `(req, cmd)` in `(FirmwareVersion, 0x37)`, `(StartScan, 0x36)`, `(ScanResults,
   0x27)`, `(Disconnect, 0x30)`, `(Status, 0x20)`, `(HostAddress, 0x35)`, `(GetSocket, 0x3F)` (all `Request::…`):
   `frame(req) == Some(vec![0xE0, cmd, 0x00, 0xEE])`. And `frame(Request::IpAddress) == Some(vec![0xE0, 0x21, 0x01,
   0x01, 0xFF, 0xEE, 0x00, 0x00])`.
2. `join_and_resolve_frames`: `Join { ssid: b"home", passphrase: b"password1" }` →
   `E0 11 02 04 'h' 'o' 'm' 'e' 09 'p' 'a' 's' 's' 'w' 'o' 'r' 'd' '1' EE 00` (20 bytes; letters as `b'h'`).
   `Resolve(b"example.com")` → `E0 34 01 0B 'e' 'x' 'a' 'm' 'p' 'l' 'e' '.' 'c' 'o' 'm' EE` (16 bytes).
3. `join_refuses_long_names`: `ssid = [b's'; 33]`, `pass = [b'p'; 65]`; `Join` with `&ssid[..s]`, `&pass[..p]`, the
   frame's length (`frame(..).map(|f| f.len())`): `(32, 64)` → `Some(104)`; `(33, 8)` → `None`; `(8, 65)` → `None`;
   `(0, 0)` → `Some(8)`.
4. `socket_frames`: for each `(req, cmd)` in `(Available { socket: 2 }, 0x2B)`, `(Close { socket: 2 }, 0x2E)`,
   `(ClientState { socket: 2 }, 0x2F)`, `(UdpSend { socket: 2 }, 0x39)`, `(Remote { socket: 2 }, 0x3A)`:
   `frame(req) == Some(vec![0xE0, cmd, 0x01, 0x01, 0x02, 0xEE, 0x00, 0x00])`.
5. `connect_frames`: `Connect { socket: 2, ip: [192, 168, 1, 10], port: 8080, mode: Mode::Tcp }` →
   `[0xE0, 0x2D, 0x04, 0x04, 192, 168, 1, 10, 0x02, 0x1F, 0x90, 0x01, 0x02, 0x01, 0x00, 0xEE]` (8080 = `1F 90`).
   `Connect { socket: 1, ip: [239, 255, 255, 250], port: 1900, mode: Mode::Udp }` →
   `[0xE0, 0x2D, 0x04, 0x04, 239, 255, 255, 250, 0x02, 0x07, 0x6C, 0x01, 0x01, 0x01, 0x01, 0xEE]` (1900 = `07 6C`).
6. `data_frames`: `Send { socket: 2, data: b"GET /" }` →
   `E0 44 02 00 01 02 00 05 'G' 'E' 'T' ' ' '/' EE 00 00` (16). `UdpWrite { socket: 1, data: b"M-SEARCH" }` →
   `E0 46 02 00 01 01 00 08 'M' '-' 'S' 'E' 'A' 'R' 'C' 'H' EE 00 00 00` (20). For each `(max, lo, hi)` in `(1024,
   0x00, 0x04)`, `(4085, 0xF5, 0x0F)`, `(4086, 0xF6, 0x0F)`, `(5000, 0xF6, 0x0F)`: `Read { socket: 2, max }` →
   `[0xE0, 0x45, 0x02, 0x00, 0x01, 0x02, 0x00, 0x02, lo, hi, 0xEE, 0x00]`.
7. `listen_udp_frames`: `ListenUdp { socket: 1, port: 1900, multicast: None }` →
   `[0xE0, 0x28, 0x03, 0x02, 0x07, 0x6C, 0x01, 0x01, 0x01, 0x01, 0xEE, 0x00]`; with
   `multicast: Some([239, 255, 255, 250])` →
   `[0xE0, 0x28, 0x04, 0x04, 239, 255, 255, 250, 0x02, 0x07, 0x6C, 0x01, 0x01, 0x01, 0x03, 0xEE]`.
8. `number_replies` (each through `reply(req, &bytes, &mut data)`):
   - `FirmwareVersion`, `[0xE0, 0xB7, 0x01, 0x06, b'3', b'.', b'3', b'.', b'0', 0x00, 0xEE, 0x00]` →
     `reply_version == Some("3.3.0")`;
   - `Status`, `[0xE0, 0xA0, 0x01, 0x01, 0x03, 0xEE]` → `(reply_u8, reply_u16) == (Some(3), None)`;
   - `GetSocket`, `[0xE0, 0xBF, 0x01, 0x01, 0xFF, 0xEE]` → `reply_u8 == Some(255)`;
   - `Available { socket: 2 }`, `[0xE0, 0xAB, 0x01, 0x02, 0x34, 0x12, 0xEE]` → `(reply_u16, reply_u8) ==
     (Some(0x1234), None)`;
   - `Send { socket: 2, data: b"" }`, `[0xE0, 0xC4, 0x01, 0x02, 0x05, 0x00, 0xEE]` → `reply_u16 == Some(5)`.
9. `ok_replies`: as the reply to `Close { socket: 2 }`, `reply_ok` of: `[0xE0, 0xAE, 0x01, 0x01, 0x01, 0xEE]` →
   `Some(true)`; `[0xE0, 0xAE, 0x00, 0xEE]` → `Some(false)`; `[0xE0, 0xAE, 0x01, 0x01, 0x00, 0xEE]` → `Some(false)`;
   `[0xE0, 0xAE, 0x01, 0x02, 0x01, 0x01, 0xEE]` → `None` (2 bytes); `[0xE0, 0xAE, 0x02, 0x01, 0x01, 0x01, 0x01,
   0xEE]` → `None` (2 parameters).
10. `address_replies`: `IpAddress`, `[0xE0, 0xA1, 0x03, 0x04, 192, 168, 1, 23, 0x04, 255, 255, 255, 0, 0x04, 192,
    168, 1, 1, 0xEE, 0x00]` → `reply_ip` 0, 1, 2 are `Some([192, 168, 1, 23])`, `Some([255, 255, 255, 0])`,
    `Some([192, 168, 1, 1])`, `reply_ip(&r, 3) == None`. `HostAddress`, `[0xE0, 0xB5, 0x01, 0x04, 93, 184, 216, 34,
    0xEE]` → `reply_ip(&r, 0) == Some([93, 184, 216, 34])`; `[0xE0, 0xB5, 0x01, 0x03, 93, 184, 216, 0xEE]` → `None`.
    `Remote { socket: 1 }`, `[0xE0, 0xBA, 0x02, 0x04, 192, 168, 1, 1, 0x02, 0x07, 0x6C, 0xEE]` → `reply_remote ==
    Some(([192, 168, 1, 1], 1900))`; `[0xE0, 0xBA, 0x01, 0x04, 192, 168, 1, 1, 0xEE]` → `None`.
11. `scan_and_read_replies`: `ScanResults`, `[0xE0, 0xA7, 0x02, 0x04, b'h', b'o', b'm', b'e', 0x05, b'c', b'a',
    b'f', b'e', b'!', 0xEE, 0x00]` → `(r.count(), r.param(0), r.param(1)) == (2, Some(&b"home"[..]),
    Some(&b"cafe!"[..]))`. `read = Request::Read { socket: 2, max: 64 }`: `read.reply_width() == LenWidth::Word`,
    `Request::Send { socket: 2, data: b"x" }.reply_width() == LenWidth::Byte`; `reply(read, &[0xE0, 0xC5, 0x01, 0x00,
    0x03, b'a', b'b', b'c', 0xEE, 0x00], ..)` → `param(0) == Some(&b"abc"[..])`.

### How you are checked
`dev/mutations/033b-airlift-cmd.tsv` lists 25 small bugs in the given code. `dev/mutate.sh` puts each one in, runs
the `net::airlift` tests (033's and yours), and puts the code back. With the tests above written correctly, **every
one is killed**. Run it as often as you like: `dev/mutate.sh dev/mutations/033b-airlift-cmd.tsv 2>&1 | tail -29`. A
line `SURVIVED` names a bug your tests miss: read that line of the `.tsv`, find which numbered test above should
notice it, and compare your test with the list (a value or an input is probably missing, or you used a constant
instead of the number). If a test fails on the given code, your expected value or input differs from the list above:
re-read the item. Three attempts, then stop and report (AGENTS.md "How to work", 4).

### Dependencies
None.

### Not part of this
TLS and connecting by host name (`Connect`'s 5-parameter form), servers (TCP listen/accept), ping, the time,
per-network RSSI/channel/security, enterprise WPA2, SPI and timing, the `Net` trait, the firmware. Don't tick
anything in PLAN.md: M8.23's driver bullet also wants the firmware side.

### Done when
`cargo fmt --all`, then `dev/task-check.sh 033b` prints `== task check passed`. Put its whole output in your report.

<!-- task-check
files: crates/synth-core/src/net/mod.rs crates/synth-core/src/net/airlift_cmd.rs
new-tests: 11
tests: frames_without_params join_and_resolve_frames join_refuses_long_names socket_frames connect_frames data_frames listen_udp_frames number_replies ok_replies address_replies scan_and_read_replies
expect: cargo test -q -p synth-core --lib net::airlift_cmd 2>&1 | grep -o 'test result: ok. [0-9]* passed; 0 failed' => test result: ok. 11 passed; 0 failed
expect: dev/mutate.sh dev/mutations/033b-airlift-cmd.tsv 2>&1 | tail -1 => == mutations: 25 killed, 0 survived, 0 invalid, 0 timeout
expect: dev/check.sh --quick 2>&1 | tail -1 => == quick checks passed
-->
