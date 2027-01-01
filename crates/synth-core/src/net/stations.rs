// Copyright (c) 2026 A D Webber
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The internet radio stations the firmware knows by itself (REQ NET-1), after the user's own from `/synth.json`.
//!
//! Each is a station's public address, an MP3 or AAC stream, or an HLS playlist; `http://` where the station has it, as not
//! every board can do `https://`. No HE-AAC over `https://`: together they are too much for the board. Addresses change: `docs/RELEASE.md` says how to check them before a release.
//! The BBC's playlists name only a 96 kbit/s HE-AAC stream, nearly all the board can decode; its server has plain AAC at
//! 128 kbit/s too, which `#audio=` asks for (`hls.rs`).

use crate::config::Station;
use crate::net::browse::display_name;
use crate::net::http::parse_url;

/// Name and address.
pub const BUILT_IN: &[(&str, &str)] = &[
    (
        "BBC Radio 1",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_one.m3u8#audio=128000",
    ),
    (
        "BBC Radio 1 Dance",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_one_dance.m3u8#audio=128000",
    ),
    (
        "BBC Radio 1 Anthems",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_one_anthems.m3u8#audio=128000",
    ),
    (
        "BBC 1Xtra",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_1xtra.m3u8#audio=128000",
    ),
    (
        "BBC Radio 2",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_two.m3u8#audio=128000",
    ),
    (
        "BBC Radio 3",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_three.m3u8#audio=128000",
    ),
    (
        "BBC Radio 3 Unwind",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_three_unwind.m3u8#audio=128000",
    ),
    (
        "BBC Radio 4",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_fourfm.m3u8#audio=128000",
    ),
    (
        "BBC Radio 4 Extra",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_four_extra.m3u8#audio=128000",
    ),
    (
        "BBC Radio 5 Live",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_five_live.m3u8#audio=128000",
    ),
    (
        "BBC 6 Music",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_6music.m3u8#audio=128000",
    ),
    (
        "BBC Asian Network",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_asian_network.m3u8#audio=128000",
    ),
    (
        "BBC Radio London",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_london.m3u8#audio=128000",
    ),
    (
        "BBC Radio Scotland",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_scotland_fm.m3u8#audio=128000",
    ),
    (
        "BBC Radio nan Gaidheal",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_nan_gaidheal.m3u8#audio=128000",
    ),
    (
        "BBC Radio Wales",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_wales_fm.m3u8#audio=128000",
    ),
    (
        "BBC Radio Cymru",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_cymru.m3u8#audio=128000",
    ),
    (
        "BBC Radio Ulster",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_ulster.m3u8#audio=128000",
    ),
    (
        "BBC Radio Foyle",
        "http://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/hls/nonuk/pc_hd_abr_v2/ak/bbc_radio_foyle.m3u8#audio=128000",
    ),
    (
        "BBC World Service",
        "http://stream.live.vc.bbcmedia.co.uk/bbc_world_service",
    ),
    (
        "BBC World Service Africa",
        "http://stream.live.vc.bbcmedia.co.uk/bbc_world_service_east_africa",
    ),
    (
        "BBC World Service News",
        "http://stream.live.vc.bbcmedia.co.uk/bbc_world_service_news_internet",
    ),
    ("Classic FM", "http://media-ice.musicradio.com/ClassicFMMP3"),
    ("Smooth Radio", "http://media-ice.musicradio.com/SmoothUKMP3"),
    ("Radio X", "http://media-ice.musicradio.com/RadioXUKMP3"),
    ("LBC", "http://media-ice.musicradio.com/LBCUKMP3"),
    ("Radio Caroline", "http://sc6.radiocaroline.net:8040/stream"),
    ("NTS 1", "https://stream-relay-geo.ntslive.net/stream"),
    ("NTS 2", "https://stream-relay-geo.ntslive.net/stream2"),
    ("Resonance FM", "https://stream.resonance.fm/resonance"),
    ("Soho Radio", "https://sohoradiomusic.doughunt.co.uk:8010/128mp3"),
    ("Radio Paradise", "http://stream.radioparadise.com/mp3-192"),
    ("Radio Paradise Mellow", "http://stream.radioparadise.com/mellow-192"),
    ("Radio Paradise Rock", "http://stream.radioparadise.com/rock-192"),
    ("Radio Paradise Global", "http://stream.radioparadise.com/global-192"),
    ("FIP", "http://icecast.radiofrance.fr/fip-midfi.mp3"),
    ("FIP Rock", "http://icecast.radiofrance.fr/fiprock-midfi.mp3"),
    ("FIP Jazz", "http://icecast.radiofrance.fr/fipjazz-midfi.mp3"),
    ("FIP Groove", "http://icecast.radiofrance.fr/fipgroove-midfi.mp3"),
    ("FIP Electro", "http://icecast.radiofrance.fr/fipelectro-midfi.mp3"),
    (
        "France Musique",
        "http://icecast.radiofrance.fr/francemusique-midfi.mp3",
    ),
    ("Radio Swiss Jazz", "http://stream.srg-ssr.ch/m/rsj/mp3_128"),
    ("Radio Swiss Classic", "http://stream.srg-ssr.ch/m/rsc_de/mp3_128"),
    ("KEXP Seattle", "http://kexp.streamguys1.com/kexp160.aac"),
    ("KCRW Eclectic24", "http://streams.kcrw.com/e24_mp3"),
    ("WFMU", "http://stream0.wfmu.org/freeform-128k"),
    ("The Current", "https://current.stream.publicradio.org/current.mp3"),
    ("KUTX Austin", "https://streams.kut.org/4428_192.mp3"),
    ("dublab", "http://dublab.out.airtime.pro:8000/dublab_a"),
    ("WQXR Classical", "http://stream.wqxr.org/wqxr"),
    ("Jazz24", "https://knkx-live-a.edge.audiocdn.com/6285_128k"),
    ("Linn Jazz", "http://radio.linn.co.uk:8000/autodj"),
    ("Linn Classical", "http://radio.linn.co.uk:8004/autodj"),
    ("Venice Classic Radio", "http://uk2.streamingpulse.com:8010/stream"),
    ("Nightride FM", "http://stream.nightride.fm/nightride.mp3"),
    ("Bassdrive", "http://chi.bassdrive.co/"),
    ("SLAY Radio (C64 remixes)", "http://relay3.slayradio.org:8000/"),
    ("Nectarine (demoscene)", "http://necta.burn.net:8000/nectarine"),
    ("SomaFM Groove Salad", "http://ice1.somafm.com/groovesalad-128-mp3"),
    ("SomaFM Drone Zone", "http://ice1.somafm.com/dronezone-128-mp3"),
    ("SomaFM Deep Space One", "http://ice1.somafm.com/deepspaceone-128-mp3"),
    ("SomaFM Space Station", "http://ice1.somafm.com/spacestation-128-mp3"),
    ("SomaFM DEF CON", "http://ice1.somafm.com/defcon-128-mp3"),
    ("SomaFM Secret Agent", "http://ice1.somafm.com/secretagent-128-mp3"),
    ("SomaFM Beat Blender", "http://ice1.somafm.com/beatblender-128-mp3"),
    ("SomaFM Lush", "http://ice1.somafm.com/lush-128-mp3"),
    ("SomaFM Indie Pop Rocks", "http://ice1.somafm.com/indiepop-128-mp3"),
    ("SomaFM Underground 80s", "http://ice1.somafm.com/u80s-128-mp3"),
    ("SomaFM Sonic Universe", "http://ice1.somafm.com/sonicuniverse-128-mp3"),
    ("SomaFM Boot Liquor", "http://ice1.somafm.com/bootliquor-128-mp3"),
];

/// Every station, name and address: the user's `own` in their order, then the built-in ones whose address `own`
/// doesn't have. `tls`: the board can play `https://`; without, the built-in stations that need it are left out.
pub fn all(own: &[Station], tls: bool) -> impl Iterator<Item = (&str, &str)> {
    let built_in = BUILT_IN.iter().copied().filter(move |(_, url)| {
        let secure = parse_url(url).is_ok_and(|u| u.tls);
        (tls || !secure) && own.iter().all(|s| s.url.as_str() != *url)
    });
    own.iter().map(|s| (s.name.as_str(), s.url.as_str())).chain(built_in)
}

/// The station the radio folder shows as `name` (the first whose menu name it is).
pub fn by_menu_name<'a>(own: &'a [Station], tls: bool, name: &str) -> Option<(&'a str, &'a str)> {
    all(own, tls).find(|(n, _)| display_name(n) == name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{STATION_NAME_MAX, URL_MAX};

    fn station(name: &str, url: &str) -> Station {
        let mut s = Station::default();
        s.name.push_str(name).unwrap();
        s.url.push_str(url).unwrap();
        s
    }

    // REQ: NET-1
    #[test]
    fn the_built_in_stations_can_be_listed_and_fetched() {
        for (i, (name, url)) in BUILT_IN.iter().enumerate() {
            assert!(parse_url(url).is_ok() && url.len() <= URL_MAX, "{url}");
            // Shown as it is written, and no two alike (they are found by name).
            assert_eq!(display_name(name).as_str(), *name);
            assert!(name.len() <= STATION_NAME_MAX && name.is_ascii(), "{name}");
            assert!(BUILT_IN[..i].iter().all(|(n, u)| n != name && u != url), "{name} twice");
        }
        // With the most stations of one's own they all fit on the menu's page.
        assert!(BUILT_IN.len() + crate::config::STATIONS_MAX <= crate::net::browse::ENTRIES_MAX);
    }

    // REQ: NET-1
    #[test]
    fn ones_own_stations_come_first_and_arent_repeated() {
        let own = [
            station("Mine", "http://a.example/x"),
            station("Salad", "http://ice1.somafm.com/groovesalad-128-mp3"),
        ];
        let list: Vec<_> = all(&own, true).collect();
        assert_eq!(
            list[..2],
            [("Mine", "http://a.example/x"), ("Salad", own[1].url.as_str())]
        );
        assert_eq!(list.len(), 2 + BUILT_IN.len() - 1);
        assert!(by_menu_name(&own, true, "SomaFM Groove Salad").is_none());
        // Found by the name the menu shows.
        let odd = [station("Drone/Zone", "http://b.example/")];
        assert_eq!(
            by_menu_name(&odd, true, "Drone-Zone"),
            Some(("Drone/Zone", "http://b.example/"))
        );
        assert!(by_menu_name(&odd, true, "Drone/Zone").is_none());
        assert_eq!(by_menu_name(&own, true, "Mine"), Some(("Mine", "http://a.example/x")));
        assert_eq!(
            by_menu_name(&own, true, "FIP").map(|s| s.1),
            Some("http://icecast.radiofrance.fr/fip-midfi.mp3")
        );
    }

    // REQ: NET-1
    #[test]
    fn a_board_without_tls_lists_no_built_in_station_that_needs_it() {
        let own = [station("Mine", "https://a.example/x")];
        assert!(by_menu_name(&own, true, "NTS 1").is_some() && by_menu_name(&own, false, "NTS 1").is_none());
        // One's own is kept: playing it says why it can't.
        assert_eq!(all(&own, false).next(), Some(("Mine", "https://a.example/x")));
        assert!(all(&own, false).skip(1).all(|(_, url)| url.starts_with("http://")));
        assert!(all(&[], false).count() >= 40);
    }
}
