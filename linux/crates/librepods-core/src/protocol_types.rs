use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ControlCommandStatus {
    pub identifier: ControlCommandIdentifiers,
    pub value: Vec<u8>,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ControlCommandIdentifiers {
    MicMode = 0x01,
    ButtonSendMode = 0x05,
    VoiceTrigger = 0x12,
    SingleClickMode = 0x14,
    DoubleClickMode = 0x15,
    ClickHoldMode = 0x16,
    DoubleClickInterval = 0x17,
    ClickHoldInterval = 0x18,
    ListeningModeConfigs = 0x1A,
    OneBudAncMode = 0x1B,
    CrownRotationDirection = 0x1C,
    ListeningMode = 0x0D,
    AutoAnswerMode = 0x1E,
    ChimeVolume = 0x1F,
    VolumeSwipeInterval = 0x23,
    CallManagementConfig = 0x24,
    VolumeSwipeMode = 0x25,
    AdaptiveVolumeConfig = 0x26,
    SoftwareMuteConfig = 0x27,
    ConversationDetectConfig = 0x28,
    Ssl = 0x29,
    HearingAid = 0x2C,
    AutoAncStrength = 0x2E,
    HpsGainSwipe = 0x2F,
    HrmState = 0x30,
    InCaseToneConfig = 0x31,
    SiriMultitoneConfig = 0x32,
    HearingAssistConfig = 0x33,
    AllowOffOption = 0x34,
    StemConfig = 0x39,
    SleepDetectionConfig = 0x35,
    AllowAutoConnect = 0x36,
    EarDetectionConfig = 0x0A,
    AutomaticConnectionConfig = 0x20,
    OwnsConnection = 0x06,
}

impl ControlCommandIdentifiers {
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0x01 => Some(Self::MicMode),
            0x05 => Some(Self::ButtonSendMode),
            0x12 => Some(Self::VoiceTrigger),
            0x14 => Some(Self::SingleClickMode),
            0x15 => Some(Self::DoubleClickMode),
            0x16 => Some(Self::ClickHoldMode),
            0x17 => Some(Self::DoubleClickInterval),
            0x18 => Some(Self::ClickHoldInterval),
            0x1A => Some(Self::ListeningModeConfigs),
            0x1B => Some(Self::OneBudAncMode),
            0x1C => Some(Self::CrownRotationDirection),
            0x0D => Some(Self::ListeningMode),
            0x1E => Some(Self::AutoAnswerMode),
            0x1F => Some(Self::ChimeVolume),
            0x23 => Some(Self::VolumeSwipeInterval),
            0x24 => Some(Self::CallManagementConfig),
            0x25 => Some(Self::VolumeSwipeMode),
            0x26 => Some(Self::AdaptiveVolumeConfig),
            0x27 => Some(Self::SoftwareMuteConfig),
            0x28 => Some(Self::ConversationDetectConfig),
            0x29 => Some(Self::Ssl),
            0x2C => Some(Self::HearingAid),
            0x2E => Some(Self::AutoAncStrength),
            0x2F => Some(Self::HpsGainSwipe),
            0x30 => Some(Self::HrmState),
            0x31 => Some(Self::InCaseToneConfig),
            0x32 => Some(Self::SiriMultitoneConfig),
            0x33 => Some(Self::HearingAssistConfig),
            0x34 => Some(Self::AllowOffOption),
            0x39 => Some(Self::StemConfig),
            0x35 => Some(Self::SleepDetectionConfig),
            0x36 => Some(Self::AllowAutoConnect),
            0x0A => Some(Self::EarDetectionConfig),
            0x20 => Some(Self::AutomaticConnectionConfig),
            0x06 => Some(Self::OwnsConnection),
            _ => None,
        }
    }
}

impl std::fmt::Display for ControlCommandIdentifiers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::MicMode => "Mic Mode",
            Self::ButtonSendMode => "Button Send Mode",
            Self::VoiceTrigger => "Voice Trigger",
            Self::SingleClickMode => "Single Click Mode",
            Self::DoubleClickMode => "Double Click Mode",
            Self::ClickHoldMode => "Click Hold Mode",
            Self::DoubleClickInterval => "Double Click Interval",
            Self::ClickHoldInterval => "Click Hold Interval",
            Self::ListeningModeConfigs => "Listening Mode Configs",
            Self::OneBudAncMode => "One Bud ANC Mode",
            Self::CrownRotationDirection => "Crown Rotation Direction",
            Self::ListeningMode => "Listening Mode",
            Self::AutoAnswerMode => "Auto Answer Mode",
            Self::ChimeVolume => "Chime Volume",
            Self::VolumeSwipeInterval => "Volume Swipe Interval",
            Self::CallManagementConfig => "Call Management Config",
            Self::VolumeSwipeMode => "Volume Swipe Mode",
            Self::AdaptiveVolumeConfig => "Adaptive Volume Config",
            Self::SoftwareMuteConfig => "Software Mute Config",
            Self::ConversationDetectConfig => "Conversation Detect Config",
            Self::Ssl => "SSL",
            Self::HearingAid => "Hearing Aid",
            Self::AutoAncStrength => "Auto ANC Strength",
            Self::HpsGainSwipe => "HPS Gain Swipe",
            Self::HrmState => "HRM State",
            Self::InCaseToneConfig => "In Case Tone Config",
            Self::SiriMultitoneConfig => "Siri Multitone Config",
            Self::HearingAssistConfig => "Hearing Assist Config",
            Self::AllowOffOption => "Allow Off Option",
            Self::StemConfig => "Stem Config",
            Self::SleepDetectionConfig => "Sleep Detection Config",
            Self::AllowAutoConnect => "Allow Auto Connect",
            Self::EarDetectionConfig => "Ear Detection Config",
            Self::AutomaticConnectionConfig => "Automatic Connection Config",
            Self::OwnsConnection => "Owns Connection",
        };
        write!(f, "{}", name)
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash)]
pub enum ProximityKeyType {
    Irk = 0x01,
    EncKey = 0x04,
}

impl ProximityKeyType {
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0x01 => Some(Self::Irk),
            0x04 => Some(Self::EncKey),
            _ => None,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StemPressType {
    SinglePress = 0x05,
    DoublePress = 0x06,
    TriplePress = 0x07,
    LongPress = 0x08,
}

impl StemPressType {
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0x05 => Some(Self::SinglePress),
            0x06 => Some(Self::DoublePress),
            0x07 => Some(Self::TriplePress),
            0x08 => Some(Self::LongPress),
            _ => None,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StemPressBudType {
    Left = 0x01,
    Right = 0x02,
}

impl StemPressBudType {
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0x01 => Some(Self::Left),
            0x02 => Some(Self::Right),
            _ => None,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSourceType {
    None = 0x00,
    Call = 0x01,
    Media = 0x02,
}

impl AudioSourceType {
    pub fn from_u8(value: u8) -> Option<Self> {
        match value {
            0x00 => Some(Self::None),
            0x01 => Some(Self::Call),
            0x02 => Some(Self::Media),
            _ => None,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryComponent {
    Headphone = 1,
    Left = 4,
    Right = 2,
    Case = 8,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatteryStatus {
    Charging = 1,
    NotCharging = 2,
    Disconnected = 4,
    OptimizedCharging = 5,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarDetectionStatus {
    InEar = 0x00,
    OutOfEar = 0x01,
    InCase = 0x02,
    Disconnected = 0x03,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioSource {
    pub mac: String,
    pub r#type: AudioSourceType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryInfo {
    pub component: BatteryComponent,
    pub level: u8,
    pub status: BatteryStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeBatteryUpdate {
    pub battery_l: Option<u8>,
    pub battery_l_status: Option<BatteryStatus>,
    pub battery_r: Option<u8>,
    pub battery_r_status: Option<BatteryStatus>,
    pub battery_c: Option<u8>,
    pub battery_c_status: Option<BatteryStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedDevice {
    pub mac: String,
    pub info1: u8,
    pub info2: u8,
    pub r#type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicrophoneFrame {
    pub timestamp: u32,
    pub access_unit: Vec<u8>,
}

/// Parses incoming AACP `MICROPHONE_STREAM` (`0x58`) packets into ordered AAC-ELD access units.
/// Only packets with `packet[6] == 0x01 && packet[7] == 0x00` carry audio frames.
pub fn parse_microphone_stream_packet(packet: &[u8]) -> Vec<MicrophoneFrame> {
    if packet.len() < 22 || packet[4] != 0x58 {
        return Vec::new();
    }
    if packet[6] != 0x01 || packet[7] != 0x00 {
        return Vec::new();
    }

    let mut frames = Vec::new();
    let mut offset = 22;
    while offset + 5 <= packet.len() {
        let timestamp = u32::from_le_bytes([
            packet[offset],
            packet[offset + 1],
            packet[offset + 2],
            packet[offset + 3],
        ]);
        let length = packet[offset + 4] as usize;
        let start = offset + 5;
        let end = start + length;
        if end > packet.len() {
            break;
        }
        frames.push(MicrophoneFrame {
            timestamp,
            access_unit: packet[start..end].to_vec(),
        });
        offset = end;
    }
    frames
}

pub const HEADPHONE_ACCOMMODATION_PACKET_LEN: usize = 140;
pub const HEADPHONE_ACCOMMODATION_BANDS: usize = 8;

/// Three-band Custom Equalizer state (AACP opcode `0x63`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CustomEq {
    pub enabled: bool,
    pub low: u8,
    pub mid: u8,
    pub high: u8,
}

impl Default for CustomEq {
    fn default() -> Self {
        Self {
            enabled: false,
            low: 50,
            mid: 50,
            high: 50,
        }
    }
}

impl CustomEq {
    pub const fn new_clamped(enabled: bool, low: u8, mid: u8, high: u8) -> Self {
        Self {
            enabled,
            low: if low > 100 { 100 } else { low },
            mid: if mid > 100 { 100 } else { mid },
            high: if high > 100 { 100 } else { high },
        }
    }

    pub const fn state_byte(self) -> u8 {
        if self.enabled { 0x02 } else { 0x01 }
    }

    /// Encodes the AACP data payload (excluding the 4-byte `[0x04, 0x00, 0x04, 0x00]` header).
    pub const fn to_packet_payload(self) -> [u8; 9] {
        [
            0x63,
            0x00,
            0x05,
            0x00,
            0x01,
            self.state_byte(),
            self.low,
            self.mid,
            self.high,
        ]
    }

    /// Parses a full AACP `0x63` packet (including the 4-byte header).
    pub fn from_packet(packet: &[u8]) -> Option<Self> {
        if packet.len() < 13 || packet[4] != 0x63 {
            return None;
        }
        let data = &packet[6..];
        let _length = u16::from_le_bytes([data[0], data[1]]);
        let state = data[3];
        let low = data[4].min(100);
        let mid = data[5].min(100);
        let high = data[6].min(100);
        Some(Self {
            enabled: state == 0x02,
            low,
            mid,
            high,
        })
    }
}

/// Eight-band Headphone Accommodations EQ state (AACP opcode `0x53`).
///
/// Flag byte order uses `packet[10] = eq_on_media` and `packet[11] = eq_on_phone`
/// consistently for both parsing and encoding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeadphoneAccommodation {
    pub eq_on_media: bool,
    pub eq_on_phone: bool,
    pub bands: [f32; HEADPHONE_ACCOMMODATION_BANDS],
}

impl Default for HeadphoneAccommodation {
    fn default() -> Self {
        Self {
            eq_on_media: false,
            eq_on_phone: false,
            bands: [0.0; HEADPHONE_ACCOMMODATION_BANDS],
        }
    }
}

impl HeadphoneAccommodation {
    /// Parses a full 140-byte AACP `0x53` packet (including the 4-byte header).
    pub fn from_packet(packet: &[u8]) -> Option<Self> {
        if packet.len() != HEADPHONE_ACCOMMODATION_PACKET_LEN
            || packet[4] != 0x53
            || packet[6] != 0x84
        {
            return None;
        }
        let eq_on_media = packet[10] == 0x01;
        let eq_on_phone = packet[11] == 0x01;
        let mut bands = [0.0f32; HEADPHONE_ACCOMMODATION_BANDS];
        for (i, slot) in bands.iter_mut().enumerate() {
            let start = 12 + i * 4;
            let bytes: [u8; 4] = packet.get(start..start + 4)?.try_into().ok()?;
            let val = f32::from_le_bytes(bytes);
            if !val.is_finite() {
                return None;
            }
            *slot = val;
        }
        Some(Self {
            eq_on_media,
            eq_on_phone,
            bands,
        })
    }

    /// Encodes a full 140-byte AACP `0x53` packet (including the 4-byte header).
    pub fn to_packet(&self) -> [u8; HEADPHONE_ACCOMMODATION_PACKET_LEN] {
        let mut pkt = [0u8; HEADPHONE_ACCOMMODATION_PACKET_LEN];
        pkt[..12].copy_from_slice(&[
            0x04,
            0x00,
            0x04,
            0x00,
            0x53,
            0x00,
            0x84,
            0x00,
            0x02,
            0x02,
            if self.eq_on_media { 0x01 } else { 0x02 },
            if self.eq_on_phone { 0x01 } else { 0x02 },
        ]);
        for block in 0..4 {
            let block_offset = 12 + block * HEADPHONE_ACCOMMODATION_BANDS * 4;
            for (i, &band) in self.bands.iter().enumerate() {
                let start = block_offset + i * 4;
                let safe_band = if band.is_finite() { band } else { 0.0 };
                pkt[start..start + 4].copy_from_slice(&safe_band.to_le_bytes());
            }
        }
        pkt
    }
}

#[derive(Debug, Clone)]
pub enum AACPEvent {
    BatteryInfo(Vec<BatteryInfo>),
    ControlCommand(ControlCommandStatus),
    EarDetection(Vec<EarDetectionStatus>, Vec<EarDetectionStatus>),
    ConversationalAwareness(u8),
    ProximityKeys(Vec<(u8, Vec<u8>)>),
    AudioSource(AudioSource),
    ConnectedDevices(Vec<ConnectedDevice>, Vec<ConnectedDevice>),
    OwnershipToFalseRequest { reason_reverse_tapped: bool },
    ShowNearbyUI,
    CustomEq(CustomEq),
    HeadphoneAccommodation(HeadphoneAccommodation),
    StemPress(StemPressType, StemPressBudType),
    InformationUpdated,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AirPodsLEKeys {
    pub irk: String,
    pub enc_key: String,
}

/// Parses a colon-separated 6-byte MAC address in reversed (little-endian) byte order.
pub fn parse_mac_reversed(mac: &str) -> Option<[u8; 6]> {
    let mut out = [0u8; 6];
    let mut count = 0usize;
    for part in mac.split(':') {
        if count >= 6 {
            return None;
        }
        let byte = u8::from_str_radix(part, 16).ok()?;
        out[5 - count] = byte;
        count += 1;
    }
    (count == 6).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mac_reversed_without_allocating() {
        assert_eq!(parse_mac_reversed("not-a-mac"), None);
        assert_eq!(parse_mac_reversed("AA:BB:CC:DD:EE"), None);
        assert_eq!(parse_mac_reversed("AA:BB:CC:DD:EE:FF:00"), None);
        assert_eq!(parse_mac_reversed("AA:BB:CC:DD:EE:ZZ"), None);
        assert_eq!(
            parse_mac_reversed("D0:57:7E:D8:01:84"),
            Some([0x84, 0x01, 0xD8, 0x7E, 0x57, 0xD0])
        );
    }

    #[test]
    fn parses_microphone_stream_packet_frames() {
        let mut packet = vec![0u8; 22];
        packet[0..4].copy_from_slice(&[0x04, 0x00, 0x04, 0x00]);
        packet[4] = 0x58;
        packet[6] = 0x01;
        packet[7] = 0x00;

        // Frame 1: timestamp=100, payload=[0xAA, 0xBB, 0xCC]
        packet.extend_from_slice(&100u32.to_le_bytes());
        packet.push(3);
        packet.extend_from_slice(&[0xAA, 0xBB, 0xCC]);

        // Frame 2: timestamp=200, payload=[0x11, 0x22]
        packet.extend_from_slice(&200u32.to_le_bytes());
        packet.push(2);
        packet.extend_from_slice(&[0x11, 0x22]);

        let frames = parse_microphone_stream_packet(&packet);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].timestamp, 100);
        assert_eq!(frames[0].access_unit, vec![0xAA, 0xBB, 0xCC]);
        assert_eq!(frames[1].timestamp, 200);
        assert_eq!(frames[1].access_unit, vec![0x11, 0x22]);
    }

    #[test]
    fn ignores_invalid_or_truncated_microphone_stream_packets() {
        assert!(parse_microphone_stream_packet(&[0x04, 0x00, 0x04, 0x00, 0x58]).is_empty());

        let mut wrong_flags = vec![0u8; 27];
        wrong_flags[4] = 0x58;
        wrong_flags[6] = 0x02;
        assert!(parse_microphone_stream_packet(&wrong_flags).is_empty());

        // Length extends past packet end
        let mut truncated = vec![0u8; 22];
        truncated[4] = 0x58;
        truncated[6] = 0x01;
        truncated[7] = 0x00;
        truncated.extend_from_slice(&1u32.to_le_bytes());
        truncated.push(10);
        truncated.extend_from_slice(&[0x01, 0x02]);
        assert!(parse_microphone_stream_packet(&truncated).is_empty());
    }

    #[test]
    fn custom_eq_round_trip_and_bounds() {
        let eq = CustomEq::new_clamped(true, 25, 140, 80);
        assert_eq!(eq.mid, 100);
        assert_eq!(eq.state_byte(), 0x02);

        let payload = eq.to_packet_payload();
        let mut full = vec![0x04, 0x00, 0x04, 0x00];
        full.extend_from_slice(&payload);
        assert_eq!(CustomEq::from_packet(&full), Some(eq));

        let disabled = CustomEq::default();
        assert_eq!(disabled.state_byte(), 0x01);
        assert_eq!(disabled.low, 50);

        // Wrong opcode or truncated packet
        assert_eq!(CustomEq::from_packet(&full[..12]), None);
        let mut wrong_op = full;
        wrong_op[4] = 0x64;
        assert_eq!(CustomEq::from_packet(&wrong_op), None);
    }

    #[test]
    fn headphone_accommodation_round_trip_uses_consistent_media_phone_order() {
        let ha = HeadphoneAccommodation {
            eq_on_media: true,
            eq_on_phone: false,
            bands: [-6.0, -3.5, 0.0, 1.5, 3.0, 4.5, 2.0, -1.0],
        };
        let pkt = ha.to_packet();
        assert_eq!(pkt.len(), HEADPHONE_ACCOMMODATION_PACKET_LEN);
        assert_eq!(pkt[4], 0x53);
        assert_eq!(pkt[6], 0x84);
        assert_eq!(pkt[10], 0x01); // media
        assert_eq!(pkt[11], 0x02); // phone

        let parsed = HeadphoneAccommodation::from_packet(&pkt).expect("valid 0x53 packet");
        assert_eq!(parsed, ha);

        // Reject wrong length, wrong id, and non-finite floats
        assert_eq!(HeadphoneAccommodation::from_packet(&pkt[..100]), None);
        let mut bad_id = pkt;
        bad_id[6] = 0x85;
        assert_eq!(HeadphoneAccommodation::from_packet(&bad_id), None);
        let mut bad_float = pkt;
        bad_float[12..16].copy_from_slice(&f32::NAN.to_le_bytes());
        assert_eq!(HeadphoneAccommodation::from_packet(&bad_float), None);
    }
}
