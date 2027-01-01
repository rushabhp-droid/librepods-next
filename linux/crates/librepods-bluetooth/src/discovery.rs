use bluer::{
    Adapter, AdapterEvent, AdapterProperty, ErrorKind, InternalErrorKind, Session, SessionEvent,
};
use futures::StreamExt;
use log::{debug, info, warn};
use std::io::Error;
use std::time::Duration;
use tokio::time::sleep;

pub const AIRPODS_SERVICE_UUID_STR: &str = "74ec2172-0bad-4d01-8f77-997b2be0722a";
pub const AIRPODS_SERVICE_UUID: uuid::Uuid =
    uuid::Uuid::from_u128(0x74ec2172_0bad_4d01_8f77_997b2be0722a);

const ADAPTER_RETRY_INITIAL: Duration = Duration::from_secs(1);
const ADAPTER_RETRY_MAX: Duration = Duration::from_secs(10);

fn next_retry_delay(current: Duration) -> Duration {
    current.saturating_mul(2).min(ADAPTER_RETRY_MAX)
}

fn log_wait_reason(last_reason: &mut Option<String>, reason: String) {
    if last_reason.as_deref() != Some(reason.as_str()) {
        warn!("{reason}");
        *last_reason = Some(reason);
    } else {
        debug!("{reason}");
    }
}

/// Returns `true` for BlueZ/D-Bus adapter errors that may resolve once `bluetoothd`
/// starts, an adapter appears, or an `rfkill` block is cleared.
pub fn is_retryable_adapter_error(err: &bluer::Error) -> bool {
    match &err.kind {
        ErrorKind::NotFound
        | ErrorKind::DoesNotExist
        | ErrorKind::NotReady
        | ErrorKind::NotAvailable
        | ErrorKind::InProgress
        | ErrorKind::Failed => true,
        ErrorKind::Internal(InternalErrorKind::DBusConnectionLost)
        | ErrorKind::Internal(InternalErrorKind::Io(_)) => true,
        ErrorKind::Internal(InternalErrorKind::DBus(name)) => matches!(
            name.as_str(),
            "org.bluez.Error.Blocked"
                | "org.freedesktop.DBus.Error.ServiceUnknown"
                | "org.freedesktop.DBus.Error.NameHasNoOwner"
                | "org.freedesktop.DBus.Error.NoReply"
                | "org.freedesktop.DBus.Error.Timeout"
                | "org.freedesktop.DBus.Error.TimedOut"
                | "org.freedesktop.DBus.Error.Disconnected"
        ),
        _ => false,
    }
}

/// Waits for a BlueZ session and a powered-on default adapter without forcing
/// the adapter on (preserving `powerOnBoot = false` and surviving
/// `org.bluez.Error.Blocked` and other transient adapter/D-Bus errors).
pub async fn wait_for_ready_adapter() -> bluer::Result<(Session, Adapter)> {
    let mut backoff = ADAPTER_RETRY_INITIAL;
    let mut last_reason: Option<String> = None;

    loop {
        let session = match Session::new().await {
            Ok(s) => s,
            Err(e) if is_retryable_adapter_error(&e) => {
                log_wait_reason(
                    &mut last_reason,
                    format!("Bluetooth session unavailable ({e}); retrying in {backoff:?}"),
                );
                sleep(backoff).await;
                backoff = next_retry_delay(backoff);
                continue;
            }
            Err(e) => return Err(e),
        };

        // Subscribe before querying default_adapter() so an AdapterAdded event
        // cannot slip between the check and the wait.
        let session_events = match session.events().await {
            Ok(events) => events,
            Err(e) if is_retryable_adapter_error(&e) => {
                log_wait_reason(
                    &mut last_reason,
                    format!("Bluetooth session events unavailable ({e}); retrying in {backoff:?}"),
                );
                sleep(backoff).await;
                backoff = next_retry_delay(backoff);
                continue;
            }
            Err(e) => return Err(e),
        };
        let mut session_events = std::pin::pin!(session_events);

        let adapter = match session.default_adapter().await {
            Ok(a) => a,
            Err(e) if e.kind == ErrorKind::NotFound => {
                log_wait_reason(
                    &mut last_reason,
                    "No Bluetooth adapter found; waiting for an adapter to appear.".to_string(),
                );
                let mut adapter_added = false;
                while let Some(evt) = session_events.next().await {
                    if matches!(evt, SessionEvent::AdapterAdded(_)) {
                        adapter_added = true;
                        break;
                    }
                }
                if adapter_added {
                    backoff = ADAPTER_RETRY_INITIAL;
                } else {
                    sleep(backoff).await;
                    backoff = next_retry_delay(backoff);
                }
                continue;
            }
            Err(e) if is_retryable_adapter_error(&e) => {
                log_wait_reason(
                    &mut last_reason,
                    format!("Bluetooth adapter unavailable ({e}); retrying in {backoff:?}"),
                );
                sleep(backoff).await;
                backoff = next_retry_delay(backoff);
                continue;
            }
            Err(e) => return Err(e),
        };

        let adapter_name = adapter.name().to_string();

        // Subscribe before checking is_powered() so a Powered=true transition
        // cannot slip between the check and the wait.
        let mut adapter_events = match adapter.events().await {
            Ok(events) => events,
            Err(e) if is_retryable_adapter_error(&e) => {
                log_wait_reason(
                    &mut last_reason,
                    format!(
                        "Bluetooth adapter '{}' events unavailable ({e}); retrying in {backoff:?}",
                        adapter_name
                    ),
                );
                sleep(backoff).await;
                backoff = next_retry_delay(backoff);
                continue;
            }
            Err(e) => return Err(e),
        };

        match adapter.is_powered().await {
            Ok(true) => {
                if last_reason.is_some() {
                    info!(
                        "Bluetooth adapter '{}' is ready and powered on.",
                        adapter_name
                    );
                }
                return Ok((session, adapter));
            }
            Ok(false) => {
                log_wait_reason(
                    &mut last_reason,
                    format!(
                        "Bluetooth adapter '{}' is powered off or blocked; waiting until it is powered on.",
                        adapter_name
                    ),
                );
                backoff = ADAPTER_RETRY_INITIAL;
            }
            Err(e) if is_retryable_adapter_error(&e) => {
                log_wait_reason(
                    &mut last_reason,
                    format!(
                        "Bluetooth adapter '{}' not ready ({e}); retrying in {backoff:?}",
                        adapter_name
                    ),
                );
                sleep(backoff).await;
                backoff = next_retry_delay(backoff);
                continue;
            }
            Err(e) => return Err(e),
        }

        // Wait until the adapter powers on, is removed, or the D-Bus event stream ends.
        loop {
            tokio::select! {
                evt = adapter_events.next() => {
                    match evt {
                        Some(AdapterEvent::PropertyChanged(AdapterProperty::Powered(true))) => {
                            info!(
                                "Bluetooth adapter '{}' is ready and powered on.",
                                adapter_name
                            );
                            return Ok((session, adapter));
                        }
                        Some(_) => {}
                        None => {
                            debug!("Adapter event stream ended for '{}'; retrying.", adapter_name);
                            sleep(backoff).await;
                            backoff = next_retry_delay(backoff);
                            break;
                        }
                    }
                }
                evt = session_events.next() => {
                    match evt {
                        Some(SessionEvent::AdapterRemoved(removed)) if removed == adapter_name => {
                            debug!("Bluetooth adapter '{}' was removed; waiting for replacement.", adapter_name);
                            break;
                        }
                        Some(_) => {}
                        None => {
                            debug!("Session event stream ended; reconnecting to BlueZ.");
                            sleep(backoff).await;
                            backoff = next_retry_delay(backoff);
                            break;
                        }
                    }
                }
            }
        }
    }
}

pub async fn find_connected_airpods(adapter: &Adapter) -> bluer::Result<bluer::Device> {
    let addrs = adapter.device_addresses().await?;
    for addr in addrs {
        let device = adapter.device(addr)?;
        if device.is_connected().await.unwrap_or(false)
            && let Ok(uuids) = device.uuids().await
            && let Some(uuids) = uuids
            && uuids.iter().any(|u| *u == AIRPODS_SERVICE_UUID)
        {
            return Ok(device);
        }
    }
    Err(bluer::Error::from(Error::new(
        std::io::ErrorKind::NotFound,
        "No connected AirPods found",
    )))
}

pub async fn find_other_managed_devices(
    adapter: &Adapter,
    managed_macs: Vec<String>,
) -> bluer::Result<Vec<bluer::Device>> {
    let addrs = adapter.device_addresses().await?;
    let mut devices = Vec::new();
    for addr in addrs {
        let device = adapter.device(addr)?;
        let device_mac = device.address().to_string();
        let connected = device.is_connected().await.unwrap_or(false);
        debug!("Checking device: {}, connected: {}", device_mac, connected);
        if connected && managed_macs.contains(&device_mac) {
            debug!("Found managed device: {}", device_mac);
            devices.push(device);
        }
    }
    if !devices.is_empty() {
        return Ok(devices);
    }
    debug!("No other managed devices found");
    Err(bluer::Error::from(Error::new(
        std::io::ErrorKind::NotFound,
        "No other managed devices found",
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dbus_error(name: &str, message: &str) -> bluer::Error {
        bluer::Error {
            kind: ErrorKind::Internal(InternalErrorKind::DBus(name.to_string())),
            message: message.to_string(),
        }
    }

    #[test]
    fn retryable_adapter_errors_cover_blocked_and_transient_kinds() {
        assert!(is_retryable_adapter_error(&dbus_error(
            "org.bluez.Error.Blocked",
            "Blocked through rfkill"
        )));
        for name in [
            "org.freedesktop.DBus.Error.ServiceUnknown",
            "org.freedesktop.DBus.Error.NameHasNoOwner",
            "org.freedesktop.DBus.Error.NoReply",
            "org.freedesktop.DBus.Error.Timeout",
            "org.freedesktop.DBus.Error.TimedOut",
            "org.freedesktop.DBus.Error.Disconnected",
        ] {
            assert!(
                is_retryable_adapter_error(&dbus_error(name, "transient")),
                "expected {name} to be retryable"
            );
        }
        for kind in [
            ErrorKind::NotFound,
            ErrorKind::DoesNotExist,
            ErrorKind::NotReady,
            ErrorKind::NotAvailable,
            ErrorKind::InProgress,
            ErrorKind::Failed,
            ErrorKind::Internal(InternalErrorKind::DBusConnectionLost),
            ErrorKind::Internal(InternalErrorKind::Io(std::io::ErrorKind::TimedOut)),
        ] {
            assert!(
                is_retryable_adapter_error(&bluer::Error {
                    kind: kind.clone(),
                    message: String::new(),
                }),
                "expected {kind:?} to be retryable"
            );
        }
    }

    #[test]
    fn non_retryable_adapter_errors_return_false() {
        assert!(!is_retryable_adapter_error(&dbus_error(
            "org.freedesktop.DBus.Error.AccessDenied",
            "permission denied"
        )));
        for kind in [
            ErrorKind::NotAuthorized,
            ErrorKind::InvalidArguments,
            ErrorKind::NotSupported,
            ErrorKind::NotPermitted,
        ] {
            assert!(
                !is_retryable_adapter_error(&bluer::Error {
                    kind: kind.clone(),
                    message: String::new(),
                }),
                "expected {kind:?} to be non-retryable"
            );
        }
    }

    #[test]
    fn retry_delay_doubles_and_caps() {
        assert_eq!(
            next_retry_delay(Duration::from_secs(1)),
            Duration::from_secs(2)
        );
        assert_eq!(
            next_retry_delay(Duration::from_secs(4)),
            Duration::from_secs(8)
        );
        assert_eq!(next_retry_delay(Duration::from_secs(8)), ADAPTER_RETRY_MAX);
        assert_eq!(next_retry_delay(ADAPTER_RETRY_MAX), ADAPTER_RETRY_MAX);
    }
}
