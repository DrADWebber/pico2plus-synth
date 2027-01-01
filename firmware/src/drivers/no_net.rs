// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! No network (the Pico Plus 2 without Wi-Fi): [`hal::Net`] answering every call with [`NetError::NoModule`] at
//! once, so the app's Wi-Fi task, the *Network* list and `wifi` commands work unchanged and say there is no chip.

use embassy_time::Duration;

use crate::hal::{Address, Endpoint, Ipv4, Link, Net, NetError, Socket};

/// The absent network.
pub struct NoNet;

impl Net for NoNet {
    const CHIP: Option<&'static str> = None;
    const FIRMWARE: &'static str = "";

    async fn version(&mut self, _out: &mut [u8]) -> Result<usize, NetError> {
        Err(NetError::NoModule)
    }
    async fn scan(&mut self, _found: &mut dyn FnMut(&[u8])) -> Result<usize, NetError> {
        Err(NetError::NoModule)
    }
    async fn join(&mut self, _ssid: &[u8], _passphrase: &[u8]) -> Result<Address, NetError> {
        Err(NetError::NoModule)
    }
    async fn leave(&mut self) -> Result<(), NetError> {
        Err(NetError::NoModule)
    }
    async fn link(&mut self) -> Result<Link, NetError> {
        Err(NetError::NoModule)
    }
    async fn address(&mut self) -> Result<Address, NetError> {
        Err(NetError::NoModule)
    }
    async fn resolve(&mut self, _host: &[u8]) -> Result<Ipv4, NetError> {
        Err(NetError::NoModule)
    }
    async fn tcp_connect(&mut self, _to: Endpoint) -> Result<Socket, NetError> {
        Err(NetError::NoModule)
    }
    async fn tcp_write(&mut self, _s: Socket, _data: &[u8]) -> Result<usize, NetError> {
        Err(NetError::NoModule)
    }
    async fn tcp_read(&mut self, _s: Socket, _buf: &mut [u8], _wait: Duration) -> Result<usize, NetError> {
        Err(NetError::NoModule)
    }
    async fn tcp_close(&mut self, _s: Socket) -> Result<(), NetError> {
        Err(NetError::NoModule)
    }
    async fn udp_open(&mut self, _port: u16, _group: Option<Ipv4>) -> Result<Socket, NetError> {
        Err(NetError::NoModule)
    }
    async fn udp_send(&mut self, _s: Socket, _to: Endpoint, _data: &[u8]) -> Result<(), NetError> {
        Err(NetError::NoModule)
    }
    async fn udp_recv(
        &mut self,
        _s: Socket,
        _buf: &mut [u8],
        _wait: Duration,
    ) -> Result<Option<(usize, Endpoint)>, NetError> {
        Err(NetError::NoModule)
    }
    async fn udp_close(&mut self, _s: Socket) -> Result<(), NetError> {
        Err(NetError::NoModule)
    }
    fn alive(&self) -> bool {
        false
    }
    fn diagnose(&self, out: &mut impl core::fmt::Write) {
        let _ = out.write_str("this board has no Wi-Fi chip");
    }
}
