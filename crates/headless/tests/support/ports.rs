use std::{
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    sync::Mutex,
};

pub const EPHEMERAL_START: u16 = 32768;

const RESERVABLE_START: u16 = 20000;

pub fn free_address() -> String {
    static CLAIMS: Mutex<Vec<UdpSocket>> = Mutex::new(Vec::new());
    let mut claims = CLAIMS.lock().unwrap();
    let span = u32::from(EPHEMERAL_START - RESERVABLE_START);
    let first = std::process::id()
        .wrapping_mul(64)
        .wrapping_add(u32::try_from(claims.len()).unwrap());
    for offset in 0..span {
        let step = u16::try_from(first.wrapping_add(offset) % span).unwrap();
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, RESERVABLE_START + step));
        let Ok(claim) = UdpSocket::bind(address) else {
            continue;
        };
        #[cfg(not(windows))]
        let free = std::net::TcpStream::connect(address).is_err();
        #[cfg(windows)]
        let free = tokio::net::TcpSocket::new_v4()
            .unwrap()
            .bind(address)
            .is_ok();
        if free {
            claims.push(claim);
            return address.to_string();
        }
    }
    panic!("no free port below the ephemeral range");
}
