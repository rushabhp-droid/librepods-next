use aes::Aes128;
use aes::cipher::Array;
use aes::cipher::{BlockCipherDecrypt, KeyInit};
use bluer::monitor::{Monitor, MonitorEvent, Pattern};
use bluer::{Address, Session};
use futures::StreamExt;
use hex;
use librepods_core::crypto::ah;
use librepods_core::models::{DeviceInformation, DeviceType};
use librepods_core::protocol_types::{BatteryStatus, LeBatteryUpdate, parse_mac_reversed};
use librepods_core::settings::{load_devices_map, load_preferences_map};
use log::{debug, info};
use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinSet;

const CONNECT_RETRY_COOLDOWN: Duration = Duration::from_secs(15);
const MAX_FAILED_MACS: usize = 256;

fn has_any_airpods_irk(devices: &HashMap<String, librepods_core::models::DeviceData>) -> bool {
    devices.values().any(|device_data| {
        device_data.type_ == DeviceType::AirPods
            && matches!(
                &device_data.information,
                Some(DeviceInformation::AirPods(info))
                    if hex::decode(&info.le_keys.irk).is_ok_and(|bytes| bytes.len() == 16)
            )
    })
}

fn insert_failed_mac_bounded(failed_macs: &mut HashSet<Address>, addr: Address) {
    if failed_macs.len() >= MAX_FAILED_MACS {
        failed_macs.clear();
        failed_macs.shrink_to_fit();
    }
    failed_macs.insert(addr);
}

#[derive(Default)]
struct ConnectGuard {
    in_flight: HashSet<Address>,
    last_failed: HashMap<Address, Instant>,
}

impl ConnectGuard {
    fn prune_expired(&mut self, now: Instant, cooldown: Duration) {
        self.last_failed
            .retain(|_, t| now.saturating_duration_since(*t) < cooldown);
    }

    fn can_attempt(&self, addr: Address, now: Instant, cooldown: Duration) -> bool {
        if self.in_flight.contains(&addr) {
            return false;
        }
        self.last_failed
            .get(&addr)
            .is_none_or(|t| now.saturating_duration_since(*t) >= cooldown)
    }

    fn try_begin(&mut self, addr: Address, now: Instant, cooldown: Duration) -> bool {
        self.prune_expired(now, cooldown);
        if !self.can_attempt(addr, now, cooldown) {
            return false;
        }
        self.in_flight.insert(addr)
    }

    fn finish(&mut self, addr: Address, succeeded: bool, now: Instant) {
        self.in_flight.remove(&addr);
        if succeeded {
            self.last_failed.remove(&addr);
        } else {
            self.last_failed.insert(addr, now);
        }
        if self.last_failed.is_empty() {
            self.last_failed.shrink_to_fit();
        }
    }
}

fn decrypt_with_cipher(cipher: &Aes128, data: &[u8; 16]) -> [u8; 16] {
    let mut block = Array::from(*data);
    cipher.decrypt_block(&mut block);
    block.into()
}

fn verify_rpa(addr: &str, irk: &[u8; 16]) -> bool {
    let Some(rpa) = parse_mac_reversed(addr) else {
        return false;
    };
    let prand: [u8; 3] = [rpa[3], rpa[4], rpa[5]];
    let hash: [u8; 3] = [rpa[0], rpa[1], rpa[2]];
    let computed_hash = ah(irk, &prand);
    debug!(
        "Verifying RPA: addr={}, hash={:?}, computed_hash={:?}",
        addr, hash, computed_hash
    );
    hash == computed_hash
}

pub async fn start_le_monitor(
    battery_tx: Option<tokio::sync::mpsc::UnboundedSender<LeBatteryUpdate>>,
    mut pause_rx: watch::Receiver<bool>,
) -> bluer::Result<()> {
    let session = Session::new().await?;
    let adapter = session.default_adapter().await?;
    let mm = adapter.monitor().await?;

    let pattern = Pattern {
        data_type: 0xFF, // Manufacturer specific data
        start_position: 0,
        content: vec![0x4C, 0x00], // Apple manufacturer ID (76) in LE
    };

    let connect_guard = Arc::new(Mutex::new(ConnectGuard::default()));

    loop {
        if *pause_rx.borrow_and_update() {
            debug!("LE monitor paused while AirPods are connected");
            while *pause_rx.borrow_and_update() {
                if pause_rx.changed().await.is_err() {
                    return Ok(());
                }
            }
            debug!("Resuming LE monitor after AirPods disconnected");
        }

        let all_devices = tokio::task::spawn_blocking(load_devices_map)
            .await
            .unwrap_or_default();
        if !has_any_airpods_irk(&all_devices) {
            debug!("No AirPods IRK keys found; sleeping LE monitor in low-power idle");
            tokio::select! {
                res = pause_rx.changed() => {
                    if res.is_err() {
                        return Ok(());
                    }
                }
                () = tokio::time::sleep(Duration::from_secs(60)) => {}
            }
            continue;
        }
        let mut verified_macs: HashMap<Address, String> = HashMap::new();
        let mut failed_macs: HashSet<Address> = HashSet::new();
        let mut watched_macs: HashSet<Address> = HashSet::new();
        let mut watcher_tasks: JoinSet<()> = JoinSet::new();

        let mut monitor_handle = mm
            .register(Monitor {
                monitor_type: bluer::monitor::Type::OrPatterns,
                rssi_low_threshold: None,
                rssi_high_threshold: None,
                rssi_low_timeout: None,
                rssi_high_timeout: None,
                rssi_sampling_period: None,
                patterns: Some(vec![pattern.clone()]),
                ..Default::default()
            })
            .await?;

        debug!("Started LE monitor");

        let paused = loop {
            let mevt = tokio::select! {
                res = pause_rx.changed() => {
                    match res {
                        Ok(()) if *pause_rx.borrow_and_update() => break true,
                        Ok(()) => continue,
                        Err(_) => {
                            watcher_tasks.abort_all();
                            return Ok(());
                        }
                    }
                }
                evt = monitor_handle.next() => match evt {
                    Some(e) => e,
                    None => break false,
                },
            };

            if let MonitorEvent::DeviceFound(devid) = mevt {
                let adapter_monitor_clone = adapter.clone();
                let dev = adapter_monitor_clone.device(devid.device)?;
                let addr = dev.address();
                let addr_str = addr.to_string();

                let matched_airpods_mac: Option<String>;
                let mut matched_enc_key: Option<[u8; 16]> = None;

                if let Some(airpods_mac) = verified_macs.get(&addr) {
                    matched_airpods_mac = Some(airpods_mac.clone());
                } else if failed_macs.contains(&addr) {
                    continue;
                } else {
                    debug!("Checking RPA for device: {}", addr_str);
                    let mut found_mac = None;
                    for (airpods_mac, device_data) in &all_devices {
                        if device_data.type_ == DeviceType::AirPods
                            && let Some(DeviceInformation::AirPods(info)) = &device_data.information
                            && let Ok(irk_bytes) = hex::decode(&info.le_keys.irk)
                            && let Ok(irk) = <[u8; 16]>::try_from(irk_bytes.as_slice())
                        {
                            debug!(
                                "Verifying RPA {} for airpods MAC {} (IRK len={})",
                                addr_str,
                                airpods_mac,
                                irk.len()
                            );
                            if verify_rpa(&addr_str, &irk) {
                                info!(
                                    "Matched our device ({}) with the irk for {}",
                                    addr, airpods_mac
                                );
                                verified_macs.insert(addr, airpods_mac.clone());
                                found_mac = Some(airpods_mac.clone());
                                break;
                            }
                        }
                    }

                    if let Some(mac) = found_mac {
                        matched_airpods_mac = Some(mac);
                    } else {
                        insert_failed_mac_bounded(&mut failed_macs, addr);
                        debug!("Device {} did not match any of our irks", addr);
                        continue;
                    }
                }

                if let Some(ref mac) = matched_airpods_mac
                    && let Some(device_data) = all_devices.get(mac)
                    && let Some(DeviceInformation::AirPods(info)) = &device_data.information
                    && let Ok(enc_key_bytes) = hex::decode(&info.le_keys.enc_key)
                    && let Ok(enc_key) = <[u8; 16]>::try_from(enc_key_bytes.as_slice())
                {
                    matched_enc_key = Some(enc_key);
                }

                if let Some(airpods_mac) = matched_airpods_mac
                    && watched_macs.insert(addr)
                {
                    let mut events = dev.events().await?;
                    let battery_tx_clone = battery_tx.clone();
                    let connect_guard_clone = Arc::clone(&connect_guard);
                    let adapter_for_conn = adapter.clone();
                    let cipher = matched_enc_key.map(|key| Aes128::new(&Array::from(key)));
                    watcher_tasks.spawn(async move {
                        while let Some(ev) = events.next().await {
                            match ev {
                                bluer::DeviceEvent::PropertyChanged(prop) => {
                                    if let bluer::DeviceProperty::ManufacturerData(data) = prop
                                        && let Some(cipher) = &cipher
                                        && let Some(apple_data) = data.get(&76)
                                        && apple_data.len() > 20
                                    {
                                        let Ok(last_16) = <[u8; 16]>::try_from(
                                            &apple_data[apple_data.len() - 16..],
                                        ) else {
                                            continue;
                                        };
                                        let decrypted = decrypt_with_cipher(cipher, &last_16);
                                        let connection_state = apple_data[10] as usize;
                                        debug!(
                                            "Decrypted LE payload for {} ({} bytes, connection_state={})",
                                            airpods_mac,
                                            decrypted.len(),
                                            connection_state
                                        );
                                        if connection_state == 0x00 {
                                            let Ok(real_address) = Address::from_str(&airpods_mac)
                                            else {
                                                debug!(
                                                    "Invalid Bluetooth address for AirPods: {}",
                                                    airpods_mac
                                                );
                                                continue;
                                            };
                                            let already_connected =
                                                match adapter_for_conn.device(real_address) {
                                                    Ok(d) => d.is_connected().await.unwrap_or(false),
                                                    Err(_) => false,
                                                };
                                            if already_connected {
                                                debug!(
                                                    "AirPods {} already connected, skipping reconnect",
                                                    airpods_mac
                                                );
                                                continue;
                                            }
                                            let can_attempt = connect_guard_clone
                                                .lock()
                                                .await
                                                .can_attempt(
                                                    real_address,
                                                    Instant::now(),
                                                    CONNECT_RETRY_COOLDOWN,
                                                );
                                            if !can_attempt {
                                                debug!(
                                                    "Skipping connect attempt for {} (in flight or cooling down)",
                                                    airpods_mac
                                                );
                                                continue;
                                            }
                                            let preferences =
                                                tokio::task::spawn_blocking(load_preferences_map)
                                                    .await
                                                    .unwrap_or_default();
                                            let auto_connect = preferences
                                                .get(&airpods_mac)
                                                .and_then(|prefs| prefs.get("autoConnect"))
                                                .copied()
                                                .unwrap_or(true);
                                            debug!(
                                                "Auto-connect preference for {}: {}",
                                                airpods_mac, auto_connect
                                            );
                                            if auto_connect {
                                                let should_connect = connect_guard_clone
                                                    .lock()
                                                    .await
                                                    .try_begin(
                                                        real_address,
                                                        Instant::now(),
                                                        CONNECT_RETRY_COOLDOWN,
                                                    );
                                                if !should_connect {
                                                    debug!(
                                                        "Already connecting to {} or cooling down, skipping duplicate attempt.",
                                                        airpods_mac
                                                    );
                                                    continue;
                                                }
                                                info!(
                                                    "AirPods are disconnected, attempting to connect to {}",
                                                    airpods_mac
                                                );
                                                // call bluetoothctl connect <mac> for now, I don't know why bluer connect isn't working
                                                let output =
                                                    tokio::process::Command::new("bluetoothctl")
                                                        .arg("connect")
                                                        .arg(&airpods_mac)
                                                        .output()
                                                        .await;
                                                let succeeded = matches!(
                                                    &output,
                                                    Ok(out) if out.status.success()
                                                );
                                                connect_guard_clone.lock().await.finish(
                                                    real_address,
                                                    succeeded,
                                                    Instant::now(),
                                                );
                                                match output {
                                                    Ok(output) => {
                                                        if output.status.success() {
                                                            info!(
                                                                "Successfully connected to AirPods {}",
                                                                airpods_mac
                                                            );
                                                        } else {
                                                            let stderr = String::from_utf8_lossy(
                                                                &output.stderr,
                                                            );
                                                            info!(
                                                                "Failed to connect to AirPods {}: {}",
                                                                airpods_mac, stderr
                                                            );
                                                        }
                                                    }
                                                    Err(e) => {
                                                        info!(
                                                            "Failed to execute bluetoothctl to connect to AirPods {}: {}",
                                                            airpods_mac, e
                                                        );
                                                    }
                                                }
                                            }
                                        }

                                    let status = apple_data[5] as usize;
                                    let primary_left = (status >> 5) & 0x01 == 1;
                                    let this_in_case = (status >> 6) & 0x01 == 1;
                                    let xor_factor = primary_left ^ this_in_case;
                                    let is_left_in_ear = if xor_factor {
                                        (status & 0x02) != 0
                                    } else {
                                        (status & 0x08) != 0
                                    };
                                    let is_right_in_ear = if xor_factor {
                                        (status & 0x08) != 0
                                    } else {
                                        (status & 0x02) != 0
                                    };
                                    let is_flipped = !primary_left;

                                    let left_byte_index = if is_flipped { 2 } else { 1 };
                                    let right_byte_index = if is_flipped { 1 } else { 2 };

                                    let left_byte = decrypted[left_byte_index];
                                    let right_byte = decrypted[right_byte_index];
                                    let case_byte = decrypted[3];

                                    let (left_battery, left_charging) = if left_byte == 0xff {
                                        (0, false)
                                    } else {
                                        (left_byte & 0x7F, (left_byte & 0x80) != 0)
                                    };
                                    let (right_battery, right_charging) = if right_byte == 0xff {
                                        (0, false)
                                    } else {
                                        (right_byte & 0x7F, (right_byte & 0x80) != 0)
                                    };
                                    let (case_battery, case_charging) = if case_byte == 0xff {
                                        (0, false)
                                    } else {
                                        (case_byte & 0x7F, (case_byte & 0x80) != 0)
                                    };

                                    if let Some(tx) = &battery_tx_clone {
                                        let status_for = |byte: u8, charging: bool| {
                                            if byte == 0xff {
                                                Some(BatteryStatus::Disconnected)
                                            } else if charging {
                                                Some(BatteryStatus::Charging)
                                            } else {
                                                Some(BatteryStatus::NotCharging)
                                            }
                                        };
                                        let _ = tx.send(LeBatteryUpdate {
                                            battery_l: (left_byte != 0xff).then_some(left_battery),
                                            battery_l_status: status_for(left_byte, left_charging),
                                            battery_r: (right_byte != 0xff)
                                                .then_some(right_battery),
                                            battery_r_status: status_for(
                                                right_byte,
                                                right_charging,
                                            ),
                                            battery_c: (case_byte != 0xff).then_some(case_battery),
                                            battery_c_status: status_for(case_byte, case_charging),
                                        });
                                    }

                                    debug!(
                                        "Battery status: Left: {}, Right: {}, Case: {}, InEar: L:{} R:{}",
                                        if left_byte == 0xff {
                                            "disconnected".to_string()
                                        } else {
                                            format!(
                                                "{}% (charging: {})",
                                                left_battery, left_charging
                                            )
                                        },
                                        if right_byte == 0xff {
                                            "disconnected".to_string()
                                        } else {
                                            format!(
                                                "{}% (charging: {})",
                                                right_battery, right_charging
                                            )
                                        },
                                        if case_byte == 0xff {
                                            "disconnected".to_string()
                                        } else {
                                            format!(
                                                "{}% (charging: {})",
                                                case_battery, case_charging
                                            )
                                        },
                                        is_left_in_ear,
                                        is_right_in_ear
                                    );
                                }
                            }
                        }
                    }
                });
                }
            }
        };

        watcher_tasks.abort_all();
        drop(monitor_handle);
        if !paused {
            return Ok(());
        }
        debug!("Paused LE advertisement monitor while AirPods are connected");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_guard_deduplicates_in_flight_and_applies_cooldown() {
        let addr = Address([0x30, 0x82, 0x16, 0x15, 0x66, 0x1F]);
        let cooldown = Duration::from_secs(15);
        let t0 = Instant::now();
        let mut guard = ConnectGuard::default();

        assert!(guard.can_attempt(addr, t0, cooldown));
        assert!(guard.try_begin(addr, t0, cooldown));
        // In-flight attempt blocks duplicate attempts.
        assert!(!guard.can_attempt(addr, t0, cooldown));
        assert!(!guard.try_begin(addr, t0, cooldown));

        // Failure starts cooldown window.
        guard.finish(addr, false, t0);
        assert!(!guard.can_attempt(addr, t0 + Duration::from_secs(5), cooldown));
        assert!(!guard.try_begin(addr, t0 + Duration::from_secs(14), cooldown));
        assert!(guard.can_attempt(addr, t0 + cooldown, cooldown));

        // Success clears cooldown immediately.
        guard.finish(addr, true, t0 + cooldown);
        assert!(guard.can_attempt(addr, t0 + cooldown, cooldown));
    }

    #[test]
    fn failed_mac_cache_is_bounded() {
        let mut failed = HashSet::new();
        for i in 0..=MAX_FAILED_MACS {
            let addr = Address([0, 0, 0, 0, (i >> 8) as u8, (i & 0xFF) as u8]);
            insert_failed_mac_bounded(&mut failed, addr);
        }
        assert!(failed.len() <= MAX_FAILED_MACS);
        assert_eq!(failed.len(), 1);
    }

    #[test]
    fn has_any_airpods_irk_detects_valid_16_byte_key() {
        use librepods_core::models::{AirPodsInformation, DeviceData};
        use librepods_core::protocol_types::AirPodsLEKeys;

        let mut devices = HashMap::new();
        assert!(!has_any_airpods_irk(&devices));

        let make_device = |irk: &str| DeviceData {
            name: "AirPods".into(),
            type_: DeviceType::AirPods,
            information: Some(DeviceInformation::AirPods(Box::new(AirPodsInformation {
                name: "AirPods".into(),
                model_number: String::new(),
                manufacturer: String::new(),
                serial_number: String::new(),
                version1: String::new(),
                version2: String::new(),
                hardware_revision: String::new(),
                updater_identifier: String::new(),
                left_serial_number: String::new(),
                right_serial_number: String::new(),
                version3: String::new(),
                le_keys: AirPodsLEKeys {
                    irk: irk.into(),
                    enc_key: String::new(),
                },
            }))),
        };

        devices.insert("AA:BB:CC:DD:EE:FF".into(), make_device("0011"));
        assert!(!has_any_airpods_irk(&devices));

        devices.insert(
            "AA:BB:CC:DD:EE:FF".into(),
            make_device("00112233445566778899aabbccddeeff"),
        );
        assert!(has_any_airpods_irk(&devices));
    }
}
