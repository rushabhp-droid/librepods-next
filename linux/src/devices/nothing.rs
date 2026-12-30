use bluer::Address;
use librepods_bluetooth::att::{ATTHandles, ATTManager};
use librepods_core::models::{DeviceData, DeviceInformation, DeviceType, NothingInformation};
use librepods_core::settings::{load_devices_map, save_devices_map};
use librepods_ui::messages::BluetoothUIMessage;
use log::{debug, info};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::time::sleep;

pub struct NothingDevice {
    pub att_manager: ATTManager,
    #[allow(dead_code)]
    pub information: NothingInformation,
}

impl NothingDevice {
    pub async fn new(
        mac_address: Address,
        _ui_tx: mpsc::UnboundedSender<BluetoothUIMessage>,
    ) -> bluer::Result<Self> {
        let mut att_manager = ATTManager::new();
        att_manager.connect(mac_address).await?;

        let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();

        att_manager
            .register_listener(ATTHandles::NothingEverythingRead, tx)
            .await;

        let devices = load_devices_map();
        let device_key = mac_address.to_string();
        let information = if let Some(device_data) = devices.get(&device_key) {
            let info = device_data.information.clone();
            if let Some(DeviceInformation::Nothing(ref nothing_info)) = info {
                nothing_info.clone()
            } else {
                NothingInformation {
                    serial_number: String::new(),
                    firmware_version: String::new(),
                }
            }
        } else {
            NothingInformation {
                serial_number: String::new(),
                firmware_version: String::new(),
            }
        };

        // Request version information
        att_manager
            .write(
                ATTHandles::NothingEverything,
                &[
                    0x55, 0x20, 0x01, 0x42, 0xC0, 0x00, 0x00, 0x00, 0x00,
                    0x00, // something, idk
                ],
            )
            .await?;

        sleep(Duration::from_millis(100)).await;

        // Request serial number
        att_manager
            .write(
                ATTHandles::NothingEverything,
                &[0x55, 0x20, 0x01, 0x06, 0xC0, 0x00, 0x00, 0x13, 0x00, 0x00],
            )
            .await?;

        // let ui_tx_clone = ui_tx.clone();
        let mut information_l = information.clone();
        tokio::spawn(async move {
            while let Some(data) = rx.recv().await {
                if data.starts_with(&[0x55, 0x20, 0x01, 0x42, 0x40]) {
                    let Some(fw_bytes) = data.get(8..) else {
                        debug!(
                            "Truncated firmware version packet from Nothing device {}: {:?}",
                            mac_address, data
                        );
                        continue;
                    };
                    let firmware_version = String::from_utf8_lossy(fw_bytes).to_string();
                    info!(
                        "Received firmware version from Nothing device {}: {}",
                        mac_address, firmware_version
                    );
                    information_l.firmware_version = firmware_version;
                    let mut new_devices = load_devices_map();
                    let existing = new_devices.get(&device_key);
                    new_devices.insert(
                        device_key.clone(),
                        DeviceData {
                            name: existing
                                .map(|d| d.name.clone())
                                .unwrap_or_else(|| "Nothing Device".to_string()),
                            type_: existing
                                .map(|d| d.type_.clone())
                                .unwrap_or(DeviceType::Nothing),
                            information: Some(DeviceInformation::Nothing(information_l.clone())),
                        },
                    );
                    save_devices_map(&new_devices);
                } else if data.starts_with(&[0x55, 0x20, 0x01, 0x06, 0x40]) {
                    let serial_number_start_position =
                        data.iter().position(|&b| b == b'S').unwrap_or(8);
                    let serial_number_end = data
                        .iter()
                        .skip(serial_number_start_position)
                        .position(|&b| b == 0x0A)
                        .map(|pos| pos + serial_number_start_position)
                        .unwrap_or(data.len());
                    if data.get(serial_number_start_position + 1) == Some(&b'H')
                        && let Some(serial_bytes) =
                            data.get(serial_number_start_position..serial_number_end)
                    {
                        let serial_number = String::from_utf8_lossy(serial_bytes).to_string();
                        info!(
                            "Received serial number from Nothing device {}: {}",
                            mac_address, serial_number
                        );
                        information_l.serial_number = serial_number;
                        let mut new_devices = load_devices_map();
                        let existing = new_devices.get(&device_key);
                        new_devices.insert(
                            device_key.clone(),
                            DeviceData {
                                name: existing
                                    .map(|d| d.name.clone())
                                    .unwrap_or_else(|| "Nothing Device".to_string()),
                                type_: existing
                                    .map(|d| d.type_.clone())
                                    .unwrap_or(DeviceType::Nothing),
                                information: Some(DeviceInformation::Nothing(
                                    information_l.clone(),
                                )),
                            },
                        );
                        save_devices_map(&new_devices);
                    } else {
                        debug!(
                            "Serial number format unexpected from Nothing device {}: {:?}",
                            mac_address, data
                        );
                    }
                }

                debug!(
                    "Received data from (Nothing) device {}, data: {:?}",
                    mac_address, data
                );
            }
        });

        Ok(NothingDevice {
            att_manager,
            information,
        })
    }
}
