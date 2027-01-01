// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The nina-fw ("AirLift") commands the Wi-Fi driver needs (PLAN M8.23, REQ NET-1), on top of `airlift`'s frames:
//! a `Request` writes its own frame, and the `reply_*` functions read a complete reply (`airlift::parse`). Numbers
//! and layouts from nina-fw's `main/CommandHandler.cpp` (the judge) and CircuitPython's `adafruit_esp32spi`.

use super::airlift::{LenWidth, ReplyParser, write_request};

pub const SET_PASSPHRASE: u8 = 0x11;
pub const SET_POWER_MODE: u8 = 0x17;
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
    /// Wi-Fi power save on (`true`, nina-fw's default: the radio sleeps between beacons, ~100 ms, which caps a TCP
    /// stream at about one receive window per beacon) or off (`reply_ok`).
    PowerSave(bool),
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
    /// Opens a TLS connection to `host:port` (`reply_ok`): the chip looks the name up and checks the server's
    /// certificate against the list in its firmware.
    ConnectTls { socket: u8, host: &'a [u8], port: u16 },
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
            Request::PowerSave(_) => SET_POWER_MODE,
            Request::Status => GET_CONN_STATUS,
            Request::IpAddress => GET_IPADDR,
            Request::Resolve(_) => REQ_HOST_BY_NAME,
            Request::HostAddress => GET_HOST_BY_NAME,
            Request::GetSocket => GET_SOCKET,
            Request::Connect { .. } | Request::ConnectTls { .. } => START_CLIENT_TCP,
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
            Request::PowerSave(on) => write_request(buf, cmd, &[&[u8::from(on)]], byte),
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
            Request::ConnectTls { socket, host, port } => {
                // nina-fw's `TLS_MODE`. With a host name the address isn't looked at.
                const TLS: u8 = 2;
                write_request(
                    buf,
                    cmd,
                    &[host, &[0xFF; 4], &port.to_be_bytes(), &[socket], &[TLS]],
                    byte,
                )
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

#[cfg(test)]
mod tests {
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

    // REQ: NET-1
    #[test]
    fn frames_without_params() {
        for (req, cmd) in [
            (Request::FirmwareVersion, 0x37),
            (Request::StartScan, 0x36),
            (Request::ScanResults, 0x27),
            (Request::Disconnect, 0x30),
            (Request::Status, 0x20),
            (Request::HostAddress, 0x35),
            (Request::GetSocket, 0x3F),
        ] {
            assert_eq!(frame(req), Some(vec![0xE0, cmd, 0x00, 0xEE]));
        }
        assert_eq!(
            frame(Request::IpAddress),
            Some(vec![0xE0, 0x21, 0x01, 0x01, 0xFF, 0xEE, 0x00, 0x00])
        );
    }

    // REQ: NET-1
    #[test]
    fn join_and_resolve_frames() {
        assert_eq!(
            frame(Request::Join {
                ssid: b"home",
                passphrase: b"password1"
            }),
            Some(vec![
                0xE0, 0x11, 0x02, 0x04, b'h', b'o', b'm', b'e', 0x09, b'p', b'a', b's', b's', b'w', b'o', b'r', b'd',
                b'1', 0xEE, 0x00
            ])
        );
        assert_eq!(
            frame(Request::Resolve(b"example.com")),
            Some(vec![
                0xE0, 0x34, 0x01, 0x0B, b'e', b'x', b'a', b'm', b'p', b'l', b'e', b'.', b'c', b'o', b'm', 0xEE
            ])
        );
    }

    // REQ: NET-1
    #[test]
    fn join_refuses_long_names() {
        let ssid = [b's'; 33];
        let pass = [b'p'; 65];
        for (s, p, len) in [(32, 64, Some(104)), (33, 8, None), (8, 65, None), (0, 0, Some(8))] {
            let req = Request::Join {
                ssid: &ssid[..s],
                passphrase: &pass[..p],
            };
            assert_eq!(frame(req).map(|f| f.len()), len);
        }
    }

    // REQ: NET-1
    #[test]
    fn socket_frames() {
        for (req, cmd) in [
            (Request::Available { socket: 2 }, 0x2B),
            (Request::Close { socket: 2 }, 0x2E),
            (Request::ClientState { socket: 2 }, 0x2F),
            (Request::UdpSend { socket: 2 }, 0x39),
            (Request::Remote { socket: 2 }, 0x3A),
        ] {
            assert_eq!(frame(req), Some(vec![0xE0, cmd, 0x01, 0x01, 0x02, 0xEE, 0x00, 0x00]));
        }
    }

    // REQ: NET-1
    #[test]
    fn power_save_frames() {
        // nina-fw's setPowerMode reads the parameter's byte (command[4]): 0 = WIFI_PS_NONE.
        assert_eq!(
            frame(Request::PowerSave(false)),
            Some(vec![0xE0, 0x17, 0x01, 0x01, 0x00, 0xEE, 0x00, 0x00])
        );
        assert_eq!(
            frame(Request::PowerSave(true)),
            Some(vec![0xE0, 0x17, 0x01, 0x01, 0x01, 0xEE, 0x00, 0x00])
        );
    }

    // REQ: NET-1
    #[test]
    fn connect_frames() {
        assert_eq!(
            frame(Request::Connect {
                socket: 2,
                ip: [192, 168, 1, 10],
                port: 8080,
                mode: Mode::Tcp
            }),
            Some(vec![
                0xE0, 0x2D, 0x04, 0x04, 192, 168, 1, 10, 0x02, 0x1F, 0x90, 0x01, 0x02, 0x01, 0x00, 0xEE
            ])
        );
        assert_eq!(
            frame(Request::Connect {
                socket: 1,
                ip: [239, 255, 255, 250],
                port: 1900,
                mode: Mode::Udp
            }),
            Some(vec![
                0xE0, 0x2D, 0x04, 0x04, 239, 255, 255, 250, 0x02, 0x07, 0x6C, 0x01, 0x01, 0x01, 0x01, 0xEE
            ])
        );
        // Over TLS: five parameters, the host name first (nina-fw's `startClientTcp`).
        assert_eq!(
            frame(Request::ConnectTls {
                socket: 3,
                host: b"a.example",
                port: 443,
            }),
            Some(vec![
                0xE0, 0x2D, 0x05, 0x09, b'a', b'.', b'e', b'x', b'a', b'm', b'p', b'l', b'e', 0x04, 255, 255, 255, 255,
                0x02, 0x01, 0xBB, 0x01, 0x03, 0x01, 0x02, 0xEE, 0x00, 0x00
            ])
        );
    }

    // REQ: NET-1
    #[test]
    fn data_frames() {
        assert_eq!(
            frame(Request::Send {
                socket: 2,
                data: b"GET /"
            }),
            Some(vec![
                0xE0, 0x44, 0x02, 0x00, 0x01, 0x02, 0x00, 0x05, b'G', b'E', b'T', b' ', b'/', 0xEE, 0x00, 0x00
            ])
        );
        assert_eq!(
            frame(Request::UdpWrite {
                socket: 1,
                data: b"M-SEARCH"
            }),
            Some(vec![
                0xE0, 0x46, 0x02, 0x00, 0x01, 0x01, 0x00, 0x08, b'M', b'-', b'S', b'E', b'A', b'R', b'C', b'H', 0xEE,
                0x00, 0x00, 0x00
            ])
        );
        for (max, lo, hi) in [
            (1024u16, 0x00, 0x04),
            (4085, 0xF5, 0x0F),
            (4086, 0xF6, 0x0F),
            (5000, 0xF6, 0x0F),
        ] {
            assert_eq!(
                frame(Request::Read { socket: 2, max }),
                Some(vec![0xE0, 0x45, 0x02, 0x00, 0x01, 0x02, 0x00, 0x02, lo, hi, 0xEE, 0x00])
            );
        }
    }

    // REQ: NET-1
    #[test]
    fn listen_udp_frames() {
        assert_eq!(
            frame(Request::ListenUdp {
                socket: 1,
                port: 1900,
                multicast: None
            }),
            Some(vec![
                0xE0, 0x28, 0x03, 0x02, 0x07, 0x6C, 0x01, 0x01, 0x01, 0x01, 0xEE, 0x00
            ])
        );
        assert_eq!(
            frame(Request::ListenUdp {
                socket: 1,
                port: 1900,
                multicast: Some([239, 255, 255, 250]),
            }),
            Some(vec![
                0xE0, 0x28, 0x04, 0x04, 239, 255, 255, 250, 0x02, 0x07, 0x6C, 0x01, 0x01, 0x01, 0x03, 0xEE
            ])
        );
    }

    // REQ: NET-1
    #[test]
    fn number_replies() {
        let mut data = [0u8; 16];
        let r = reply(
            Request::FirmwareVersion,
            &[0xE0, 0xB7, 0x01, 0x06, b'3', b'.', b'3', b'.', b'0', 0x00, 0xEE, 0x00],
            &mut data,
        );
        assert_eq!(reply_version(&r), Some("3.3.0"));
        let mut data = [0u8; 16];
        let r = reply(Request::Status, &[0xE0, 0xA0, 0x01, 0x01, 0x03, 0xEE], &mut data);
        assert_eq!((reply_u8(&r), reply_u16(&r)), (Some(3), None));
        let mut data = [0u8; 16];
        let r = reply(Request::GetSocket, &[0xE0, 0xBF, 0x01, 0x01, 0xFF, 0xEE], &mut data);
        assert_eq!(reply_u8(&r), Some(255));
        let mut data = [0u8; 16];
        let r = reply(
            Request::Available { socket: 2 },
            &[0xE0, 0xAB, 0x01, 0x02, 0x34, 0x12, 0xEE],
            &mut data,
        );
        assert_eq!((reply_u16(&r), reply_u8(&r)), (Some(0x1234), None));
        let mut data = [0u8; 16];
        let r = reply(
            Request::Send { socket: 2, data: b"" },
            &[0xE0, 0xC4, 0x01, 0x02, 0x05, 0x00, 0xEE],
            &mut data,
        );
        assert_eq!(reply_u16(&r), Some(5));
    }

    // REQ: NET-1
    #[test]
    fn ok_replies() {
        for (bytes, expected) in [
            (&[0xE0, 0xAE, 0x01, 0x01, 0x01, 0xEE][..], Some(true)),
            (&[0xE0, 0xAE, 0x00, 0xEE][..], Some(false)),
            (&[0xE0, 0xAE, 0x01, 0x01, 0x00, 0xEE][..], Some(false)),
            (&[0xE0, 0xAE, 0x01, 0x02, 0x01, 0x01, 0xEE][..], None),
            (&[0xE0, 0xAE, 0x02, 0x01, 0x01, 0x01, 0x01, 0xEE][..], None),
        ] {
            let mut data = [0u8; 16];
            let r = reply(Request::Close { socket: 2 }, bytes, &mut data);
            assert_eq!(reply_ok(&r), expected);
        }
    }

    // REQ: NET-1
    #[test]
    fn address_replies() {
        let mut data = [0u8; 16];
        let r = reply(
            Request::IpAddress,
            &[
                0xE0, 0xA1, 0x03, 0x04, 192, 168, 1, 23, 0x04, 255, 255, 255, 0, 0x04, 192, 168, 1, 1, 0xEE, 0x00,
            ],
            &mut data,
        );
        assert_eq!(reply_ip(&r, 0), Some([192, 168, 1, 23]));
        assert_eq!(reply_ip(&r, 1), Some([255, 255, 255, 0]));
        assert_eq!(reply_ip(&r, 2), Some([192, 168, 1, 1]));
        assert_eq!(reply_ip(&r, 3), None);
        let mut data = [0u8; 16];
        let r = reply(
            Request::HostAddress,
            &[0xE0, 0xB5, 0x01, 0x04, 93, 184, 216, 34, 0xEE],
            &mut data,
        );
        assert_eq!(reply_ip(&r, 0), Some([93, 184, 216, 34]));
        let mut data = [0u8; 16];
        let r = reply(
            Request::HostAddress,
            &[0xE0, 0xB5, 0x01, 0x03, 93, 184, 216, 0xEE],
            &mut data,
        );
        assert_eq!(reply_ip(&r, 0), None);
        let mut data = [0u8; 16];
        let r = reply(
            Request::Remote { socket: 1 },
            &[0xE0, 0xBA, 0x02, 0x04, 192, 168, 1, 1, 0x02, 0x07, 0x6C, 0xEE],
            &mut data,
        );
        assert_eq!(reply_remote(&r), Some(([192, 168, 1, 1], 1900)));
        let mut data = [0u8; 16];
        let r = reply(
            Request::Remote { socket: 1 },
            &[0xE0, 0xBA, 0x01, 0x04, 192, 168, 1, 1, 0xEE],
            &mut data,
        );
        assert_eq!(reply_remote(&r), None);
    }

    // REQ: NET-1
    #[test]
    fn scan_and_read_replies() {
        let mut data = [0u8; 16];
        let r = reply(
            Request::ScanResults,
            &[
                0xE0, 0xA7, 0x02, 0x04, b'h', b'o', b'm', b'e', 0x05, b'c', b'a', b'f', b'e', b'!', 0xEE, 0x00,
            ],
            &mut data,
        );
        assert_eq!(
            (r.count(), r.param(0), r.param(1)),
            (2usize, Some(&b"home"[..]), Some(&b"cafe!"[..]))
        );
        let read = Request::Read { socket: 2, max: 64 };
        assert_eq!(read.reply_width(), LenWidth::Word);
        assert_eq!(Request::Send { socket: 2, data: b"x" }.reply_width(), LenWidth::Byte);
        let mut data = [0u8; 16];
        let r = reply(
            read,
            &[0xE0, 0xC5, 0x01, 0x00, 0x03, b'a', b'b', b'c', 0xEE, 0x00],
            &mut data,
        );
        assert_eq!(r.param(0), Some(&b"abc"[..]));
    }
}
