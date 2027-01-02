use dbus::blocking::Connection;
use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
use librepods_bluetooth::aacp::AACPManager;
use librepods_core::protocol_types::{
    AudioSource, AudioSourceType, ControlCommandIdentifiers, EarDetectionStatus,
};
use log::{debug, error, info, warn};
use serde_json::Value;
use std::io::{self, Read};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(3);
const WIREPLUMBER_RESTART_TIMEOUT: Duration = Duration::from_secs(5);
const COMMAND_POLL_INTERVAL: Duration = Duration::from_millis(15);

#[derive(Clone, Debug, PartialEq, Eq)]
struct PwProfile {
    index: u32,
    name: String,
    priority: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PwDeviceInfo {
    id: u32,
    mac: Option<String>,
    device_name: Option<String>,
    active_profile: Option<String>,
    profiles: Vec<PwProfile>,
}

struct MediaControllerState {
    connected_device_mac: String,
    local_mac: String,
    is_playing: bool,
    paused_by_app_services: Vec<String>,
    device_index: Option<u32>,
    cached_a2dp_profile: String,
    conv_original_volume: Option<u32>,
    conv_conversation_started: bool,
    conv_generation: u64,
    playback_listener_running: bool,
    other_device_took_over: bool,
    disconnected_because_reversed: bool,
}

impl MediaControllerState {
    fn new() -> Self {
        MediaControllerState {
            connected_device_mac: String::new(),
            local_mac: String::new(),
            is_playing: false,
            paused_by_app_services: Vec::new(),
            device_index: None,
            cached_a2dp_profile: String::new(),
            conv_original_volume: None,
            conv_conversation_started: false,
            conv_generation: 0,
            playback_listener_running: false,
            other_device_took_over: false,
            disconnected_because_reversed: false,
        }
    }
}

fn should_take_over_on_playback(
    has_in_ear: bool,
    disconnected_because_reversed: bool,
    owns: bool,
    audio_source: Option<&AudioSource>,
    local_mac: &str,
) -> bool {
    if !has_in_ear || disconnected_because_reversed {
        return false;
    }
    let already_local = owns
        && audio_source.is_none_or(|src| {
            src.r#type == AudioSourceType::None || src.mac.eq_ignore_ascii_case(local_mac)
        });
    !already_local
}

#[derive(Clone)]
pub struct MediaController {
    state: Arc<Mutex<MediaControllerState>>,
}

impl MediaController {
    pub fn new(connected_mac: String, local_mac: String) -> Self {
        let mut state = MediaControllerState::new();
        state.connected_device_mac = connected_mac;
        state.local_mac = local_mac;
        MediaController {
            state: Arc::new(Mutex::new(state)),
        }
    }

    pub async fn set_other_device_took_over(&self, took_over: bool) {
        self.state.lock().await.other_device_took_over = took_over;
    }

    pub async fn set_disconnected_because_reversed(&self, reversed: bool) {
        self.state.lock().await.disconnected_because_reversed = reversed;
    }

    pub async fn clear_takeover_state(&self) {
        let mut state = self.state.lock().await;
        state.other_device_took_over = false;
        state.disconnected_because_reversed = false;
    }

    pub async fn start_playback_listener(
        &self,
        aacp_manager: AACPManager,
        control_tx: tokio::sync::mpsc::UnboundedSender<(ControlCommandIdentifiers, Vec<u8>)>,
    ) {
        let mut state = self.state.lock().await;
        if state.playback_listener_running {
            debug!("Playback listener already running");
            return;
        }
        state.playback_listener_running = true;
        drop(state);

        let controller_clone = self.clone();
        tokio::spawn(async move {
            controller_clone
                .playback_listener_loop(aacp_manager, control_tx)
                .await;
        });
    }

    async fn playback_listener_loop(
        &self,
        aacp_manager: AACPManager,
        control_tx: tokio::sync::mpsc::UnboundedSender<(ControlCommandIdentifiers, Vec<u8>)>,
    ) {
        info!("Starting playback listener loop");
        let (playing_tx, mut playing_rx) = tokio::sync::mpsc::unbounded_channel::<bool>();
        let aacp_for_stop = aacp_manager.clone();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();

        struct StopOnDrop(std::sync::mpsc::Sender<()>);
        impl Drop for StopOnDrop {
            fn drop(&mut self) {
                let _ = self.0.send(());
            }
        }
        let _stop_guard = StopOnDrop(stop_tx);

        // Reuse a single persistent D-Bus session connection instead of opening a
        // new connection every 1000 ms, and wake immediately on drop when AirPods disconnect.
        std::thread::Builder::new()
            .name("librepods-mpris".into())
            .spawn(move || {
                let mut conn_opt = Connection::new_session().ok();
                loop {
                    if conn_opt.is_none() {
                        conn_opt = Connection::new_session().ok();
                    }
                    let is_playing = conn_opt
                        .as_ref()
                        .map(Self::check_if_playing_with_conn)
                        .unwrap_or(false);
                    if playing_tx.send(is_playing).is_err() {
                        break;
                    }
                    match stop_rx.recv_timeout(Duration::from_millis(1000)) {
                        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
            })
            .ok();

        while let Some(is_playing) = playing_rx.recv().await {
            if aacp_for_stop.state.lock().await.sender.is_none() {
                info!("AACP sender closed, stopping playback listener loop");
                break;
            }

            let mut state = self.state.lock().await;
            let was_playing = state.is_playing;
            state.is_playing = is_playing;
            let local_mac = state.local_mac.clone();
            let disconnected_because_reversed = state.disconnected_because_reversed;
            drop(state);

            if !was_playing && is_playing {
                let (has_in_ear, owns, audio_source, connected_devices) = {
                    let aacp_state = aacp_manager.state.lock().await;
                    (
                        aacp_state
                            .ear_detection_status
                            .contains(&EarDetectionStatus::InEar),
                        aacp_state.owns,
                        aacp_state.audio_source.clone(),
                        aacp_state.connected_devices.clone(),
                    )
                };
                if !should_take_over_on_playback(
                    has_in_ear,
                    disconnected_because_reversed,
                    owns,
                    audio_source.as_ref(),
                    &local_mac,
                ) {
                    debug!(
                        "Skipping playback takeover (in_ear={}, reversed={}, owns={}, audio_source={:?})",
                        has_in_ear, disconnected_because_reversed, owns, audio_source
                    );
                    continue;
                }
                info!("Media playback started, taking ownership and activating a2dp");
                aacp_manager.set_owns(true).await;
                self.clear_takeover_state().await;
                let _ = control_tx.send((ControlCommandIdentifiers::OwnsConnection, vec![0x01]));
                self.activate_a2dp_profile().await;

                info!("already connected locally, hijacking connection by asking AirPods");

                for device in connected_devices {
                    if !device.mac.eq_ignore_ascii_case(&local_mac) {
                        if let Err(e) = aacp_manager
                            .send_media_information(&local_mac, &device.mac, true)
                            .await
                        {
                            error!("Failed to send media information to {}: {}", device.mac, e);
                        }
                        if let Err(e) = aacp_manager.send_smart_routing_show_ui(&device.mac).await {
                            error!(
                                "Failed to send smart routing show ui to {}: {}",
                                device.mac, e
                            );
                        }
                        if let Err(e) = aacp_manager.send_hijack_request(&device.mac).await {
                            error!("Failed to send hijack request to {}: {}", device.mac, e);
                        }
                    }
                }

                debug!("completed playback takeover process");
            }
        }
    }

    fn check_if_playing_with_conn(conn: &Connection) -> bool {
        Self::list_mpris_services(conn).iter().any(|service| {
            let proxy = conn.with_proxy(service, "/org/mpris/MediaPlayer2", Duration::from_secs(2));
            proxy
                .get::<String>("org.mpris.MediaPlayer2.Player", "PlaybackStatus")
                .map(|s| s == "Playing")
                .unwrap_or(false)
        })
    }

    fn is_kdeconnect_service(service: &str) -> bool {
        service.starts_with("org.mpris.MediaPlayer2.kdeconnect.mpris_")
    }

    pub async fn handle_ear_detection(
        &self,
        old_statuses: Vec<EarDetectionStatus>,
        new_statuses: Vec<EarDetectionStatus>,
    ) {
        debug!(
            "Entering handle_ear_detection with old_statuses: {:?}, new_statuses: {:?}",
            old_statuses, new_statuses
        );

        if new_statuses.is_empty() {
            debug!("Received empty ear detection status list, ignoring");
            return;
        }

        let old_in_ear_data: Vec<bool> = old_statuses
            .iter()
            .map(|s| *s == EarDetectionStatus::InEar)
            .collect();
        let new_in_ear_data: Vec<bool> = new_statuses
            .iter()
            .map(|s| *s == EarDetectionStatus::InEar)
            .collect();

        let in_ear = new_in_ear_data.iter().all(|&b| b);
        let old_all_out = old_in_ear_data.iter().all(|&b| !b);
        let new_has_at_least_one_in = new_in_ear_data.iter().any(|&b| b);
        let new_all_out = new_in_ear_data.iter().all(|&b| !b);

        debug!(
            "Computed states: in_ear={}, old_all_out={}, new_has_at_least_one_in={}, new_all_out={}",
            in_ear, old_all_out, new_has_at_least_one_in, new_all_out
        );

        if new_has_at_least_one_in && old_all_out {
            debug!("Condition met: buds inserted, activating A2DP");
            self.activate_a2dp_profile().await;
        } else if new_all_out {
            debug!("Condition met: buds removed, pausing media and deactivating A2DP");
            self.pause().await;
            self.deactivate_a2dp_profile().await;
        }

        info!(
            "Ear Detection - old_in_ear_data: {:?}, new_in_ear_data: {:?}",
            old_in_ear_data, new_in_ear_data
        );

        let mut old_sorted = old_in_ear_data;
        old_sorted.sort();
        let mut new_sorted = new_in_ear_data;
        new_sorted.sort();
        if new_sorted != old_sorted {
            debug!("Ear data changed, checking resume/pause logic");
            if in_ear {
                debug!("Resuming media as buds are in ear");
                self.resume().await;
            } else if !old_all_out {
                debug!("Pausing media as buds are not fully in ear");
                self.pause().await;
            } else {
                debug!("Playing media");
                self.resume().await;
            }
        }
    }

    pub async fn activate_a2dp_profile(&self) {
        debug!("Entering activate_a2dp_profile");
        let (mac, cached_profile) = {
            let state = self.state.lock().await;
            (
                state.connected_device_mac.clone(),
                state.cached_a2dp_profile.clone(),
            )
        };

        if mac.is_empty() {
            warn!("Connected device MAC is empty, cannot activate A2DP profile");
            return;
        }

        let mut card = {
            let mac_clone = mac.clone();
            tokio::task::spawn_blocking(move || find_card_by_mac_sync(&mac_clone))
                .await
                .unwrap_or(None)
        };

        if let Some(ref c) = card {
            self.state.lock().await.device_index = Some(c.id);
        } else {
            warn!("Could not get device index. Cannot activate A2DP profile.");
            return;
        }

        let has_a2dp = card
            .as_ref()
            .is_some_and(|c| c.profiles.iter().any(|p| p.name.starts_with("a2dp-sink")));

        if !has_a2dp {
            warn!("A2DP profile not available, attempting to restart WirePlumber");
            if self.restart_wire_plumber().await {
                let mac_clone = mac.clone();
                card = tokio::task::spawn_blocking(move || find_card_by_mac_sync(&mac_clone))
                    .await
                    .unwrap_or(None);
                let new_id = card.as_ref().map(|c| c.id);
                self.state.lock().await.device_index = new_id;
                debug!(
                    "Updated device_index after WirePlumber restart: {:?}",
                    new_id
                );
                let retry_has_a2dp = card
                    .as_ref()
                    .is_some_and(|c| c.profiles.iter().any(|p| p.name.starts_with("a2dp-sink")));
                if !retry_has_a2dp {
                    error!("A2DP profile still not available after WirePlumber restart");
                    return;
                }
            } else {
                error!("Could not restart WirePlumber, A2DP profile unavailable");
                return;
            }
        }

        let Some(card) = card else {
            error!("Device index not available for activating profile.");
            return;
        };

        if let Some(active) = card.active_profile.as_deref()
            && active.starts_with("a2dp-sink")
            && card.profiles.iter().any(|p| p.name == active)
        {
            debug!("A2DP profile already active ({active}); skipping wpctl set-profile");
            if active != cached_profile {
                self.state.lock().await.cached_a2dp_profile = active.to_string();
            }
            return;
        }

        let Some(preferred_profile) = select_preferred_a2dp_profile(&card, &cached_profile) else {
            error!("No suitable A2DP profile found");
            return;
        };

        let card_id = card.id;
        let profile_index = preferred_profile.index;
        let profile_name = preferred_profile.name.clone();

        if profile_name != cached_profile {
            self.state.lock().await.cached_a2dp_profile = profile_name.clone();
        }

        info!("Activating A2DP profile for AirPods: {}", profile_name);
        let success = tokio::task::spawn_blocking(move || {
            set_card_profile_index_sync(card_id, profile_index)
        })
        .await
        .unwrap_or(false);

        if success {
            info!("Successfully activated A2DP profile: {}", profile_name);
        } else {
            warn!("Failed to activate A2DP profile: {}", profile_name);
        }
    }

    fn pause_playing_services_sync() -> Vec<String> {
        let conn = match Connection::new_session() {
            Ok(c) => c,
            Err(_) => return Vec::new(),
        };
        let mut paused_services = Vec::new();

        for service in Self::list_mpris_services(&conn) {
            debug!("Checking playback status for service: {}", service);
            let proxy =
                conn.with_proxy(&service, "/org/mpris/MediaPlayer2", Duration::from_secs(5));

            if let Ok(playback_status) =
                proxy.get::<String>("org.mpris.MediaPlayer2.Player", "PlaybackStatus")
                && playback_status == "Playing"
            {
                if proxy
                    .method_call::<(), _, &str, &str>("org.mpris.MediaPlayer2.Player", "Pause", ())
                    .is_ok()
                {
                    info!("Paused playback for: {}", service);
                    paused_services.push(service);
                } else {
                    error!("Failed to pause {}", service);
                }
            }
        }

        paused_services
    }

    async fn pause(&self) {
        debug!("Pausing playback");

        let paused_services = tokio::task::spawn_blocking(Self::pause_playing_services_sync)
            .await
            .unwrap_or_else(|e| {
                error!("Failed to join pause media task: {e}");
                Vec::new()
            });

        if !paused_services.is_empty() {
            info!("Paused {} media player(s) via DBus", paused_services.len());
            let mut state = self.state.lock().await;
            state.paused_by_app_services = paused_services;
            state.is_playing = false;
        } else {
            info!("No playing media players found to pause");
        }
    }

    pub async fn pause_all_media(&self) {
        debug!("Pausing all media (without tracking for resume)");

        let paused_count = tokio::task::spawn_blocking(Self::pause_playing_services_sync)
            .await
            .map(|services| services.len())
            .unwrap_or_else(|e| {
                error!("Failed to join pause-all media task: {e}");
                0
            });

        if paused_count > 0 {
            info!(
                "Paused {} media player(s) due to ownership loss",
                paused_count
            );
            self.state.lock().await.is_playing = false;
        } else {
            debug!("No playing media players found to pause");
        }
    }

    async fn resume(&self) {
        debug!("Resuming playback");
        let services = self.state.lock().await.paused_by_app_services.clone();

        if services.is_empty() {
            debug!("No services to resume");
            return;
        }

        let resumed_count = tokio::task::spawn_blocking(move || {
            let conn = match Connection::new_session() {
                Ok(c) => c,
                Err(_) => return 0,
            };
            let mut resumed_count = 0;
            for service in services {
                let proxy =
                    conn.with_proxy(&service, "/org/mpris/MediaPlayer2", Duration::from_secs(5));
                if proxy
                    .method_call::<(), _, &str, &str>("org.mpris.MediaPlayer2.Player", "Play", ())
                    .is_ok()
                {
                    info!("Resumed playback for: {}", service);
                    resumed_count += 1;
                } else {
                    warn!("Failed to resume {}", service);
                }
            }
            resumed_count
        })
        .await
        .unwrap_or_else(|e| {
            error!("Failed to join resume media task: {e}");
            0
        });

        if resumed_count > 0 {
            info!("Resumed {} media player(s) via DBus", resumed_count);
            self.state.lock().await.paused_by_app_services.clear();
        } else {
            error!("Failed to resume any media players via DBus");
        }
    }

    pub async fn next_track(&self) {
        info!("Skipping to next track");
        self.mpris_command("Next").await;
    }

    pub async fn previous_track(&self) {
        info!("Going to previous track");
        self.mpris_command("Previous").await;
    }

    async fn restart_wire_plumber(&self) -> bool {
        if std::path::Path::new("/.flatpak-info").exists() {
            warn!("Skipping WirePlumber restart inside Flatpak sandbox");
            return false;
        }
        info!("Restarting WirePlumber to rediscover A2DP profiles");
        let result = tokio::task::spawn_blocking(|| {
            run_command_with_timeout(
                Command::new("systemctl").args(["--user", "restart", "wireplumber"]),
                WIREPLUMBER_RESTART_TIMEOUT,
            )
        })
        .await;

        match result {
            Ok(Ok(output)) if output.status.success() => {
                info!("WirePlumber restarted successfully");
                tokio::time::sleep(Duration::from_secs(2)).await;
                true
            }
            Ok(Ok(output)) => {
                error!(
                    "Failed to restart WirePlumber ({}): {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                );
                false
            }
            Ok(Err(e)) => {
                error!("Failed to run systemctl to restart WirePlumber: {e}");
                false
            }
            Err(e) => {
                error!("Failed to join WirePlumber restart task: {e}");
                false
            }
        }
    }

    async fn get_audio_device_index(&self, mac: &str) -> Option<u32> {
        if mac.is_empty() {
            return None;
        }
        let mac_clone = mac.to_string();

        tokio::task::spawn_blocking(move || find_card_by_mac_sync(&mac_clone).map(|c| c.id))
            .await
            .unwrap_or(None)
    }

    pub async fn deactivate_a2dp_profile(&self) {
        debug!("Entering deactivate_a2dp_profile");
        let (mut device_index, mac) = {
            let state = self.state.lock().await;
            (state.device_index, state.connected_device_mac.clone())
        };

        if mac.is_empty() {
            warn!("Connected device MAC is empty, cannot deactivate A2DP profile");
            return;
        }

        if device_index.is_none() {
            device_index = self.get_audio_device_index(&mac).await;
            if let Some(idx) = device_index {
                self.state.lock().await.device_index = Some(idx);
            }
        }

        let Some(device_index) = device_index else {
            warn!("Connected device index is empty, cannot deactivate A2DP profile");
            return;
        };

        info!("Deactivating A2DP profile for AirPods by setting to off");

        let success =
            tokio::task::spawn_blocking(move || set_card_profile_sync(device_index, "off"))
                .await
                .unwrap_or(false);

        if success {
            info!("Successfully deactivated A2DP profile");
        } else {
            warn!("Failed to deactivate A2DP profile");
        }
    }

    pub async fn handle_conversational_awareness(&self, status: u8) {
        debug!(
            "Entering handle_conversational_awareness with status: {}",
            status
        );

        let mac = self.state.lock().await.connected_device_mac.clone();
        if mac.is_empty() {
            debug!("No connected device MAC, skipping conversational awareness");
            return;
        }

        let sink = match get_sink_name_by_mac(&mac).await {
            Some(s) => s,
            None => {
                warn!(
                    "Could not find sink for MAC {}, skipping conversational awareness",
                    mac
                );
                return;
            }
        };

        let current_volume_opt = tokio::task::spawn_blocking({
            let sink = sink.clone();
            move || get_sink_volume_percent_by_name_sync(&sink)
        })
        .await
        .unwrap_or(None);

        match status {
            1 => {
                let Some(original) = current_volume_opt else {
                    warn!(
                        "Conversation start (1): could not read current volume for sink {}, skipping duck",
                        sink
                    );
                    return;
                };
                debug!("Conversation start (1). Current volume: {}", original);
                {
                    let mut state = self.state.lock().await;
                    if !state.conv_conversation_started {
                        state.conv_original_volume = Some(original);
                        state.conv_conversation_started = true;
                        state.conv_generation = state.conv_generation.wrapping_add(1);
                    } else {
                        debug!(
                            "Conversation already started; not overwriting conv_original_volume"
                        );
                    }
                }
                if original > 25 {
                    let sink_clone = sink.clone();
                    let ok = tokio::task::spawn_blocking(move || {
                        transition_sink_volume(&sink_clone, 25)
                    })
                    .await
                    .unwrap_or(false);
                    if ok {
                        info!(
                            "Conversation start: lowered volume to 25% (original {})",
                            original
                        );
                    } else {
                        warn!("Conversation start: failed to lower volume to 25%");
                    }
                } else {
                    debug!("Original volume {} <= 25, not reducing to 25", original);
                }
            }
            2 => {
                let original = self.state.lock().await.conv_original_volume;
                if let Some(orig) = original {
                    debug!("Conversation reduce (2). Original: {}", orig);
                    if orig > 15 {
                        let sink_clone = sink.clone();
                        let ok = tokio::task::spawn_blocking(move || {
                            transition_sink_volume(&sink_clone, 15)
                        })
                        .await
                        .unwrap_or(false);
                        if ok {
                            info!(
                                "Conversation reduce: lowered volume to 15% (original {})",
                                orig
                            );
                        } else {
                            warn!("Conversation reduce: failed to lower volume to 15%");
                        }
                    } else {
                        debug!("Original {} <= 15, not reducing to 15", orig);
                    }
                } else {
                    debug!("No original volume known for status 2, skipping");
                }
            }
            3 => {
                let (conv_started, conv_original) = {
                    let state = self.state.lock().await;
                    (state.conv_conversation_started, state.conv_original_volume)
                };
                if !conv_started {
                    debug!("Received status 3 but conversation was not started; ignoring increase");
                    return;
                }
                if let Some(orig) = conv_original {
                    let target = orig.min(25);
                    let sink_clone = sink.clone();
                    let ok = tokio::task::spawn_blocking(move || {
                        transition_sink_volume(&sink_clone, target)
                    })
                    .await
                    .unwrap_or(false);
                    if ok {
                        info!(
                            "Conversation partial increase (3): set volume to {} (original {})",
                            target, orig
                        );
                    } else {
                        warn!(
                            "Conversation partial increase (3): failed to set volume to {}",
                            target
                        );
                    }
                } else if let Some(orig_from_current) = current_volume_opt {
                    let target = orig_from_current.min(25);
                    let sink_clone = sink.clone();
                    let ok = tokio::task::spawn_blocking(move || {
                        transition_sink_volume(&sink_clone, target)
                    })
                    .await
                    .unwrap_or(false);
                    if ok {
                        info!(
                            "Conversation partial increase (3) with fallback current: set volume to {} (measured {})",
                            target, orig_from_current
                        );
                    } else {
                        warn!(
                            "Conversation partial increase (3): failed to set volume to {}",
                            target
                        );
                    }
                } else {
                    debug!("No original volume known for status 3, skipping");
                }
            }
            4 | 6 | 7 => {
                debug!("Conversation end ({}), restoring volume if needed", status);
                self.restore_volume_if_needed(&sink).await;
            }
            _ => {
                debug!("Conversation status ({}), ignoring", status);
            }
        }
    }

    async fn mpris_command(&self, command: &'static str) {
        tokio::task::spawn_blocking(move || {
            let conn = match Connection::new_session() {
                Ok(c) => c,
                Err(_) => return,
            };

            let services = Self::list_mpris_services(&conn);
            let mut playing = None;
            let mut fallback = None;

            for service in &services {
                let proxy =
                    conn.with_proxy(service, "/org/mpris/MediaPlayer2", Duration::from_secs(5));
                if let Ok(status) =
                    proxy.get::<String>("org.mpris.MediaPlayer2.Player", "PlaybackStatus")
                    && status == "Playing"
                    && playing.is_none()
                {
                    playing = Some(service);
                }
                if fallback.is_none() {
                    fallback = Some(service);
                }
            }

            if let Some(service) = playing.or(fallback) {
                let proxy =
                    conn.with_proxy(service, "/org/mpris/MediaPlayer2", Duration::from_secs(5));
                if proxy
                    .method_call::<(), _, &str, &str>("org.mpris.MediaPlayer2.Player", command, ())
                    .is_ok()
                {
                    info!("Sent {} to: {}", command, service);
                } else {
                    debug!("Failed to send {} to: {}", command, service);
                }
            }
        })
        .await
        .unwrap_or_else(|e| error!("Failed to join MPRIS command task: {e}"));
    }

    async fn restore_volume_if_needed(&self, sink: &str) {
        let (maybe_original, conv_gen) = {
            let state = self.state.lock().await;
            if state.conv_conversation_started {
                (state.conv_original_volume, state.conv_generation)
            } else {
                return;
            }
        };

        let restored = if let Some(orig) = maybe_original {
            let sink = sink.to_string();
            let ok = tokio::task::spawn_blocking(move || transition_sink_volume(&sink, orig))
                .await
                .unwrap_or(false);
            if !ok {
                warn!(
                    "Conversation end: failed to restore volume to {}%; retaining saved volume",
                    orig
                );
            }
            ok
        } else {
            true
        };

        if restored {
            let mut state = self.state.lock().await;
            if state.conv_conversation_started && state.conv_generation == conv_gen {
                state.conv_original_volume = None;
                state.conv_conversation_started = false;
            }
        }
    }

    fn list_mpris_services(conn: &Connection) -> Vec<String> {
        let proxy = conn.with_proxy(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            Duration::from_secs(5),
        );

        let (names,): (Vec<String>,) =
            match proxy.method_call("org.freedesktop.DBus", "ListNames", ()) {
                Ok(n) => n,
                Err(_) => return vec![],
            };

        names
            .into_iter()
            .filter(|s| s.starts_with("org.mpris.MediaPlayer2.") && !Self::is_kdeconnect_service(s))
            .collect()
    }
}

// --- Native PipeWire / WirePlumber helpers ---

pub(crate) fn run_command_with_timeout(cmd: &mut Command, timeout: Duration) -> io::Result<Output> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    // Drain stdout/stderr on helper threads so large output (e.g., pw-dump) cannot block on pipe buffers.
    let stdout_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = stdout_handle {
                        let _ = h.join();
                    }
                    if let Some(h) = stderr_handle {
                        let _ = h.join();
                    }
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "command timed out"));
                }
                std::thread::sleep(COMMAND_POLL_INTERVAL);
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(h) = stdout_handle {
                    let _ = h.join();
                }
                if let Some(h) = stderr_handle {
                    let _ = h.join();
                }
                return Err(e);
            }
        }
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

pub(crate) fn pw_dump_objects_with_timeout(timeout: Duration) -> Option<Vec<Value>> {
    let output = match run_command_with_timeout(&mut Command::new("pw-dump"), timeout) {
        Ok(out) => out,
        Err(e) => {
            warn!("pw-dump failed: {e}");
            return None;
        }
    };
    if !output.status.success() {
        warn!(
            "pw-dump exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        return None;
    }
    match serde_json::from_slice::<Value>(&output.stdout) {
        Ok(Value::Array(items)) => Some(items),
        Ok(_) => {
            warn!("pw-dump returned unexpected JSON root type");
            None
        }
        Err(e) => {
            warn!("Failed to parse pw-dump JSON: {e}");
            None
        }
    }
}

pub(crate) fn pw_dump_objects() -> Option<Vec<Value>> {
    pw_dump_objects_with_timeout(COMMAND_TIMEOUT)
}

fn parse_cards_from_pw_dump(objects: &[Value]) -> Vec<PwDeviceInfo> {
    let mut cards = Vec::new();
    for obj in objects {
        if obj.get("type").and_then(Value::as_str) != Some("PipeWire:Interface:Device") {
            continue;
        }
        let Some(id) = obj
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
        else {
            continue;
        };
        let info = obj.get("info");
        let props = info.and_then(|i| i.get("props"));
        let mac = props
            .and_then(|p| p.get("api.bluez5.address"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let device_name = props
            .and_then(|p| p.get("device.name"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let params = info.and_then(|i| i.get("params"));
        let active_profile = params
            .and_then(|p| p.get("Profile"))
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        let profiles = params
            .and_then(|p| p.get("EnumProfile"))
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|p| {
                        if p.get("available").and_then(Value::as_str) == Some("no") {
                            return None;
                        }
                        let index = p
                            .get("index")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())?;
                        let name = p.get("name").and_then(Value::as_str)?.to_string();
                        let priority = p
                            .get("priority")
                            .and_then(Value::as_u64)
                            .and_then(|v| u32::try_from(v).ok())
                            .unwrap_or(0);
                        Some(PwProfile {
                            index,
                            name,
                            priority,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        cards.push(PwDeviceInfo {
            id,
            mac,
            device_name,
            active_profile,
            profiles,
        });
    }
    cards
}

fn find_audio_device_in_cards<'a>(
    cards: &'a [PwDeviceInfo],
    mac: &str,
) -> Option<&'a PwDeviceInfo> {
    if mac.is_empty() {
        return None;
    }
    let mac_underscore = mac.replace(':', "_").to_uppercase();
    cards.iter().find(|c| {
        c.mac
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case(mac))
            || c.device_name
                .as_deref()
                .is_some_and(|n| n.to_uppercase().contains(&mac_underscore))
    })
}

fn find_card_by_mac_sync(mac: &str) -> Option<PwDeviceInfo> {
    if mac.is_empty() {
        return None;
    }
    let objects = pw_dump_objects()?;
    let cards = parse_cards_from_pw_dump(&objects);
    match find_audio_device_in_cards(&cards, mac) {
        Some(card) => {
            info!(
                "Found PipeWire Bluetooth device id for MAC {}: {}",
                mac, card.id
            );
            Some(card.clone())
        }
        None => {
            error!(
                "No matching PipeWire Bluetooth device found for MAC address: {}",
                mac
            );
            None
        }
    }
}

fn a2dp_profile_fallback_rank(name: &str) -> u8 {
    match name {
        "a2dp-sink" => 3,
        "a2dp-sink-sbc" => 2,
        "a2dp-sink-sbc_xq" => 1,
        _ => 0,
    }
}

fn select_preferred_a2dp_profile<'a>(
    card: &'a PwDeviceInfo,
    cached_profile: &str,
) -> Option<&'a PwProfile> {
    if !cached_profile.is_empty()
        && let Some(p) = card
            .profiles
            .iter()
            .find(|p| p.name == cached_profile && p.name.starts_with("a2dp-sink"))
    {
        debug!("Using cached A2DP profile: {}", cached_profile);
        return Some(p);
    }
    let best = card
        .profiles
        .iter()
        .filter(|p| p.name.starts_with("a2dp-sink"))
        .max_by_key(|p| (p.priority, a2dp_profile_fallback_rank(&p.name)));
    if let Some(p) = best {
        info!(
            "Selected best available A2DP profile: {} (priority {})",
            p.name, p.priority
        );
    } else {
        debug!("No suitable A2DP profile found");
    }
    best
}

fn parse_sink_id_for_mac(objects: &[Value], mac: &str) -> Option<u32> {
    if mac.is_empty() {
        return None;
    }
    let mac_underscore = mac.replace(':', "_").to_uppercase();
    let cards = parse_cards_from_pw_dump(objects);
    let card_id = find_audio_device_in_cards(&cards, mac).map(|c| c.id);

    let mut addr_match = None;
    let mut name_match = None;

    for obj in objects {
        if obj.get("type").and_then(Value::as_str) != Some("PipeWire:Interface:Node") {
            continue;
        }
        let Some(props) = obj.get("info").and_then(|i| i.get("props")) else {
            continue;
        };
        if props.get("media.class").and_then(Value::as_str) != Some("Audio/Sink") {
            continue;
        }
        let Some(node_id) = obj
            .get("id")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
        else {
            continue;
        };

        if card_id.is_some()
            && props
                .get("device.id")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                == card_id
        {
            return Some(node_id);
        }
        if addr_match.is_none()
            && props
                .get("api.bluez5.address")
                .and_then(Value::as_str)
                .is_some_and(|a| a.eq_ignore_ascii_case(mac))
        {
            addr_match = Some(node_id);
        }
        if name_match.is_none()
            && props
                .get("node.name")
                .and_then(Value::as_str)
                .is_some_and(|n| n.to_uppercase().contains(&mac_underscore))
        {
            name_match = Some(node_id);
        }
    }
    addr_match.or(name_match)
}

fn parse_wpctl_volume_percent(output: &str) -> Option<u32> {
    let val_str = output
        .split_whitespace()
        .skip_while(|t| *t != "Volume:")
        .nth(1)?;
    let vol: f64 = val_str.parse().ok()?;
    if !vol.is_finite() || vol < 0.0 {
        return None;
    }
    Some((vol.min(1.5) * 100.0).round() as u32)
}

fn get_sink_volume_percent_by_name_sync(sink_id: &str) -> Option<u32> {
    let output = match run_command_with_timeout(
        Command::new("wpctl").args(["get-volume", sink_id]),
        COMMAND_TIMEOUT,
    ) {
        Ok(out) => out,
        Err(e) => {
            warn!("wpctl get-volume {} failed: {e}", sink_id);
            return None;
        }
    };
    if !output.status.success() {
        warn!(
            "wpctl get-volume {} failed: {}",
            sink_id,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        return None;
    }
    parse_wpctl_volume_percent(&String::from_utf8_lossy(&output.stdout))
}

fn set_card_profile_index_sync(card_id: u32, profile_index: u32) -> bool {
    match run_command_with_timeout(
        Command::new("wpctl").args([
            "set-profile",
            &card_id.to_string(),
            &profile_index.to_string(),
        ]),
        COMMAND_TIMEOUT,
    ) {
        Ok(out) if out.status.success() => true,
        Ok(out) => {
            error!(
                "wpctl set-profile {} {} failed: {}",
                card_id,
                profile_index,
                String::from_utf8_lossy(&out.stderr).trim()
            );
            false
        }
        Err(e) => {
            error!("Failed to run wpctl set-profile: {e}");
            false
        }
    }
}

fn set_card_profile_sync(card_id: u32, profile_name: &str) -> bool {
    let Some(objects) = pw_dump_objects() else {
        return false;
    };
    let Some(profile_index) = parse_cards_from_pw_dump(&objects)
        .into_iter()
        .find(|c| c.id == card_id)
        .and_then(|c| c.profiles.into_iter().find(|p| p.name == profile_name))
        .map(|p| p.index)
    else {
        warn!(
            "PipeWire profile '{}' not found for device id {}",
            profile_name, card_id
        );
        return false;
    };

    set_card_profile_index_sync(card_id, profile_index)
}

pub fn transition_sink_volume(sink_id: &str, target_volume: u32) -> bool {
    let pct = format!("{}%", target_volume.min(150));
    match run_command_with_timeout(
        Command::new("wpctl").args(["set-volume", sink_id, &pct]),
        COMMAND_TIMEOUT,
    ) {
        Ok(out) if out.status.success() => true,
        Ok(out) => {
            error!(
                "wpctl set-volume {} {} failed: {}",
                sink_id,
                pct,
                String::from_utf8_lossy(&out.stderr).trim()
            );
            false
        }
        Err(e) => {
            error!("Failed to run wpctl set-volume: {e}");
            false
        }
    }
}

async fn get_sink_name_by_mac(mac: &str) -> Option<String> {
    if mac.is_empty() {
        return None;
    }
    let mac_clone = mac.to_string();

    tokio::task::spawn_blocking(move || {
        let objects = pw_dump_objects()?;
        match parse_sink_id_for_mac(&objects, &mac_clone) {
            Some(id) => {
                info!("Found PipeWire sink id for MAC {}: {}", mac_clone, id);
                Some(id.to_string())
            }
            None => {
                error!(
                    "No matching PipeWire sink found for MAC address: {}",
                    mac_clone
                );
                None
            }
        }
    })
    .await
    .unwrap_or(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wpctl_volume_output() {
        assert_eq!(parse_wpctl_volume_percent("Volume: 0.75\n"), Some(75));
        assert_eq!(
            parse_wpctl_volume_percent("Volume: 0.42 [MUTED]\n"),
            Some(42)
        );
        assert_eq!(parse_wpctl_volume_percent("Volume: 0.00"), Some(0));
        assert_eq!(parse_wpctl_volume_percent("Volume: 1.25"), Some(125));
        assert_eq!(parse_wpctl_volume_percent("Volume: 2.00"), Some(150));
        assert_eq!(parse_wpctl_volume_percent("Volume: NaN"), None);
        assert_eq!(parse_wpctl_volume_percent("Volume: inf"), None);
        assert_eq!(parse_wpctl_volume_percent("Volume: -0.50"), None);
        assert_eq!(parse_wpctl_volume_percent("not a volume"), None);
    }

    #[test]
    fn parses_pipewire_cards_and_sink_for_mac() {
        let sample: Value = serde_json::json!([
            {
                "id": 96,
                "type": "PipeWire:Interface:Device",
                "info": {
                    "props": {
                        "device.name": "bluez_card.AA_BB_CC_DD_EE_FF",
                        "device.api": "bluez5",
                        "api.bluez5.address": "AA:BB:CC:DD:EE:FF"
                    },
                    "params": {
                        "EnumProfile": [
                            { "index": 0, "name": "off" },
                            { "index": 131076, "name": "a2dp-sink", "available": "no" },
                            { "index": 131074, "name": "a2dp-sink-sbc_xq", "available": "yes" }
                        ]
                    }
                }
            },
            {
                "id": 110,
                "type": "PipeWire:Interface:Node",
                "info": {
                    "props": {
                        "media.class": "Audio/Sink",
                        "node.name": "bluez_output.AA_BB_CC_DD_EE_FF.legacy"
                    }
                }
            },
            {
                "id": 120,
                "type": "PipeWire:Interface:Node",
                "info": {
                    "props": {
                        "media.class": "Audio/Sink",
                        "device.id": 96,
                        "node.name": "bluez_output.AA_BB_CC_DD_EE_FF.1"
                    }
                }
            }
        ]);
        let objects = sample.as_array().unwrap();
        let cards = parse_cards_from_pw_dump(objects);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].id, 96);
        assert_eq!(cards[0].profiles.len(), 2);
        assert_eq!(cards[0].profiles[1].index, 131074);
        assert_eq!(
            select_preferred_a2dp_profile(&cards[0], "").map(|p| p.index),
            Some(131074)
        );
        assert_eq!(
            parse_sink_id_for_mac(objects, "aa:bb:cc:dd:ee:ff"),
            Some(120)
        );
        assert_eq!(parse_sink_id_for_mac(objects, ""), None);
        assert_eq!(parse_sink_id_for_mac(objects, "11:22:33:44:55:66"), None);
    }

    #[test]
    fn selects_highest_priority_a2dp_profile_and_parses_active_profile() {
        let sample: Value = serde_json::json!([
            {
                "id": 96,
                "type": "PipeWire:Interface:Device",
                "info": {
                    "props": {
                        "device.name": "bluez_card.30_82_16_15_66_1F",
                        "api.bluez5.address": "30:82:16:15:66:1F"
                    },
                    "params": {
                        "Profile": [
                            { "index": 131076, "name": "a2dp-sink", "available": "yes", "priority": 133 }
                        ],
                        "EnumProfile": [
                            { "index": 0, "name": "off", "available": "yes", "priority": 0 },
                            { "index": 131073, "name": "a2dp-sink-sbc", "available": "yes", "priority": 132 },
                            { "index": 131074, "name": "a2dp-sink-sbc_xq", "available": "yes", "priority": 131 },
                            { "index": 131076, "name": "a2dp-sink", "available": "yes", "priority": 133 },
                            { "index": 196865, "name": "headset-head-unit", "available": "yes", "priority": 6 }
                        ]
                    }
                }
            }
        ]);
        let objects = sample.as_array().unwrap();
        let card = &parse_cards_from_pw_dump(objects)[0];
        assert_eq!(card.active_profile.as_deref(), Some("a2dp-sink"));
        assert_eq!(
            select_preferred_a2dp_profile(card, "").map(|p| p.name.as_str()),
            Some("a2dp-sink")
        );
        // Preserves cached A2DP profile when still available.
        assert_eq!(
            select_preferred_a2dp_profile(card, "a2dp-sink-sbc").map(|p| p.name.as_str()),
            Some("a2dp-sink-sbc")
        );
        // Ignores non-A2DP cached profile.
        assert_eq!(
            select_preferred_a2dp_profile(card, "headset-head-unit").map(|p| p.name.as_str()),
            Some("a2dp-sink")
        );

        // When priorities are equal/absent, fall back to a2dp-sink > sbc > sbc_xq.
        let equal_prio = PwDeviceInfo {
            id: 1,
            mac: None,
            device_name: None,
            active_profile: Some("off".to_string()),
            profiles: vec![
                PwProfile {
                    index: 131074,
                    name: "a2dp-sink-sbc_xq".to_string(),
                    priority: 0,
                },
                PwProfile {
                    index: 131073,
                    name: "a2dp-sink-sbc".to_string(),
                    priority: 0,
                },
                PwProfile {
                    index: 131076,
                    name: "a2dp-sink".to_string(),
                    priority: 0,
                },
            ],
        };
        assert_eq!(
            select_preferred_a2dp_profile(&equal_prio, "").map(|p| p.name.as_str()),
            Some("a2dp-sink")
        );
    }

    #[test]
    fn run_command_with_timeout_handles_success_and_timeout() {
        let ok_out = run_command_with_timeout(
            Command::new("sh").args(["-c", "printf hello"]),
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(ok_out.status.success());
        assert_eq!(ok_out.stdout, b"hello");

        let err = run_command_with_timeout(
            Command::new("sh").args(["-c", "sleep 2"]),
            Duration::from_millis(80),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
    }

    #[test]
    fn playback_takeover_guard_skips_when_already_owned_or_reversed() {
        let local = "AA:BB:CC:DD:EE:FF";
        let remote = AudioSource {
            mac: "11:22:33:44:55:66".to_string(),
            r#type: AudioSourceType::Media,
        };
        let local_src = AudioSource {
            mac: local.to_string(),
            r#type: AudioSourceType::Media,
        };
        let none_src = AudioSource {
            mac: "11:22:33:44:55:66".to_string(),
            r#type: AudioSourceType::None,
        };

        assert!(!should_take_over_on_playback(
            false, false, false, None, local
        ));
        assert!(!should_take_over_on_playback(
            true,
            true,
            false,
            Some(&remote),
            local
        ));
        assert!(!should_take_over_on_playback(
            true, false, true, None, local
        ));
        assert!(!should_take_over_on_playback(
            true,
            false,
            true,
            Some(&local_src),
            local
        ));
        assert!(!should_take_over_on_playback(
            true,
            false,
            true,
            Some(&none_src),
            local
        ));
        assert!(should_take_over_on_playback(
            true, false, false, None, local
        ));
        assert!(should_take_over_on_playback(
            true,
            false,
            true,
            Some(&remote),
            local
        ));
    }
}
