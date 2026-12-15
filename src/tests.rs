use super::*;
#[test]
fn drop_idle_receivers() {
    if std::env::var_os("LOCALAPPDATA")
        .is_some_and(|path| Path::new(&path).join("RobRoute/client.dpapi").is_file())
    {
        let link = vpn::Vpn::new().unwrap();
        let weak = Arc::downgrade(&link);
        link.receive(|_| {});
        thread::sleep(Duration::from_millis(20));
        drop(link);
        for _ in 0..15 {
            if weak.upgrade().is_none() {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(weak.upgrade().is_none())
    }
}
use packet::{Flow, LOCAL, fix, rewrite, sum};

#[test]
fn metadata_layout() {
    assert_eq!(size_of::<driver::Address>(), 80)
}
#[test]
fn key_round_trip() {
    let path = std::env::var_os("LOCALAPPDATA").unwrap();
    if Path::new(&path).join("RobRoute/client.dpapi").is_file() {
        assert_eq!(
            identity::key().unwrap().as_bytes(),
            identity::key().unwrap().as_bytes()
        )
    }
}
#[test]
fn avoid_double_route() {
    assert!(check::known_vpn_ip(servers::default_ip()));
    assert!(!check::known_vpn_ip("192.0.2.1".parse().unwrap()));
    assert!(check::is_vpn_interface(131, "Adapter"));
    assert!(check::is_vpn_interface(23, "WAN Miniport (L2TP)"));
    assert!(!check::is_vpn_interface(23, "Ростелеком"));
    assert!(!check::is_vpn_interface(23, "Высокоскоростное подключение"));
    assert!(check::is_vpn_interface(53, "AmneziaWG Tunnel"));
    assert!(check::is_vpn_interface(6, "TAP-Windows Adapter V9"));
    assert!(check::is_vpn_interface(53, "Wintun Userspace Tunnel"));
    assert!(!check::is_vpn_interface(71, "Intel(R) Wi-Fi 6E AX211 160MHz"));
    assert!(!check::is_vpn_interface(6, "Realtek PCIe GbE Family Controller"));
}
#[test]
fn reject_invalid_headers() {
    let mut p = check::inner_dns(&check::question());
    for n in 0..p.len() {
        assert!(Flow::from(&p[..n], true).is_none())
    }
    p[6] = 0x20;
    assert!(Flow::from(&p, true).is_none());
    p[6] = 0;
    p[0] = 0x6a;
    assert!(Flow::from(&p, true).is_none());
    p[0] = 0x45;
    p[24] = 0x8f;
    assert!(Flow::from(&p, true).is_none());
}
#[test]
fn no_private_or_recursive() {
    let mut p = check::inner_dns(&check::question());
    for ip in [
        LOCAL,
        [127, 0, 0, 1],
        [192, 168, 10, 5],
        [172, 16, 5, 4],
        [100, 91, 40, 41],
        [169, 254, 1, 1],
        servers::default_ip().octets(),
        [255; 4],
    ] {
        p[16..20].copy_from_slice(&ip);
        assert!(!Flow::from(&p, true).unwrap().public());
    }
}
fn valid(p: &[u8]) {
    assert_eq!(sum(&p[..20], 0), 0);
    let mut pseudo = p[12..20].to_vec();
    pseudo.extend([0, p[9], 0, (p.len() - 20) as u8]);
    pseudo.extend_from_slice(&p[20..]);
    assert_eq!(sum(&pseudo, 0), 0);
}
#[test]
fn udp_rewrites_both_directions() {
    let local = [192, 168, 1, 9];
    let mut p = check::inner_dns(&check::question());
    p[12..16].copy_from_slice(&local);
    let initial = Flow::from(&p, true).unwrap();
    assert_eq!(initial.peer, 53);
    rewrite(&mut p, true, LOCAL);
    valid(&p);
    p[12..20].rotate_left(4);
    p[20..24].rotate_left(2);
    assert_eq!(Flow::from(&p, false), Some(initial.translated()));
    rewrite(&mut p, false, local);
    valid(&p);
    assert_eq!(Flow::from(&p, false), Some(initial));
}
#[test]
fn forwarding_preserves_tcp_and_udp_payloads() {
    for (proto, start) in [(6u8, 40usize), (17, 28)] {
        for size in [0, 1, 13, 64, 511, 1199] {
            let mut p = vec![0u8; start + size];
            p[0] = 0x45;
            p[2..4].copy_from_slice(&((start + size) as u16).to_be_bytes());
            p[8] = 64;
            p[9] = proto;
            p[16..20].copy_from_slice(&[1, 1, 1, 1]);
            if proto == 6 {
                p[32] = 0x50;
                p[33] = 0x18;
            } else {
                p[24..26].copy_from_slice(&((size + 8) as u16).to_be_bytes());
            }
            let data: Vec<_> = (0..size).map(|i| (i * 59 + 17) as u8).collect();
            p[start..].copy_from_slice(&data);
            rewrite(&mut p, true, LOCAL);
            assert_eq!(p[start..], data);
            rewrite(&mut p, false, [192, 168, 1, 9]);
            assert_eq!(p[start..], data);
        }
    }
}
#[test]
fn tcp_mss_and_checksums() {
    let mut p = [0u8; 44];
    p[0] = 0x45;
    p[3] = 44;
    p[8] = 64;
    p[9] = 6;
    p[32] = 0x60;
    p[33] = 2;
    p[16..20].copy_from_slice(&[1, 1, 1, 1]);
    p[40..].copy_from_slice(&[2, 4, 5, 180]);
    fix(&mut p);
    assert!(Flow::from(&p, true).unwrap().public());
    rewrite(&mut p, true, LOCAL);
    valid(&p);
    assert_eq!(&p[42..], &1260u16.to_be_bytes());
    p[32] = 0xf0;
    assert!(Flow::from(&p, true).is_none());
}
#[test]
fn actual_socket_owner_udp() {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let f = Flow {
        local: [127, 0, 0, 1],
        remote: [127, 0, 0, 1],
        port: socket.local_addr().unwrap().port(),
        peer: 53,
        proto: 17,
    };
    let pid = owners::owner(f, &mut vec![]).unwrap();
    assert_eq!(pid, std::process::id());
    assert!(owners::matches(pid, &env::current_exe().unwrap()));
    assert!(!owners::matches(pid, Path::new(GAME)));
}
#[test]
fn actual_socket_owner_tcp() {
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let client = std::net::TcpStream::connect(server.local_addr().unwrap()).unwrap();
    let (conn, _) = server.accept().unwrap();
    let f = Flow {
        local: [127, 0, 0, 1],
        remote: [127, 0, 0, 1],
        port: client.local_addr().unwrap().port(),
        peer: conn.local_addr().unwrap().port(),
        proto: 6,
    };
    assert_eq!(owners::owner(f, &mut vec![]), Some(std::process::id()));
    assert_eq!(owners::owner(Flow { peer: 0, ..f }, &mut vec![]), None);
}
#[test]
fn icmp_unreachable_reply_is_valid() {
    let mut udp = check::inner_dns(&check::question());
    udp[12..16].copy_from_slice(&[192, 168, 1, 9]);
    udp[16..20].copy_from_slice(&[45, 147, 162, 168]);
    fix(&mut udp);
    let (reply_buf, rlen) = packet::unreachable(&udp, 3).unwrap();
    let reply = &reply_buf[..rlen];
    assert_eq!(reply.len(), 56);
    assert_eq!(reply[9], 1);
    assert_eq!(&reply[12..16], &[45, 147, 162, 168]);
    assert_eq!(&reply[16..20], &[192, 168, 1, 9]);
    assert_eq!(reply[20], 3);
    assert_eq!(reply[21], 3);
    assert_eq!(&reply[28..], &udp[..28]);
    assert_eq!(sum(&reply[..20], 0), 0);
    assert_eq!(sum(&reply[20..], 0), 0);
}
#[test]
fn discord_directory_matcher_blocks_spoofing() {
    let dirs = vec![
        r"c:\users\tester\appdata\local\discord\".to_string(),
        r"c:\users\tester\appdata\local\vesktop\".to_string(),
    ];
    assert!(owners::is_discord_image(
        r"C:\Users\Tester\AppData\Local\Discord\app-1.0.9273\Discord.exe",
        &dirs
    ));
    assert!(owners::is_discord_image(
        r"C:\Users\Tester\AppData\Local\Discord\Update.exe",
        &dirs
    ));
    assert!(owners::is_discord_image(
        r"\\?\C:\Users\Tester\AppData\Local\Vesktop\Vesktop.exe",
        &dirs
    ));
    assert!(!owners::is_discord_image(
        r"C:\Users\Tester\AppData\Local\DiscordEvil\Discord.exe",
        &dirs
    ));
    assert!(!owners::is_discord_image(
        r"C:\Users\Tester\AppData\Local\Discord\malware.exe",
        &dirs
    ));
    assert!(!owners::is_discord_image(
        r"C:\Temp\Discord.exe",
        &dirs
    ));
}
#[test]
fn lso_tcp_segmentation_and_udp_mtu_enforcement() {
    // 1) Windows LSOv2 TCP super-packet (3000B payload, ip.TotalLength == 0)
    let payload: Vec<u8> = (0..3000).map(|i| (i * 31 + 7) as u8).collect();
    let mut tcp = vec![0u8; 40 + payload.len()];
    tcp[0] = 0x45;
    tcp[2..4].copy_from_slice(&0u16.to_be_bytes()); // LSOv2 zero total length!
    tcp[4..6].copy_from_slice(&100u16.to_be_bytes());
    tcp[8] = 64;
    tcp[9] = 6;
    tcp[12..16].copy_from_slice(&[192, 168, 1, 9]);
    tcp[16..20].copy_from_slice(&[162, 159, 138, 232]);
    tcp[20..22].copy_from_slice(&50000u16.to_be_bytes());
    tcp[22..24].copy_from_slice(&443u16.to_be_bytes());
    tcp[24..28].copy_from_slice(&1000u32.to_be_bytes());
    tcp[32] = 0x50;
    tcp[33] = 0x19; // ACK | PSH | FIN
    tcp[40..].copy_from_slice(&payload);
    assert!(Flow::from(&tcp, true).is_some());

    let mut segs: Vec<Vec<u8>> = Vec::new();
    let (sent, dropped) = packet::dispatch_outbound(
        &mut tcp,
        LOCAL,
        packet::TUNNEL_MTU,
        |s| {
            segs.push(s.to_vec());
            true
        },
        |_| panic!("unexpected ICMP for TCP"),
    );
    assert_eq!((sent, dropped), (3, 0));
    let mut joined = Vec::new();
    let mut expected_seq = 1000u32;
    for (i, s) in segs.iter().enumerate() {
        assert!(s.len() <= packet::TUNNEL_MTU);
        assert_eq!(u16::from_be_bytes([s[2], s[3]]) as usize, s.len());
        assert_eq!(u32::from_be_bytes([s[24], s[25], s[26], s[27]]), expected_seq);
        assert_eq!(sum(&s[..20], 0), 0);
        if i + 1 < segs.len() {
            assert_eq!(s[33] & 0x09, 0); // FIN & PSH cleared on non-final segments
        } else {
            assert_eq!(s[33], 0x19); // preserved on final segment
        }
        joined.extend_from_slice(&s[40..]);
        expected_seq += (s.len() - 40) as u32;
    }
    assert_eq!(joined, payload);

    // 2) Oversized DF=1 UDP packet emits ICMPv4 Type 3 Code 4 MTU=1320
    let mut udp_df = vec![0u8; 1450];
    udp_df[0] = 0x45;
    udp_df[2..4].copy_from_slice(&1450u16.to_be_bytes());
    udp_df[6] = 0x40; // DF=1
    udp_df[8] = 64;
    udp_df[9] = 17;
    udp_df[12..16].copy_from_slice(&[192, 168, 1, 9]);
    udp_df[16..20].copy_from_slice(&[162, 159, 136, 234]);
    udp_df[24..26].copy_from_slice(&1430u16.to_be_bytes());
    let mut icmps = Vec::new();
    let (s2, d2) = packet::dispatch_outbound(
        &mut udp_df,
        LOCAL,
        packet::TUNNEL_MTU,
        |_| panic!("DF=1 oversized UDP must not tunnel directly"),
        |r| icmps.push(r.to_vec()),
    );
    assert_eq!((s2, d2), (0, 0));
    assert_eq!(icmps.len(), 1);
    assert_eq!(icmps[0][20], 3);
    assert_eq!(icmps[0][21], 4);
    assert_eq!(u16::from_be_bytes([icmps[0][26], icmps[0][27]]), 1320);
    assert_eq!(sum(&icmps[0][..20], 0), 0);
    assert_eq!(sum(&icmps[0][20..], 0), 0);

    // 3) Oversized DF=0 UDP packet fragments cleanly under MTU and reassembles identically!
    let mut udp_frag = vec![0u8; 2000];
    udp_frag[0] = 0x45;
    udp_frag[2..4].copy_from_slice(&2000u16.to_be_bytes());
    udp_frag[4..6].copy_from_slice(&777u16.to_be_bytes());
    udp_frag[8] = 64;
    udp_frag[9] = 17;
    udp_frag[12..16].copy_from_slice(&[192, 168, 1, 9]);
    udp_frag[16..20].copy_from_slice(&[162, 159, 136, 234]);
    udp_frag[24..26].copy_from_slice(&1980u16.to_be_bytes());
    for (i, b) in udp_frag[28..].iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(19);
    }
    let orig_data = udp_frag[28..].to_vec();
    let mut frags = Vec::new();
    let (s3, d3) = packet::dispatch_outbound(
        &mut udp_frag,
        LOCAL,
        packet::TUNNEL_MTU,
        |f| {
            assert!(f.len() <= packet::TUNNEL_MTU);
            assert_eq!(sum(&f[..20], 0), 0);
            frags.push(f.to_vec());
            true
        },
        |_| panic!("unexpected ICMP for DF=0 UDP"),
    );
    assert_eq!((s3, d3), (2, 0));
    let mut reasm = fragments::Fragments::default();
    for f in &mut frags {
        assert_eq!(&f[12..16], &LOCAL);
        f[12..20].rotate_left(4); // simulate inbound dst == LOCAL for Fragments reassembler
    }
    assert!(reasm.push(&frags[0]).is_none());
    let full = reasm.push(&frags[1]).unwrap();
    assert_eq!(full.len(), 2000);
    assert_eq!(&full[16..20], &LOCAL);
    assert_eq!(&full[28..], orig_data.as_slice());
}
