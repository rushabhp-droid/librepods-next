use librepods_core::protocol_types::AACPEvent;

#[derive(Debug, Clone)]
pub enum BluetoothUIMessage {
    OpenWindow,
    Quit,
    DevicesUpdated,
    DeviceConnected(String),    // mac
    DeviceDisconnected(String), // mac
    AACPUIEvent(String, AACPEvent),
}
