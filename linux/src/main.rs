mod devices;

use bluer::{Address, InternalErrorKind};
use clap::Parser;
use dbus::arg::{RefArg, Variant};
use dbus::blocking::Connection;
use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use dbus::message::MatchRule;
use devices::airpods::AirPodsDevice;
use ksni::TrayMethods;
use librepods_bluetooth::discovery::{
    AIRPODS_SERVICE_UUID_STR, find_connected_airpods, find_other_managed_devices,
    wait_for_ready_adapter,
};
use librepods_bluetooth::le::start_le_monitor;
use librepods_bluetooth::managers::DeviceManagers;
use librepods_core::models::{DeviceData, DeviceType};
use librepods_core::protocol_types::LeBatteryUpdate;
use librepods_core::settings::{AppSettings, load_devices_map};
use librepods_ui::messages::BluetoothUIMessage;
use librepods_ui::tray::MyTray;
use log::{info, warn};
use std::collections::HashMap;
use std::env;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio::sync::RwLock;
use tokio::sync::mpsc::unbounded_channel;

#[derive(Parser)]
struct Args {
    #[arg(long, short = 'd', help = "Enable debug logging")]
    debug: bool,
    #[arg(
        long,
        help = "Disable system tray, useful if your environment doesn't support AppIndicator or StatusNotifier"
    )]
    no_tray: bool,
    #[arg(long, help = "Start the application minimized to tray")]
    start_minimized: bool,
    #[arg(
        long,
        help = "Enable Bluetooth LE debug logging. Only use when absolutely necessary; this produces a lot of logs."
    )]
    le_debug: bool,
    #[arg(long, short = 'v', help = "Show application version and exit")]
    version: bool,
}

fn main() {
    let args = Args::parse();

    if args.version {
        println!(
            "You are running LibrePods version {}",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }

    let log_level = if args.debug { "debug" } else { "info" };
    let default_filter = format!(
        "{log_level},zbus=warn,librepods_bluetooth::le={}",
        if args.le_debug { "debug" } else { "info" }
    );
    let mut logger = env_logger::Builder::new();
    match env::var("RUST_LOG") {
        Ok(val) => logger.parse_filters(&val),
        Err(_) => logger.parse_filters(&default_filter),
    };
    logger.init();

    let app_settings = AppSettings::load();
    let stem_control = Arc::new(AtomicBool::new(app_settings.stem_control));

    let (ui_tx, ui_rx) = unbounded_channel::<BluetoothUIMessage>();
    let (tray_tx, tray_rx) = tokio::sync::oneshot::channel::<Option<ksni::Handle<MyTray>>>();
    let (handle_tx, handle_rx) = tokio::sync::oneshot::channel::<tokio::runtime::Handle>();

    let device_managers: Arc<RwLock<HashMap<String, DeviceManagers>>> =
        Arc::new(RwLock::new(HashMap::new()));

    if args.no_tray {
        info!("Running in headless mode (no GUI)");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("Failed to build Tokio runtime");
        let _ = handle_tx.send(rt.handle().clone());
        if let Err(e) = rt.block_on(async_main(
            true,
            ui_tx,
            device_managers,
            app_settings,
            stem_control,
            Some(tray_tx),
        )) {
            log::error!("Backend error: {}", e);
        }
    } else {
        librepods_ui::window::start_ui(args.start_minimized, move || {
            let device_managers_clone = device_managers.clone();
            let stem_control_clone = stem_control.clone();
            let initial_settings = app_settings.clone();
            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("Failed to build Tokio runtime");
                let _ = handle_tx.send(rt.handle().clone());
                if let Err(e) = rt.block_on(async_main(
                    false,
                    ui_tx,
                    device_managers_clone,
                    initial_settings,
                    stem_control_clone,
                    Some(tray_tx),
                )) {
                    log::error!("Backend error: {}", e);
                    // Keep the Tokio runtime alive so the tray and UI handle remain functional.
                    rt.block_on(std::future::pending::<()>());
                }
            });

            let tokio_handle = handle_rx
                .blocking_recv()
                .expect("Backend Tokio runtime handle unavailable");
            let tray_handle = tray_rx.blocking_recv().ok().flatten();

            librepods_ui::window::UiBackend {
                ui_rx,
                device_managers,
                app_settings,
                stem_control,
                tray_handle,
                tokio_handle,
            }
        });
    }
}

async fn async_main(
    no_tray: bool,
    ui_tx: tokio::sync::mpsc::UnboundedSender<BluetoothUIMessage>,
    device_managers: Arc<RwLock<HashMap<String, DeviceManagers>>>,
    app_settings: AppSettings,
    stem_control: Arc<AtomicBool>,
    tray_ready_tx: Option<tokio::sync::oneshot::Sender<Option<ksni::Handle<MyTray>>>>,
) -> bluer::Result<()> {
    let devices_list: HashMap<String, DeviceData> = load_devices_map();
    let managed_devices_mac: Vec<String> = devices_list
        .iter()
        .filter(|(_, d)| d.type_ == DeviceType::Nothing)
        .map(|(mac, _)| mac.clone())
        .collect();
    let active_airpods: Arc<RwLock<HashMap<String, AirPodsDevice>>> =
        Arc::new(RwLock::new(HashMap::new()));
    let active_nothing: Arc<RwLock<HashMap<String, devices::nothing::NothingDevice>>> =
        Arc::new(RwLock::new(HashMap::new()));
    // Monotonic per-MAC generation guard so async connect/disconnect tasks cannot race.
    let device_generations: Arc<std::sync::Mutex<HashMap<String, u64>>> =
        Arc::new(std::sync::Mutex::new(HashMap::new()));
    let next_generation = |gens: &Arc<std::sync::Mutex<HashMap<String, u64>>>, mac: &str| {
        let mut map = gens.lock().unwrap_or_else(|e| e.into_inner());
        let entry = map.entry(mac.to_string()).or_insert(0);
        *entry = entry.wrapping_add(1);
        *entry
    };
    let is_current_generation =
        |gens: &Arc<std::sync::Mutex<HashMap<String, u64>>>, mac: &str, expected: u64| {
            let map = gens.lock().unwrap_or_else(|e| e.into_inner());
            map.get(mac).copied() == Some(expected)
        };

    let tray_handle = if no_tray {
        None
    } else {
        let tray = MyTray {
            conversation_detect_enabled: None,
            battery_headphone: None,
            battery_headphone_status: None,
            battery_l: None,
            battery_l_status: None,
            battery_r: None,
            battery_r_status: None,
            battery_c: None,
            battery_c_status: None,
            connected: false,
            supports_listening_mode: false,
            supports_conversation_awareness: false,
            supports_microphone_stream: false,
            listening_mode: None,
            allow_off_option: None,
            text_mode: app_settings.tray_text_mode,
            mic_stream_enabled: false,
            other_device_took_over: false,
            mic_toggle_tx: None,
            move_back_tx: None,
            command_tx: None,
            ui_tx: Some(ui_tx.clone()),
        };
        match tray.spawn().await {
            Ok(handle) => Some(handle),
            Err(e) => {
                log::error!("Failed to spawn system tray: {}", e);
                None
            }
        }
    };

    if let Some(tx) = tray_ready_tx {
        let _ = tx.send(tray_handle.clone());
    }

    let (_session, adapter) = wait_for_ready_adapter().await?;

    // Bridge LE battery updates from librepods-bluetooth into the tray without coupling crates
    let le_batt_tx = if let Some(tray_for_le) = tray_handle.clone() {
        let (tx, mut rx) = unbounded_channel::<LeBatteryUpdate>();
        tokio::spawn(async move {
            while let Some(update) = rx.recv().await {
                tray_for_le
                    .update(|tray: &mut MyTray| {
                        tray.battery_l = update.battery_l;
                        tray.battery_l_status = update.battery_l_status;
                        tray.battery_r = update.battery_r;
                        tray.battery_r_status = update.battery_r_status;
                        tray.battery_c = update.battery_c;
                        tray.battery_c_status = update.battery_c_status;
                    })
                    .await;
            }
        });
        Some(tx)
    } else {
        None
    };

    // Pause BLE advertisement monitoring while AirPods are connected over BR/EDR to
    // avoid 2.4 GHz radio contention and unnecessary reconnect attempts during playback.
    let (le_pause_tx, le_pause_rx) = tokio::sync::watch::channel(false);

    info!("Listening for new connections.");
    info!("Checking for connected devices...");
    match find_connected_airpods(&adapter).await {
        Ok(device) => {
            let name = device
                .name()
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| "Unknown".to_string());
            info!("Found connected AirPods: {}, initializing.", name);
            let addr_str = device.address().to_string();
            let generation = next_generation(&device_generations, &addr_str);
            match AirPodsDevice::new(
                device.address(),
                tray_handle.clone(),
                ui_tx.clone(),
                stem_control.clone(),
            )
            .await
            {
                Ok(airpods_device) => {
                    let mut managers = device_managers.write().await;
                    if !is_current_generation(&device_generations, &addr_str, generation) {
                        drop(managers);
                        airpods_device.aacp_manager.disconnect().await;
                    } else {
                        let dev_managers =
                            DeviceManagers::with_aacp(airpods_device.aacp_manager.clone());
                        managers
                            .entry(addr_str.clone())
                            .or_insert(dev_managers)
                            .set_aacp(airpods_device.aacp_manager.clone());
                        drop(managers);
                        // Replacing any prior entry aborts its old tasks via `Drop`.
                        active_airpods
                            .write()
                            .await
                            .insert(addr_str.clone(), airpods_device);
                        let _ = le_pause_tx.send(true);
                        if let Err(e) = ui_tx.send(BluetoothUIMessage::DeviceConnected(addr_str)) {
                            warn!("Failed to send DeviceConnected UI message: {:?}", e);
                        }
                    }
                }
                Err(e) => {
                    log::error!("Failed to initialize AirPods {}: {}", name, e);
                }
            }
        }
        Err(_) => {
            info!("No connected AirPods found.");
        }
    }

    tokio::spawn(async move {
        info!("Starting LE monitor...");
        if let Err(e) = start_le_monitor(le_batt_tx, le_pause_rx).await {
            log::error!("LE monitor error: {}", e);
        }
    });

    match find_other_managed_devices(&adapter, managed_devices_mac.clone()).await {
        Ok(devices) => {
            for device in devices {
                let addr_str = device.address().to_string();
                info!(
                    "Found connected managed device: {}, initializing.",
                    addr_str
                );
                let Some(entry) = devices_list.get(&addr_str) else {
                    continue;
                };
                let type_ = entry.type_.clone();
                let ui_tx_clone = ui_tx.clone();
                let device_managers = device_managers.clone();
                let active_nothing_clone = active_nothing.clone();
                let gens_clone = device_generations.clone();
                let generation = next_generation(&device_generations, &addr_str);
                tokio::spawn(async move {
                    if type_ == DeviceType::Nothing {
                        match devices::nothing::NothingDevice::new(device.address()).await {
                            Ok(dev) => {
                                let mut managers = device_managers.write().await;
                                let is_current = {
                                    let map = gens_clone.lock().unwrap_or_else(|e| e.into_inner());
                                    map.get(&addr_str).copied() == Some(generation)
                                };
                                if !is_current {
                                    drop(managers);
                                    dev.att_manager.disconnect().await;
                                    return;
                                }
                                let dev_managers =
                                    DeviceManagers::with_att(dev.att_manager.clone());
                                managers
                                    .entry(addr_str.clone())
                                    .or_insert(dev_managers)
                                    .set_att(dev.att_manager.clone());
                                drop(managers);
                                // Replacing any prior entry aborts its old tasks via `Drop`.
                                active_nothing_clone
                                    .write()
                                    .await
                                    .insert(addr_str.clone(), dev);
                                if let Err(e) =
                                    ui_tx_clone.send(BluetoothUIMessage::DeviceConnected(addr_str))
                                {
                                    warn!("Failed to send DeviceConnected UI message: {:?}", e);
                                }
                            }
                            Err(e) => {
                                log::error!(
                                    "Failed to initialize Nothing device {}: {}",
                                    addr_str,
                                    e
                                );
                            }
                        }
                    }
                });
            }
        }
        Err(e) => {
            log::debug!("type of error: {:?}", e.kind);
            if e.kind
                != bluer::ErrorKind::Internal(InternalErrorKind::Io(std::io::ErrorKind::NotFound))
            {
                log::error!("Error finding other managed devices: {}", e);
            } else {
                info!("No other managed devices found.");
            }
        }
    }

    let tokio_handle = tokio::runtime::Handle::current();
    let (dbus_err_tx, dbus_err_rx) = tokio::sync::oneshot::channel::<bluer::Error>();
    std::thread::Builder::new()
        .name("librepods-dbus".into())
        .spawn(move || {
            let run = (|| -> std::result::Result<(), dbus::Error> {
                let conn = Connection::new_system()?;
                let rule =
                    MatchRule::new_signal("org.freedesktop.DBus.Properties", "PropertiesChanged");
                conn.add_match(rule, move |_: (), conn, msg| {
                    let Some(path) = msg.path() else {
                        return true;
                    };
                    if !path.contains("/org/bluez/hci") || !path.contains("/dev_") {
                        return true;
                    }
                    let Ok((iface, changed, _)) = msg
                        .read3::<String, HashMap<String, Variant<Box<dyn RefArg>>>, Vec<String>>()
                    else {
                        return true;
                    };
                    if iface != "org.bluez.Device1" {
                        return true;
                    }
                    let Some(connected_var) = changed.get("Connected") else {
                        return true;
                    };
                    let Some(is_connected) = connected_var.0.as_ref().as_u64() else {
                        return true;
                    };
                    let proxy =
                        conn.with_proxy("org.bluez", path, std::time::Duration::from_millis(5000));
                    let Ok(uuids) = proxy.get::<Vec<String>>("org.bluez.Device1", "UUIDs") else {
                        return true;
                    };

                    let Ok(addr_str) = proxy.get::<String>("org.bluez.Device1", "Address") else {
                        return true;
                    };
                    let Ok(addr) = addr_str.parse::<Address>() else {
                        return true;
                    };
                    if is_connected == 0 {
                        let disconnect_gen = next_generation(&device_generations, &addr_str);
                        let active_airpods_rm = active_airpods.clone();
                        let active_nothing_rm = active_nothing.clone();
                        let managers_rm = device_managers.clone();
                        let gens_rm = device_generations.clone();
                        let addr_rm = addr_str.clone();
                        let le_pause_tx_rm = le_pause_tx.clone();
                        tokio_handle.spawn(async move {
                            let mut managers = managers_rm.write().await;
                            let still_disconnected = {
                                let map = gens_rm.lock().unwrap_or_else(|e| e.into_inner());
                                map.get(&addr_rm).copied() == Some(disconnect_gen)
                            };
                            if !still_disconnected {
                                return;
                            }
                            let removed = managers.remove(&addr_rm);
                            if managers.is_empty() {
                                managers.shrink_to_fit();
                            }
                            drop(managers);
                            let has_active_airpods = {
                                let mut ap = active_airpods_rm.write().await;
                                ap.remove(&addr_rm);
                                if ap.is_empty() {
                                    ap.shrink_to_fit();
                                }
                                !ap.is_empty()
                            };
                            let _ = le_pause_tx_rm.send(has_active_airpods);
                            {
                                let mut nothing = active_nothing_rm.write().await;
                                nothing.remove(&addr_rm);
                                if nothing.is_empty() {
                                    nothing.shrink_to_fit();
                                }
                            }
                            if let Some(dm) = removed {
                                if let Some(aacp) = dm.aacp() {
                                    aacp.disconnect().await;
                                }
                                if let Some(att) = dm.att() {
                                    att.disconnect().await;
                                }
                            }
                        });
                        if let Err(e) =
                            ui_tx.send(BluetoothUIMessage::DeviceDisconnected(addr_str.clone()))
                        {
                            warn!("Failed to send DeviceDisconnected UI message: {:?}", e);
                        }
                        return true;
                    }
                    let current_devices = load_devices_map();
                    if let Some(entry) = current_devices.get(&addr_str)
                        && entry.type_ == DeviceType::Nothing
                    {
                        info!("Managed device connected: {}, initializing", addr_str);
                        let generation = next_generation(&device_generations, &addr_str);
                        let ui_tx_clone = ui_tx.clone();
                        let device_managers = device_managers.clone();
                        let active_nothing_clone = active_nothing.clone();
                        let gens_clone = device_generations.clone();
                        tokio_handle.spawn(async move {
                            match devices::nothing::NothingDevice::new(addr).await {
                                Ok(dev) => {
                                    let mut managers = device_managers.write().await;
                                    let is_current = {
                                        let map =
                                            gens_clone.lock().unwrap_or_else(|e| e.into_inner());
                                        map.get(&addr_str).copied() == Some(generation)
                                    };
                                    if !is_current {
                                        drop(managers);
                                        dev.att_manager.disconnect().await;
                                        return;
                                    }
                                    let dev_managers =
                                        DeviceManagers::with_att(dev.att_manager.clone());
                                    managers
                                        .entry(addr_str.clone())
                                        .or_insert(dev_managers)
                                        .set_att(dev.att_manager.clone());
                                    drop(managers);
                                    active_nothing_clone
                                        .write()
                                        .await
                                        .insert(addr_str.clone(), dev);
                                    if let Err(e) = ui_tx_clone
                                        .send(BluetoothUIMessage::DeviceConnected(addr_str.clone()))
                                    {
                                        warn!("Failed to send DeviceConnected UI message: {:?}", e);
                                    }
                                }
                                Err(e) => {
                                    log::error!(
                                        "Failed to initialize Nothing device {}: {}",
                                        addr_str,
                                        e
                                    );
                                }
                            }
                        });
                        return true;
                    }

                    if !uuids
                        .iter()
                        .any(|u| u.eq_ignore_ascii_case(AIRPODS_SERVICE_UUID_STR))
                    {
                        return true;
                    }
                    let name = proxy
                        .get::<String>("org.bluez.Device1", "Name")
                        .unwrap_or_else(|_| "Unknown".to_string());
                    info!("AirPods connected: {}, initializing", name);
                    let generation = next_generation(&device_generations, &addr_str);
                    let handle_clone = tray_handle.clone();
                    let ui_tx_clone = ui_tx.clone();
                    let device_managers = device_managers.clone();
                    let stem_control_clone = stem_control.clone();
                    let active_airpods_clone = active_airpods.clone();
                    let gens_clone = device_generations.clone();
                    let le_pause_tx_conn = le_pause_tx.clone();
                    tokio_handle.spawn(async move {
                        match AirPodsDevice::new(
                            addr,
                            handle_clone,
                            ui_tx_clone.clone(),
                            stem_control_clone,
                        )
                        .await
                        {
                            Ok(airpods_device) => {
                                let mut managers = device_managers.write().await;
                                let is_current = {
                                    let map = gens_clone.lock().unwrap_or_else(|e| e.into_inner());
                                    map.get(&addr_str).copied() == Some(generation)
                                };
                                if !is_current {
                                    drop(managers);
                                    airpods_device.aacp_manager.disconnect().await;
                                    return;
                                }
                                let dev_managers =
                                    DeviceManagers::with_aacp(airpods_device.aacp_manager.clone());
                                managers
                                    .entry(addr_str.clone())
                                    .or_insert(dev_managers)
                                    .set_aacp(airpods_device.aacp_manager.clone());
                                drop(managers);
                                // Replacing any prior entry aborts its old tasks via `Drop`.
                                active_airpods_clone
                                    .write()
                                    .await
                                    .insert(addr_str.clone(), airpods_device);
                                let _ = le_pause_tx_conn.send(true);
                                if let Err(e) = ui_tx_clone
                                    .send(BluetoothUIMessage::DeviceConnected(addr_str.clone()))
                                {
                                    warn!("Failed to send DeviceConnected UI message: {:?}", e);
                                }
                            }
                            Err(e) => {
                                log::error!("Failed to initialize AirPods {}: {}", addr_str, e);
                            }
                        }
                    });
                    true
                })?;

                info!("Listening for Bluetooth connections via D-Bus...");
                loop {
                    conn.process(std::time::Duration::from_secs(60))?;
                }
            })();

            if let Err(e) = run {
                let _ = dbus_err_tx.send(bluer::Error::from(e));
            }
        })
        .expect("Failed to spawn D-Bus listener thread");

    match dbus_err_rx.await {
        Ok(e) => Err(e),
        Err(_) => Ok(()),
    }
}
