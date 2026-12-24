// dubplate - copy a list of songs out of a music library
// Copyright (C) 2026 vesper-null
// SPDX-License-Identifier: AGPL-3.0-or-later
// This program is free software under the GNU Affero General Public License v3 or later; see LICENSE.

//! dubplate in Docker, on a home server (docs/install.html#home-server). The image sets DUBPLATE_DOCKER=1.
//! There, updates come as a new image, formatting a stick stays with the desktop app, and the
//! browser on the server itself arrives through Docker's gateway rather than from 127.0.0.1.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::LazyLock;

/// what the page says about updates in Docker
pub const UPDATES: &str = "dubplate in Docker updates as a new image: Komodo (or docker compose pull) fetches it.";
/// why the Sticks tab can't format a stick in Docker
pub const FORMAT: &str = "Formatting a stick works in the desktop app: dubplate in Docker can't reach the drive itself.";

static ON: LazyLock<bool> = LazyLock::new(|| std::env::var("DUBPLATE_DOCKER").is_ok_and(|v| !matches!(v.trim(), "" | "0")));

/// running in the dubplate image
pub fn on() -> bool {
    *ON
}

/// an absolute folder from an environment variable (set in the image or the compose file)
pub fn folder(var: &str) -> Option<String> {
    std::env::var(var).ok().map(|v| v.trim().to_string()).filter(|v| std::path::Path::new(v).is_absolute())
}

/// the folder the computer's sticks appear in, passed in from the host (/media/<you>)
pub fn sticks_folder() -> Option<String> {
    folder("DUBPLATE_STICKS")
}

/// the container's way out: the server itself, as Docker's network sees it. A browser on the
/// server opening the published port (127.0.0.1:8765 on the server) arrives from here.
static GATEWAY: LazyLock<Option<IpAddr>> = LazyLock::new(|| std::fs::read_to_string("/proc/net/route").ok().and_then(|t| gateway_in(&t)));

pub fn host_gateway() -> Option<IpAddr> {
    if on() {
        *GATEWAY
    } else {
        None
    }
}

/// the default route's gateway in /proc/net/route (hex, in the kernel's byte order)
fn gateway_in(table: &str) -> Option<IpAddr> {
    table.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 3 || f[1] != "00000000" {
            return None;
        }
        let g = u32::from_str_radix(f[2], 16).ok().filter(|g| *g != 0)?;
        Some(IpAddr::V4(Ipv4Addr::from(g.to_le_bytes())))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_routes_gateway() {
        let t = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                 eth0\t0012A8C0\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n\
                 eth0\t00000000\t0100A8C0\t0003\t0\t0\t0\t00000000\t0\t0\t0\n";
        assert_eq!(gateway_in(t), Some(IpAddr::V4(Ipv4Addr::new(192, 168, 0, 1))));
        assert_eq!(gateway_in("Iface\tDestination\tGateway\n"), None);
    }
}
