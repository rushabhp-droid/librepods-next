use bluer::{
    Address, AddressType, Error, Result,
    l2cap::{SeqPacket, Socket, SocketAddr},
};
use log::error;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::{Instant, sleep};

pub mod aacp;
pub mod att;
pub mod discovery;
pub mod le;
pub mod managers;

const L2CAP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const L2CAP_POLL_INTERVAL: Duration = Duration::from_millis(200);

pub(crate) async fn connect_seq_packet(addr: Address, psm: u16) -> Result<Arc<SeqPacket>> {
    let target_sa = SocketAddr::new(addr, AddressType::BrEdr, psm);
    let socket = match Socket::new_seq_packet() {
        Ok(s) => s,
        Err(e) => {
            error!("Failed to create L2CAP socket: {}", e);
            return Err(e.into());
        }
    };

    let seq_packet =
        match tokio::time::timeout(L2CAP_CONNECT_TIMEOUT, socket.connect(target_sa)).await {
            Ok(Ok(s)) => Arc::new(s),
            Ok(Err(e)) => {
                error!("L2CAP connect failed: {}", e);
                return Err(e.into());
            }
            Err(_) => {
                error!("L2CAP connect timed out");
                return Err(Error::from(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "L2CAP connect timed out",
                )));
            }
        };

    // Wait for connection to be fully established
    let start = Instant::now();
    loop {
        match seq_packet.peer_addr() {
            Ok(peer) if peer.cid != 0 => return Ok(seq_packet),
            Ok(_) => {}
            Err(e) => {
                if e.raw_os_error() == Some(107) {
                    // ENOTCONN
                    error!("Peer has disconnected during connection setup.");
                    return Err(e.into());
                }
                error!("Error getting peer address: {}", e);
            }
        }
        if start.elapsed() >= L2CAP_CONNECT_TIMEOUT {
            error!("Timed out waiting for L2CAP connection to be fully established.");
            return Err(Error::from(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "L2CAP connection establishment timed out",
            )));
        }
        sleep(L2CAP_POLL_INTERVAL).await;
    }
}
