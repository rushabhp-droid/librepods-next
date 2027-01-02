use librepods_core::protocol_types::AACPEvent;

#[derive(Debug, Clone)]
pub enum BluetoothUIMessage {
    OpenWindow,
    Quit,
    DevicesUpdated,
    DeviceConnected(String),    // mac
    DeviceDisconnected(String), // mac
    AACPUIEvent(String, AACPEvent),
    ShowTakeoverNotification {
        mac: String,
        peer_name: Option<String>,
        reversed: bool,
    },
    ClearTakeoverNotification(String),
}
