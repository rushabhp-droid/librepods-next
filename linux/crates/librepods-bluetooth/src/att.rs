use bluer::l2cap::{SeqPacket, Socket, SocketAddr};
use bluer::{Address, AddressType, Error, Result};
use hex;
use log::{debug, error, info};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinSet;
use tokio::time::{Duration, Instant, sleep};

const PSM_ATT: u16 = 0x001F;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(200);

const OPCODE_ERROR_RESPONSE: u8 = 0x01;
#[allow(dead_code)]
const OPCODE_READ_REQUEST: u8 = 0x0A;
const OPCODE_READ_RESPONSE: u8 = 0x0B;
const OPCODE_WRITE_REQUEST: u8 = 0x12;
const OPCODE_WRITE_RESPONSE: u8 = 0x13;
const OPCODE_HANDLE_VALUE_NTF: u8 = 0x1B;
const RESPONSE_TIMEOUT: u64 = 5000;

#[allow(dead_code)]
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ATTHandles {
    AirPodsTransparency = 0x18,
    AirPodsLoudSoundReduction = 0x1B,
    AirPodsHearingAid = 0x2A,
    NothingEverything = 0x8002,
    NothingEverythingRead = 0x8005, // for some reason, and not the same as the write handle
}

#[allow(dead_code)]
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ATTCCCDHandles {
    Transparency = ATTHandles::AirPodsTransparency as u16 + 1,
    LoudSoundReduction = ATTHandles::AirPodsLoudSoundReduction as u16 + 1,
    HearingAid = ATTHandles::AirPodsHearingAid as u16 + 1,
}

impl TryFrom<ATTHandles> for ATTCCCDHandles {
    type Error = Error;

    fn try_from(handle: ATTHandles) -> std::result::Result<Self, Self::Error> {
        match handle {
            ATTHandles::AirPodsTransparency => Ok(ATTCCCDHandles::Transparency),
            ATTHandles::AirPodsLoudSoundReduction => Ok(ATTCCCDHandles::LoudSoundReduction),
            ATTHandles::AirPodsHearingAid => Ok(ATTCCCDHandles::HearingAid),
            ATTHandles::NothingEverything | ATTHandles::NothingEverythingRead => {
                Err(Error::from(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("No CCCD exists for ATT handle {handle:?}"),
                )))
            }
        }
    }
}

struct ATTManagerState {
    sender: Option<mpsc::Sender<Vec<u8>>>,
    listeners: HashMap<u16, Vec<mpsc::UnboundedSender<Vec<u8>>>>,
}

impl ATTManagerState {
    fn new() -> Self {
        ATTManagerState {
            sender: None,
            listeners: HashMap::new(),
        }
    }
}

type AttResponse = (u8, Vec<u8>);

#[derive(Clone)]
pub struct ATTManager {
    state: Arc<Mutex<ATTManagerState>>,
    request_lock: Arc<Mutex<()>>,
    response_rx: Arc<Mutex<mpsc::UnboundedReceiver<AttResponse>>>,
    response_tx: mpsc::UnboundedSender<AttResponse>,
    tasks: Arc<Mutex<JoinSet<()>>>,
}

impl ATTManager {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        ATTManager {
            state: Arc::new(Mutex::new(ATTManagerState::new())),
            request_lock: Arc::new(Mutex::new(())),
            response_rx: Arc::new(Mutex::new(rx)),
            response_tx: tx,
            tasks: Arc::new(Mutex::new(JoinSet::new())),
        }
    }

    pub async fn connect(&mut self, addr: Address) -> Result<()> {
        info!(
            "ATTManager connecting to {} on PSM {:#06X}...",
            addr, PSM_ATT
        );
        let target_sa = SocketAddr::new(addr, AddressType::BrEdr, PSM_ATT);

        let socket = Socket::new_seq_packet()?;
        let seq_packet_result =
            tokio::time::timeout(CONNECT_TIMEOUT, socket.connect(target_sa)).await;
        let seq_packet = match seq_packet_result {
            Ok(Ok(s)) => Arc::new(s),
            Ok(Err(e)) => {
                error!("L2CAP connect failed: {}", e);
                return Err(e.into());
            }
            Err(_) => {
                error!("L2CAP connect timed out");
                return Err(Error::from(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "Connection timeout",
                )));
            }
        };

        // Wait for connection to be fully established
        let start = Instant::now();
        loop {
            match seq_packet.peer_addr() {
                Ok(peer) if peer.cid != 0 => break,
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
            if start.elapsed() >= CONNECT_TIMEOUT {
                error!("Timed out waiting for L2CAP connection to be fully established.");
                return Err(Error::from(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "Connection timeout",
                )));
            }
            sleep(POLL_INTERVAL).await;
        }

        info!("L2CAP connection established with {}", addr);

        let (tx, rx) = mpsc::channel(128);
        let state = ATTManagerState::new();
        {
            let mut s = self.state.lock().await;
            *s = state;
            s.sender = Some(tx);
        }

        let state_arc = self.state.clone();
        let response_tx = self.response_tx.clone();
        let mut tasks = self.tasks.lock().await;
        tasks.abort_all();
        tasks.spawn(recv_thread(state_arc, response_tx, seq_packet.clone()));
        tasks.spawn(send_thread(rx, seq_packet));

        Ok(())
    }

    pub async fn disconnect(&self) {
        self.tasks.lock().await.abort_all();
        let mut state = self.state.lock().await;
        state.sender = None;
    }

    pub async fn register_listener(&self, handle: ATTHandles, tx: mpsc::UnboundedSender<Vec<u8>>) {
        let mut state = self.state.lock().await;
        state.listeners.entry(handle as u16).or_default().push(tx);
    }

    #[allow(dead_code)]
    pub async fn enable_notifications(&self, handle: ATTHandles) -> Result<()> {
        let cccd = ATTCCCDHandles::try_from(handle)?;
        self.write_cccd(cccd, &[0x01, 0x00]).await
    }

    #[allow(dead_code)]
    pub async fn read(&self, handle: ATTHandles) -> Result<Vec<u8>> {
        let lsb = (handle as u16 & 0xFF) as u8;
        let msb = ((handle as u16 >> 8) & 0xFF) as u8;
        let pdu = vec![OPCODE_READ_REQUEST, lsb, msb];
        self.request(&pdu, OPCODE_READ_RESPONSE).await
    }

    pub async fn write(&self, handle: ATTHandles, value: &[u8]) -> Result<()> {
        let lsb = (handle as u16 & 0xFF) as u8;
        let msb = ((handle as u16 >> 8) & 0xFF) as u8;
        let mut pdu = vec![OPCODE_WRITE_REQUEST, lsb, msb];
        pdu.extend_from_slice(value);
        self.request(&pdu, OPCODE_WRITE_RESPONSE).await?;
        Ok(())
    }

    #[allow(dead_code)]
    async fn write_cccd(&self, handle: ATTCCCDHandles, value: &[u8]) -> Result<()> {
        let lsb = (handle as u16 & 0xFF) as u8;
        let msb = ((handle as u16 >> 8) & 0xFF) as u8;
        let mut pdu = vec![OPCODE_WRITE_REQUEST, lsb, msb];
        pdu.extend_from_slice(value);
        self.request(&pdu, OPCODE_WRITE_RESPONSE).await?;
        Ok(())
    }

    async fn request(&self, pdu: &[u8], expected_opcode: u8) -> Result<Vec<u8>> {
        let _req_guard = self.request_lock.lock().await;
        // Drain any stale responses left over from an earlier timed-out request.
        {
            let mut rx = self.response_rx.lock().await;
            while rx.try_recv().is_ok() {}
        }
        self.send_packet(pdu).await?;
        self.read_response(expected_opcode).await
    }

    async fn send_packet(&self, data: &[u8]) -> Result<()> {
        let sender = {
            let state = self.state.lock().await;
            state.sender.clone()
        };
        if let Some(sender) = sender {
            sender.send(data.to_vec()).await.map_err(|e| {
                error!("Failed to send packet to channel: {}", e);
                Error::from(std::io::Error::new(
                    std::io::ErrorKind::NotConnected,
                    "L2CAP send channel closed",
                ))
            })
        } else {
            error!("Cannot send packet, sender is not available.");
            Err(Error::from(std::io::Error::new(
                std::io::ErrorKind::NotConnected,
                "L2CAP stream not connected",
            )))
        }
    }

    async fn read_response(&self, expected_opcode: u8) -> Result<Vec<u8>> {
        debug!(
            "Waiting for ATT response opcode {:#04X}...",
            expected_opcode
        );
        let mut rx = self.response_rx.lock().await;
        let deadline = tokio::time::sleep(Duration::from_millis(RESPONSE_TIMEOUT));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => {
                    return Err(Error::from(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "Response timeout",
                    )));
                }
                msg = rx.recv() => {
                    let Some((opcode, payload)) = msg else {
                        return Err(Error::from(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "Response channel closed",
                        )));
                    };
                    if let Some(result) = parse_att_response(opcode, payload, expected_opcode) {
                        return result;
                    }
                    debug!(
                        "Ignoring unexpected ATT response opcode {:#04X} while waiting for {:#04X}",
                        opcode, expected_opcode
                    );
                }
            }
        }
    }
}

impl Default for ATTManager {
    fn default() -> Self {
        Self::new()
    }
}

fn parse_att_response(
    opcode: u8,
    payload: Vec<u8>,
    expected_opcode: u8,
) -> Option<Result<Vec<u8>>> {
    if opcode == OPCODE_ERROR_RESPONSE {
        let err_msg = if payload.len() >= 4 {
            let req_op = payload[0];
            let handle = u16::from_le_bytes([payload[1], payload[2]]);
            let code = payload[3];
            format!("ATT error response: req={req_op:#04X} handle={handle:#06X} code={code:#04X}")
        } else {
            format!("ATT error response: {}", hex::encode(&payload))
        };
        return Some(Err(Error::from(std::io::Error::other(err_msg))));
    }
    if opcode == expected_opcode {
        return Some(Ok(payload));
    }
    None
}

async fn recv_thread(
    state_arc: Arc<Mutex<ATTManagerState>>,
    response_tx: mpsc::UnboundedSender<AttResponse>,
    sp: Arc<SeqPacket>,
) {
    let mut buf = vec![0u8; 1024];
    loop {
        match sp.recv(&mut buf).await {
            Ok(0) => {
                info!("Remote closed the connection.");
                break;
            }
            Ok(n) => {
                let data = &buf[..n];
                debug!("Received {} bytes: {}", n, hex::encode(data));
                if data.is_empty() {
                    continue;
                }
                if data[0] == OPCODE_HANDLE_VALUE_NTF {
                    // Notification requires opcode + 2-byte handle
                    if data.len() < 3 {
                        debug!("Truncated ATT notification: {}", hex::encode(data));
                        continue;
                    }
                    let handle = (data[1] as u16) | ((data[2] as u16) << 8);
                    let value = data[3..].to_vec();
                    let state = state_arc.lock().await;
                    if let Some(listeners) = state.listeners.get(&handle) {
                        for listener in listeners {
                            let _ = listener.send(value.clone());
                        }
                    }
                } else {
                    let _ = response_tx.send((data[0], data[1..].to_vec()));
                }
            }
            Err(e) => {
                error!("read error: {}", e);
                break;
            }
        }
    }
    let mut state = state_arc.lock().await;
    state.sender = None;
}

async fn send_thread(mut rx: mpsc::Receiver<Vec<u8>>, sp: Arc<SeqPacket>) {
    while let Some(data) = rx.recv().await {
        if let Err(e) = sp.send(&data).await {
            error!("Failed to send data: {}", e);
            break;
        }
        debug!("Sent {} bytes: {}", data.len(), hex::encode(&data));
    }
    info!("send thread finished.");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn try_from_att_handle_rejects_nothing_handles() {
        assert_eq!(
            ATTCCCDHandles::try_from(ATTHandles::AirPodsTransparency).unwrap(),
            ATTCCCDHandles::Transparency
        );
        assert!(ATTCCCDHandles::try_from(ATTHandles::NothingEverything).is_err());
        assert!(ATTCCCDHandles::try_from(ATTHandles::NothingEverythingRead).is_err());
    }

    #[test]
    fn parse_att_response_validates_opcode_and_errors() {
        assert_eq!(
            parse_att_response(OPCODE_WRITE_RESPONSE, vec![], OPCODE_WRITE_RESPONSE)
                .unwrap()
                .unwrap(),
            Vec::<u8>::new()
        );
        assert_eq!(
            parse_att_response(OPCODE_READ_RESPONSE, vec![1, 2, 3], OPCODE_READ_RESPONSE)
                .unwrap()
                .unwrap(),
            vec![1, 2, 3]
        );
        assert!(parse_att_response(OPCODE_WRITE_RESPONSE, vec![], OPCODE_READ_RESPONSE).is_none());
        assert!(
            parse_att_response(
                OPCODE_ERROR_RESPONSE,
                vec![OPCODE_WRITE_REQUEST, 0x18, 0x00, 0x03],
                OPCODE_WRITE_RESPONSE,
            )
            .unwrap()
            .is_err()
        );
    }
}
