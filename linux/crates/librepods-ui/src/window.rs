use crate::airpods::{
    AirPodsCallbacks, AirPodsView, MoveBackFn, RemoveFn, RenameFn, SendCmdFn, SendCustomEqFn,
    SendDebouncedFn, SendHeadphoneAccFn,
};
use crate::components::{info_row, rail_button, short_device_label, show_toast};
use crate::messages::BluetoothUIMessage;
use crate::nothing::NothingView;
use crate::style;
use crate::tray::MyTray;
use bluer::Address;
use gtk::gio;
use gtk::glib;
use gtk4 as gtk;
use ksni::Handle;
use libadwaita as adw;
use libadwaita::prelude::*;
use librepods_bluetooth::att::ATTHandles;
use librepods_bluetooth::managers::DeviceManagers;
use librepods_core::autostart::{is_autostart_enabled, set_autostart_enabled};
use librepods_core::models::{
    AirPodsState, DeviceData, DeviceState, DeviceType, NothingAncMode, NothingState,
};
use librepods_core::protocol_types::{
    AACPEvent, ControlCommandIdentifiers, ControlCommandStatus, CustomEq, HeadphoneAccommodation,
};
use librepods_core::settings::{AppSettings, load_devices_map, save_devices_map};
use log::{debug, error, info};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::RwLock;
use tokio::sync::mpsc::UnboundedReceiver;

const SLIDER_DEBOUNCE_MS: u64 = 150;

#[derive(Clone, Debug, PartialEq, Eq)]
enum ActivePage {
    None,
    Device(String),
    Settings,
    AddDevice,
}

struct UiState {
    settings: AppSettings,
    stem_control: Arc<AtomicBool>,
    tray_handle: Option<Handle<MyTray>>,
    tokio_handle: tokio::runtime::Handle,
    device_managers: Arc<RwLock<HashMap<String, DeviceManagers>>>,
    connected_devices: Vec<String>,
    devices_list: HashMap<String, DeviceData>,
    device_states: HashMap<String, DeviceState>,
    airpods_views: HashMap<String, Rc<AirPodsView>>,
    nothing_views: HashMap<String, Rc<NothingView>>,
    active_page: ActivePage,
    debounce_timers: HashMap<(String, ControlCommandIdentifiers), glib::SourceId>,
    custom_eq_timers: HashMap<String, glib::SourceId>,
    ha_timers: HashMap<String, glib::SourceId>,
    toast_overlay: adw::ToastOverlay,
    rail_devices_box: gtk::Box,
    rail_settings_holder: gtk::Box,
    content_stack: gtk::Stack,
    add_device_group: adw::PreferencesGroup,
    add_device_list: Option<gtk::ListBox>,
    _hold: gio::ApplicationHoldGuard,
}

impl UiState {
    fn cancel_debounce_timers(&mut self, mac: &str) {
        let keys: Vec<_> = self
            .debounce_timers
            .keys()
            .filter(|(m, _)| m == mac)
            .cloned()
            .collect();
        for key in keys {
            if let Some(source_id) = self.debounce_timers.remove(&key) {
                source_id.remove();
            }
        }
        if let Some(source_id) = self.custom_eq_timers.remove(mac) {
            source_id.remove();
        }
        if let Some(source_id) = self.ha_timers.remove(mac) {
            source_id.remove();
        }
    }

    fn teardown_device_views(
        &mut self,
        mac: &str,
    ) -> (
        Option<Rc<AirPodsView>>,
        Option<Rc<NothingView>>,
        Option<ActivePage>,
    ) {
        self.cancel_debounce_timers(mac);
        self.device_states.remove(mac);
        let ap_view = self.airpods_views.remove(mac);
        let n_view = self.nothing_views.remove(mac);
        let next = if matches!(&self.active_page, ActivePage::Device(m) if m == mac) {
            self.connected_devices
                .iter()
                .find(|m| m.as_str() != mac)
                .cloned()
                .map(ActivePage::Device)
                .or(Some(ActivePage::None))
        } else {
            None
        };
        (ap_view, n_view, next)
    }

    fn spawn_airpods_cmd(
        managers: Arc<RwLock<HashMap<String, DeviceManagers>>>,
        tokio_handle: tokio::runtime::Handle,
        overlay: adw::ToastOverlay,
        mac: String,
        id: ControlCommandIdentifiers,
        payload: Vec<u8>,
    ) {
        let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
        tokio_handle.spawn(async move {
            let res = async {
                let guard = managers.read().await;
                let dev = guard
                    .get(&mac)
                    .ok_or_else(|| format!("Device {} is not available", mac))?;
                let aacp = dev
                    .aacp()
                    .ok_or_else(|| format!("AACP manager unavailable for {}", mac))?;
                drop(guard);
                aacp.send_control_command(id, &payload)
                    .await
                    .map_err(|e| format!("Failed to send {}: {}", id, e))
            }
            .await;
            let _ = tx.send(res);
        });
        glib::MainContext::default().spawn_local(async move {
            if let Ok(Err(err)) = rx.await {
                error!("{}", err);
                show_toast(&overlay, &err, 4);
            }
        });
    }

    fn spawn_custom_eq(
        managers: Arc<RwLock<HashMap<String, DeviceManagers>>>,
        tokio_handle: tokio::runtime::Handle,
        overlay: adw::ToastOverlay,
        mac: String,
        eq: CustomEq,
    ) {
        let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
        tokio_handle.spawn(async move {
            let res = async {
                let guard = managers.read().await;
                let dev = guard
                    .get(&mac)
                    .ok_or_else(|| format!("Device {} is not available", mac))?;
                let aacp = dev
                    .aacp()
                    .ok_or_else(|| format!("AACP manager unavailable for {}", mac))?;
                drop(guard);
                aacp.send_custom_eq(eq)
                    .await
                    .map_err(|e| format!("Failed to update Custom EQ: {}", e))
            }
            .await;
            let _ = tx.send(res);
        });
        glib::MainContext::default().spawn_local(async move {
            if let Ok(Err(err)) = rx.await {
                error!("{}", err);
                show_toast(&overlay, &err, 4);
            }
        });
    }

    fn spawn_headphone_accommodation(
        managers: Arc<RwLock<HashMap<String, DeviceManagers>>>,
        tokio_handle: tokio::runtime::Handle,
        overlay: adw::ToastOverlay,
        mac: String,
        ha: HeadphoneAccommodation,
    ) {
        let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
        tokio_handle.spawn(async move {
            let res = async {
                let guard = managers.read().await;
                let dev = guard
                    .get(&mac)
                    .ok_or_else(|| format!("Device {} is not available", mac))?;
                let aacp = dev
                    .aacp()
                    .ok_or_else(|| format!("AACP manager unavailable for {}", mac))?;
                drop(guard);
                aacp.send_headphone_accommodation(&ha)
                    .await
                    .map_err(|e| format!("Failed to update Headphone Accommodations: {}", e))
            }
            .await;
            let _ = tx.send(res);
        });
        glib::MainContext::default().spawn_local(async move {
            if let Ok(Err(err)) = rx.await {
                error!("{}", err);
                show_toast(&overlay, &err, 4);
            }
        });
    }

    fn spawn_move_back(
        managers: Arc<RwLock<HashMap<String, DeviceManagers>>>,
        tokio_handle: tokio::runtime::Handle,
        overlay: adw::ToastOverlay,
        mac: String,
    ) {
        let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
        tokio_handle.spawn(async move {
            let res = async {
                let guard = managers.read().await;
                let dev = guard
                    .get(&mac)
                    .ok_or_else(|| format!("Device {} is not available", mac))?;
                let aacp = dev
                    .aacp()
                    .ok_or_else(|| format!("AACP manager unavailable for {}", mac))?;
                drop(guard);
                if aacp.request_move_back().await {
                    Ok(())
                } else {
                    Err("Move-back handler unavailable".to_string())
                }
            }
            .await;
            let _ = tx.send(res);
        });
        glib::MainContext::default().spawn_local(async move {
            if let Ok(Err(err)) = rx.await {
                error!("{}", err);
                show_toast(&overlay, &err, 4);
            }
        });
    }

    fn select_page(rc_self: &Rc<RefCell<Self>>, page: ActivePage) {
        let (stack, stack_name, is_saved_device, old_add_list, add_group) = {
            let mut st = rc_self.borrow_mut();
            let leaving_add =
                st.active_page == ActivePage::AddDevice && page != ActivePage::AddDevice;
            let old_add_list = if leaving_add {
                st.add_device_list.take()
            } else {
                None
            };
            st.active_page = page.clone();
            let saved =
                matches!(&page, ActivePage::Device(mac) if st.devices_list.contains_key(mac));
            let name = match &page {
                ActivePage::None => "empty".to_string(),
                ActivePage::Settings => "settings".to_string(),
                ActivePage::AddDevice => "add-device".to_string(),
                ActivePage::Device(mac) => {
                    if st.connected_devices.contains(mac) {
                        format!("device:{}", mac)
                    } else {
                        "disconnected".to_string()
                    }
                }
            };
            (
                st.content_stack.clone(),
                name,
                saved,
                old_add_list,
                st.add_device_group.clone(),
            )
        };
        if let Some(prev) = old_add_list {
            add_group.remove(&prev);
        }

        if stack.child_by_name(&stack_name).is_some() {
            stack.set_visible_child_name(&stack_name);
        } else {
            debug!(
                "Stack child '{}' not found; falling back to empty/disconnected view",
                stack_name
            );
            if is_saved_device && stack.child_by_name("disconnected").is_some() {
                stack.set_visible_child_name("disconnected");
            } else {
                stack.set_visible_child_name("empty");
            }
        }
        Self::rebuild_rail(rc_self);

        if matches!(page, ActivePage::AddDevice) {
            Self::refresh_paired_devices(rc_self);
        }
    }

    fn rebuild_rail(rc_self: &Rc<RefCell<Self>>) {
        let (devices_box, settings_holder, entries, active) = {
            let st = rc_self.borrow();
            let mut list: Vec<(String, DeviceData, bool)> = st
                .devices_list
                .iter()
                .map(|(mac, data)| {
                    (
                        mac.clone(),
                        data.clone(),
                        st.connected_devices.contains(mac),
                    )
                })
                .collect();
            list.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.name.cmp(&b.1.name)));
            (
                st.rail_devices_box.clone(),
                st.rail_settings_holder.clone(),
                list,
                st.active_page.clone(),
            )
        };

        while let Some(child) = devices_box.first_child() {
            devices_box.remove(&child);
        }
        for (mac, data, connected) in entries {
            let selected = matches!(&active, ActivePage::Device(m) if m == &mac);
            let icon = match data.type_ {
                DeviceType::AirPods => "audio-headphones-symbolic",
                DeviceType::Nothing => "audio-headset-symbolic",
            };
            let btn = rail_button(
                icon,
                &short_device_label(&data.name),
                selected,
                Some(connected),
            );
            let weak_cb = Rc::downgrade(rc_self);
            btn.connect_clicked(move |_| {
                if let Some(rc_cb) = weak_cb.upgrade() {
                    Self::select_page(&rc_cb, ActivePage::Device(mac.clone()));
                }
            });
            devices_box.append(&btn);
        }

        while let Some(child) = settings_holder.first_child() {
            settings_holder.remove(&child);
        }
        let settings_btn = rail_button(
            "preferences-system-symbolic",
            "Settings",
            active == ActivePage::Settings,
            None,
        );
        let weak_cb = Rc::downgrade(rc_self);
        settings_btn.connect_clicked(move |_| {
            if let Some(rc_cb) = weak_cb.upgrade() {
                Self::select_page(&rc_cb, ActivePage::Settings);
            }
        });
        settings_holder.append(&settings_btn);
    }

    fn ensure_device_view(rc_self: &Rc<RefCell<Self>>, mac: &str) {
        let (device_type, data_opt, state_opt, toast_overlay) = {
            let st = rc_self.borrow();
            let data = st.devices_list.get(mac).cloned();
            let dtype = data.as_ref().map(|d| d.type_.clone());
            let dstate = st.device_states.get(mac).cloned();
            (dtype, data, dstate, st.toast_overlay.clone())
        };

        let weak_remove = Rc::downgrade(rc_self);
        let on_remove: RemoveFn = Rc::new(move |m| {
            if let Some(rc_remove) = weak_remove.upgrade() {
                Self::remove_device(&rc_remove, &m);
            }
        });

        match (device_type, state_opt) {
            (Some(DeviceType::AirPods), Some(DeviceState::AirPods(ap_state))) => {
                let already = rc_self.borrow().airpods_views.get(mac).cloned();
                if let Some(view) = already {
                    view.apply_state(&ap_state);
                    if let Some(ref d) = data_opt {
                        view.update_info(d);
                    }
                    return;
                }

                let weak_send = Rc::downgrade(rc_self);
                let on_send: SendCmdFn = Rc::new(move |m, id, payload| {
                    let Some(rc_send) = weak_send.upgrade() else {
                        return;
                    };
                    let (view_opt, next_state, managers, tokio_h, overlay) = {
                        let mut st = rc_send.borrow_mut();
                        let next_state =
                            if let Some(DeviceState::AirPods(s)) = st.device_states.get_mut(&m) {
                                s.apply_control_command(&ControlCommandStatus {
                                    identifier: id,
                                    value: payload.clone(),
                                });
                                Some(s.clone())
                            } else {
                                None
                            };
                        let view_opt = st.airpods_views.get(&m).cloned();
                        (
                            view_opt,
                            next_state,
                            Arc::clone(&st.device_managers),
                            st.tokio_handle.clone(),
                            st.toast_overlay.clone(),
                        )
                    };
                    if let (Some(view), Some(next_state)) = (view_opt, next_state) {
                        view.apply_state(&next_state);
                    }
                    Self::spawn_airpods_cmd(managers, tokio_h, overlay, m, id, payload);
                });

                let weak_deb = Rc::downgrade(rc_self);
                let on_debounced: SendDebouncedFn = Rc::new(move |m, id, payload| {
                    let Some(rc_deb) = weak_deb.upgrade() else {
                        return;
                    };
                    let mut st = rc_deb.borrow_mut();
                    if let Some(DeviceState::AirPods(s)) = st.device_states.get_mut(&m) {
                        s.apply_control_command(&ControlCommandStatus {
                            identifier: id,
                            value: payload.clone(),
                        });
                    }
                    let key = (m.clone(), id);
                    if let Some(old_id) = st.debounce_timers.remove(&key) {
                        old_id.remove();
                    }
                    let weak_fire = Rc::downgrade(&rc_deb);
                    let m_fire = m.clone();
                    let payload_fire = payload.clone();
                    let source_id = glib::timeout_add_local_once(
                        Duration::from_millis(SLIDER_DEBOUNCE_MS),
                        move || {
                            let Some(rc_fire) = weak_fire.upgrade() else {
                                return;
                            };
                            let (managers, tokio_h, overlay) = {
                                let mut st = rc_fire.borrow_mut();
                                st.debounce_timers.remove(&(m_fire.clone(), id));
                                (
                                    Arc::clone(&st.device_managers),
                                    st.tokio_handle.clone(),
                                    st.toast_overlay.clone(),
                                )
                            };
                            Self::spawn_airpods_cmd(
                                managers,
                                tokio_h,
                                overlay,
                                m_fire,
                                id,
                                payload_fire,
                            );
                        },
                    );
                    st.debounce_timers.insert(key, source_id);
                });

                let weak_ren = Rc::downgrade(rc_self);
                let on_rename: RenameFn = Rc::new(move |m, name| {
                    let Some(rc_ren) = weak_ren.upgrade() else {
                        return;
                    };
                    let (view_opt, next_state, devices_snapshot, managers, handle, overlay) = {
                        let mut st = rc_ren.borrow_mut();
                        let next_state =
                            if let Some(DeviceState::AirPods(s)) = st.device_states.get_mut(&m) {
                                s.device_name = name.clone();
                                s.rename_draft = name.clone();
                                Some(s.clone())
                            } else {
                                None
                            };
                        let view_opt = st.airpods_views.get(&m).cloned();
                        let devices_snapshot = if let Some(entry) = st.devices_list.get_mut(&m) {
                            entry.name = name.clone();
                            Some(st.devices_list.clone())
                        } else {
                            None
                        };
                        (
                            view_opt,
                            next_state,
                            devices_snapshot,
                            Arc::clone(&st.device_managers),
                            st.tokio_handle.clone(),
                            st.toast_overlay.clone(),
                        )
                    };
                    if let (Some(view), Some(next_state)) = (view_opt, next_state) {
                        view.apply_state(&next_state);
                    }
                    if let Some(snapshot) = devices_snapshot {
                        save_devices_map(&snapshot);
                    }
                    Self::rebuild_rail(&rc_ren);
                    let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
                    handle.spawn(async move {
                        let res = async {
                            let guard = managers.read().await;
                            let dev = guard
                                .get(&m)
                                .ok_or_else(|| format!("Device {} is not available", m))?;
                            let aacp = dev
                                .aacp()
                                .ok_or_else(|| format!("AACP manager unavailable for {}", m))?;
                            drop(guard);
                            aacp.send_rename_packet(&name)
                                .await
                                .map_err(|e| format!("Failed to rename device: {}", e))
                        }
                        .await;
                        let _ = tx.send(res);
                    });
                    glib::MainContext::default().spawn_local(async move {
                        match rx.await {
                            Ok(Ok(())) => {
                                show_toast(&overlay, "Device renamed", 2);
                            }
                            Ok(Err(err)) => {
                                show_toast(&overlay, &err, 4);
                            }
                            Err(_) => {}
                        }
                    });
                });

                let weak_eq = Rc::downgrade(rc_self);
                let on_custom_eq: SendCustomEqFn = Rc::new(move |m, eq| {
                    let Some(rc_eq) = weak_eq.upgrade() else {
                        return;
                    };
                    let mut st = rc_eq.borrow_mut();
                    if let Some(DeviceState::AirPods(s)) = st.device_states.get_mut(&m) {
                        s.custom_eq = eq;
                    }
                    if let Some(old_id) = st.custom_eq_timers.remove(&m) {
                        old_id.remove();
                    }
                    let weak_fire = Rc::downgrade(&rc_eq);
                    let m_fire = m.clone();
                    let source_id = glib::timeout_add_local_once(
                        Duration::from_millis(SLIDER_DEBOUNCE_MS),
                        move || {
                            let Some(rc_fire) = weak_fire.upgrade() else {
                                return;
                            };
                            let (managers, tokio_h, overlay) = {
                                let mut st = rc_fire.borrow_mut();
                                st.custom_eq_timers.remove(&m_fire);
                                (
                                    Arc::clone(&st.device_managers),
                                    st.tokio_handle.clone(),
                                    st.toast_overlay.clone(),
                                )
                            };
                            Self::spawn_custom_eq(managers, tokio_h, overlay, m_fire, eq);
                        },
                    );
                    st.custom_eq_timers.insert(m, source_id);
                });

                let weak_ha = Rc::downgrade(rc_self);
                let on_headphone_accommodation: SendHeadphoneAccFn = Rc::new(move |m, ha| {
                    let Some(rc_ha) = weak_ha.upgrade() else {
                        return;
                    };
                    let mut st = rc_ha.borrow_mut();
                    if let Some(DeviceState::AirPods(s)) = st.device_states.get_mut(&m) {
                        s.headphone_accommodation = ha;
                    }
                    if let Some(old_id) = st.ha_timers.remove(&m) {
                        old_id.remove();
                    }
                    let weak_fire = Rc::downgrade(&rc_ha);
                    let m_fire = m.clone();
                    let source_id = glib::timeout_add_local_once(
                        Duration::from_millis(SLIDER_DEBOUNCE_MS),
                        move || {
                            let Some(rc_fire) = weak_fire.upgrade() else {
                                return;
                            };
                            let (managers, tokio_h, overlay) = {
                                let mut st = rc_fire.borrow_mut();
                                st.ha_timers.remove(&m_fire);
                                (
                                    Arc::clone(&st.device_managers),
                                    st.tokio_handle.clone(),
                                    st.toast_overlay.clone(),
                                )
                            };
                            Self::spawn_headphone_accommodation(
                                managers, tokio_h, overlay, m_fire, ha,
                            );
                        },
                    );
                    st.ha_timers.insert(m, source_id);
                });

                let weak_mb = Rc::downgrade(rc_self);
                let on_move_back: MoveBackFn = Rc::new(move |m| {
                    let Some(rc_mb) = weak_mb.upgrade() else {
                        return;
                    };
                    let (managers, tokio_h, overlay) = {
                        let st = rc_mb.borrow();
                        (
                            Arc::clone(&st.device_managers),
                            st.tokio_handle.clone(),
                            st.toast_overlay.clone(),
                        )
                    };
                    Self::spawn_move_back(managers, tokio_h, overlay, m);
                });

                let view = Rc::new(AirPodsView::new(
                    mac.to_string(),
                    data_opt.as_ref(),
                    &ap_state,
                    &toast_overlay,
                    AirPodsCallbacks {
                        on_send,
                        on_debounced,
                        on_custom_eq,
                        on_headphone_accommodation,
                        on_move_back,
                        on_rename,
                        on_remove,
                    },
                ));
                let stack = {
                    let mut st = rc_self.borrow_mut();
                    st.airpods_views.insert(mac.to_string(), view.clone());
                    st.content_stack.clone()
                };
                stack.add_named(&view.widget, Some(&format!("device:{}", mac)));
            }
            (Some(DeviceType::Nothing), Some(DeviceState::Nothing(n_state))) => {
                let already = rc_self.borrow().nothing_views.get(mac).cloned();
                if let Some(view) = already {
                    view.apply_state(&n_state);
                    if let Some(ref d) = data_opt {
                        view.update_info(d);
                    }
                    return;
                }

                let weak_anc = Rc::downgrade(rc_self);
                let on_anc: Rc<dyn Fn(String, NothingAncMode)> = Rc::new(move |m, mode| {
                    let Some(rc_anc) = weak_anc.upgrade() else {
                        return;
                    };
                    let (managers, handle, overlay) = {
                        let mut st = rc_anc.borrow_mut();
                        if let Some(DeviceState::Nothing(s)) = st.device_states.get_mut(&m) {
                            s.anc_mode = mode;
                        }
                        (
                            Arc::clone(&st.device_managers),
                            st.tokio_handle.clone(),
                            st.toast_overlay.clone(),
                        )
                    };
                    let (tx, rx) = tokio::sync::oneshot::channel::<Result<(), String>>();
                    handle.spawn(async move {
                        let res = async {
                            let guard = managers.read().await;
                            let dev = guard
                                .get(&m)
                                .ok_or_else(|| format!("Device {} is not available", m))?;
                            let att = dev
                                .att()
                                .ok_or_else(|| format!("ATT manager unavailable for {}", m))?;
                            drop(guard);
                            att.write(
                                ATTHandles::NothingEverything,
                                &[
                                    0x55,
                                    0x60,
                                    0x01,
                                    0x0F,
                                    0xF0,
                                    0x03,
                                    0x00,
                                    0x00,
                                    0x01,
                                    mode.to_byte(),
                                    0x00,
                                    0x00,
                                    0x00,
                                ],
                            )
                            .await
                            .map_err(|e| format!("Failed to set Nothing ANC mode: {}", e))
                        }
                        .await;
                        let _ = tx.send(res);
                    });
                    glib::MainContext::default().spawn_local(async move {
                        if let Ok(Err(err)) = rx.await {
                            show_toast(&overlay, &err, 4);
                        }
                    });
                });

                let view = Rc::new(NothingView::new(
                    mac.to_string(),
                    data_opt.as_ref(),
                    &n_state,
                    &toast_overlay,
                    on_anc,
                    on_remove,
                ));
                let stack = {
                    let mut st = rc_self.borrow_mut();
                    st.nothing_views.insert(mac.to_string(), view.clone());
                    st.content_stack.clone()
                };
                stack.add_named(&view.widget, Some(&format!("device:{}", mac)));
            }
            _ => {}
        }
    }

    fn remove_device(rc_self: &Rc<RefCell<Self>>, mac: &str) {
        let (removed_name, devices_snapshot, stack, ap_view, n_view, next_page, overlay) = {
            let mut st = rc_self.borrow_mut();
            let name = st
                .devices_list
                .remove(mac)
                .map(|d| d.name)
                .unwrap_or_else(|| mac.to_string());
            let devices_snapshot = st.devices_list.clone();
            let (ap_view, n_view, next) = st.teardown_device_views(mac);
            (
                name,
                devices_snapshot,
                st.content_stack.clone(),
                ap_view,
                n_view,
                next,
                st.toast_overlay.clone(),
            )
        };
        save_devices_map(&devices_snapshot);
        if let Some(view) = ap_view {
            stack.remove(&view.widget);
        }
        if let Some(view) = n_view {
            stack.remove(&view.widget);
        }
        show_toast(&overlay, &format!("Removed {}", removed_name), 2);
        if let Some(p) = next_page {
            Self::select_page(rc_self, p);
        } else {
            Self::rebuild_rail(rc_self);
        }
    }

    fn handle_bt_message(
        rc_self: &Rc<RefCell<Self>>,
        app: &adw::Application,
        window: &adw::ApplicationWindow,
        msg: BluetoothUIMessage,
    ) {
        match msg {
            BluetoothUIMessage::Quit => app.quit(),
            BluetoothUIMessage::OpenWindow => window.present(),
            BluetoothUIMessage::DevicesUpdated => {
                let updated = load_devices_map();
                let (ap_updates, n_updates) = {
                    let mut st = rc_self.borrow_mut();
                    let mut ap_updates = Vec::new();
                    let mut n_updates = Vec::new();
                    for (mac, data) in &updated {
                        if let Some(DeviceState::AirPods(s)) = st.device_states.get_mut(mac)
                            && !data.name.is_empty()
                        {
                            s.device_name = data.name.clone();
                            s.rename_draft = data.name.clone();
                        }
                        if let Some(view) = st.airpods_views.get(mac) {
                            ap_updates.push((view.clone(), data.clone()));
                        }
                        if let Some(view) = st.nothing_views.get(mac) {
                            n_updates.push((view.clone(), data.clone()));
                        }
                    }
                    st.devices_list = updated;
                    (ap_updates, n_updates)
                };
                for (view, data) in ap_updates {
                    view.update_info(&data);
                }
                for (view, data) in n_updates {
                    view.update_info(&data);
                }
                Self::rebuild_rail(rc_self);
            }
            BluetoothUIMessage::DeviceConnected(mac) => {
                debug!("Device connected: {}", mac);
                let updated_devices = load_devices_map();
                let (auto_select, async_state_fetch) = {
                    let mut st = rc_self.borrow_mut();
                    if !st.connected_devices.contains(&mac) {
                        st.connected_devices.push(mac.clone());
                    }
                    st.devices_list = updated_devices;
                    let device_type = st.devices_list.get(&mac).map(|d| d.type_.clone());
                    let mut async_state_fetch = None;
                    match device_type {
                        Some(DeviceType::AirPods) => {
                            let name = st
                                .devices_list
                                .get(&mac)
                                .map(|d| d.name.clone())
                                .unwrap_or_else(|| "AirPods".to_string());
                            let ap_state = if let Ok(managers) = st.device_managers.try_read()
                                && let Some(dev) = managers.get(&mac)
                                && let Some(aacp) = dev.aacp()
                                && let Ok(state) = aacp.state.try_lock()
                            {
                                let mut s = AirPodsState::from_control_commands(
                                    name,
                                    state.battery_info.clone(),
                                    &state.control_command_status_list,
                                );
                                s.owns_connection = state.owns;
                                s.custom_eq = state.custom_eq;
                                s.headphone_accommodation = state.headphone_accommodation;
                                s
                            } else {
                                debug!(
                                    "Lock contended while reading initial AirPods state for {}; fetching asynchronously",
                                    mac
                                );
                                async_state_fetch = Some((
                                    Arc::clone(&st.device_managers),
                                    st.tokio_handle.clone(),
                                    name.clone(),
                                ));
                                AirPodsState::from_control_commands(name, vec![], &[])
                            };
                            st.device_states
                                .insert(mac.clone(), DeviceState::AirPods(ap_state));
                        }
                        Some(DeviceType::Nothing) => {
                            st.device_states.insert(
                                mac.clone(),
                                DeviceState::Nothing(NothingState {
                                    anc_mode: NothingAncMode::Off,
                                }),
                            );
                        }
                        None => {}
                    }
                    (st.active_page == ActivePage::None, async_state_fetch)
                };

                Self::ensure_device_view(rc_self, &mac);
                if let Some((managers, tokio_h, fallback_name)) = async_state_fetch {
                    let (tx, rx) = tokio::sync::oneshot::channel::<Option<AirPodsState>>();
                    let mac_fetch = mac.clone();
                    tokio_h.spawn(async move {
                        let fetched = {
                            let guard = managers.read().await;
                            guard.get(&mac_fetch).and_then(|dev| dev.aacp())
                        };
                        let state_opt = if let Some(aacp) = fetched {
                            let state = aacp.state.lock().await;
                            let mut s = AirPodsState::from_control_commands(
                                fallback_name,
                                state.battery_info.clone(),
                                &state.control_command_status_list,
                            );
                            s.owns_connection = state.owns;
                            s.custom_eq = state.custom_eq;
                            s.headphone_accommodation = state.headphone_accommodation;
                            Some(s)
                        } else {
                            None
                        };
                        let _ = tx.send(state_opt);
                    });
                    let weak_self = Rc::downgrade(rc_self);
                    let mac_apply = mac.clone();
                    glib::MainContext::default().spawn_local(async move {
                        let Ok(Some(fetched_state)) = rx.await else {
                            return;
                        };
                        let Some(rc_apply) = weak_self.upgrade() else {
                            return;
                        };
                        let (view_opt, next_state) = {
                            let mut st = rc_apply.borrow_mut();
                            if !st.connected_devices.contains(&mac_apply) {
                                return;
                            }
                            let name = st
                                .devices_list
                                .get(&mac_apply)
                                .map(|d| d.name.clone())
                                .filter(|n| !n.is_empty());
                            let mut updated = fetched_state;
                            if let Some(n) = name {
                                updated.device_name = n.clone();
                                updated.rename_draft = n;
                            }
                            if let Some(slot) = st.device_states.get_mut(&mac_apply) {
                                *slot = DeviceState::AirPods(updated.clone());
                            }
                            (st.airpods_views.get(&mac_apply).cloned(), updated)
                        };
                        if let Some(view) = view_opt {
                            view.apply_state(&next_state);
                        }
                    });
                }
                if auto_select {
                    Self::select_page(rc_self, ActivePage::Device(mac));
                } else {
                    Self::rebuild_rail(rc_self);
                }
            }
            BluetoothUIMessage::DeviceDisconnected(mac) => {
                debug!("Device disconnected: {}", mac);
                let (stack, ap_view, n_view, next_page, no_airpods_left, tray_handle, tokio_h) = {
                    let mut st = rc_self.borrow_mut();
                    st.connected_devices.retain(|d| d != &mac);
                    let (ap_view, n_view, next) = st.teardown_device_views(&mac);
                    if st.connected_devices.is_empty() {
                        st.connected_devices.shrink_to_fit();
                        st.device_states.shrink_to_fit();
                        st.airpods_views.shrink_to_fit();
                        st.nothing_views.shrink_to_fit();
                        st.debounce_timers.shrink_to_fit();
                        st.custom_eq_timers.shrink_to_fit();
                        st.ha_timers.shrink_to_fit();
                    }
                    let has_airpods = st
                        .connected_devices
                        .iter()
                        .any(|m| matches!(st.device_states.get(m), Some(DeviceState::AirPods(_))));
                    (
                        st.content_stack.clone(),
                        ap_view,
                        n_view,
                        next,
                        !has_airpods,
                        st.tray_handle.clone(),
                        st.tokio_handle.clone(),
                    )
                };
                app.withdraw_notification(&format!("takeover-{mac}"));
                if let Some(view) = ap_view {
                    stack.remove(&view.widget);
                }
                if let Some(view) = n_view {
                    stack.remove(&view.widget);
                }
                if no_airpods_left && let Some(handle) = tray_handle {
                    tokio_h.spawn(async move {
                        handle
                            .update(|tray: &mut MyTray| {
                                tray.reset();
                            })
                            .await;
                    });
                }
                if let Some(p) = next_page {
                    Self::select_page(rc_self, p);
                } else {
                    Self::rebuild_rail(rc_self);
                }
            }
            BluetoothUIMessage::AACPUIEvent(mac, event) => {
                let (view_opt, next_state) = {
                    let mut st = rc_self.borrow_mut();
                    let next_state = if let Some(DeviceState::AirPods(ap_state)) =
                        st.device_states.get_mut(&mac)
                    {
                        let changed = match event {
                            AACPEvent::ControlCommand(status) => {
                                ap_state.apply_control_command(&status)
                            }
                            AACPEvent::BatteryInfo(info) => {
                                ap_state.battery = info;
                                true
                            }
                            AACPEvent::CustomEq(eq) => {
                                ap_state.custom_eq = eq;
                                true
                            }
                            AACPEvent::HeadphoneAccommodation(ha) => {
                                ap_state.headphone_accommodation = ha;
                                true
                            }
                            AACPEvent::OwnershipToFalseRequest {
                                reason_reverse_tapped,
                            } => {
                                ap_state.owns_connection = false;
                                ap_state.other_device_took_over = true;
                                ap_state.disconnected_because_reversed = reason_reverse_tapped;
                                true
                            }
                            AACPEvent::ShowNearbyUI => {
                                debug!("AirPods requested ShowNearbyUI");
                                false
                            }
                            _ => false,
                        };
                        changed.then(|| ap_state.clone())
                    } else {
                        None
                    };
                    let view_opt = st.airpods_views.get(&mac).cloned();
                    (view_opt, next_state)
                };
                if let (Some(view), Some(next_state)) = (view_opt, next_state) {
                    view.apply_state(&next_state);
                }
            }
            BluetoothUIMessage::ShowTakeoverNotification {
                mac,
                peer_name,
                reversed,
            } => {
                let (view_opt, next_state) = {
                    let mut st = rc_self.borrow_mut();
                    let next_state = if let Some(DeviceState::AirPods(ap_state)) =
                        st.device_states.get_mut(&mac)
                    {
                        ap_state.other_device_took_over = true;
                        ap_state.disconnected_because_reversed = reversed;
                        ap_state.takeover_peer_name = peer_name.clone();
                        Some(ap_state.clone())
                    } else {
                        None
                    };
                    (st.airpods_views.get(&mac).cloned(), next_state)
                };
                if let (Some(view), Some(next_state)) = (view_opt, next_state) {
                    view.apply_state(&next_state);
                }
                let peer_label = peer_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("another device");
                let body = if reversed {
                    format!("Audio switched back to {peer_label}.")
                } else {
                    format!("Audio moved to {peer_label}.")
                };
                let notification = gio::Notification::new("LibrePods");
                notification.set_body(Some(&body));
                notification.add_button_with_target_value(
                    "Move back",
                    "app.move-back",
                    Some(&mac.to_variant()),
                );
                app.send_notification(Some(&format!("takeover-{mac}")), &notification);
            }
            BluetoothUIMessage::ClearTakeoverNotification(mac) => {
                app.withdraw_notification(&format!("takeover-{mac}"));
            }
        }
    }

    fn refresh_paired_devices(rc_self: &Rc<RefCell<Self>>) {
        let handle = rc_self.borrow().tokio_handle.clone();
        let (tx, rx) = tokio::sync::oneshot::channel::<Vec<(Address, String)>>();
        handle.spawn(async move {
            let list = load_paired_devices().await;
            let _ = tx.send(list);
        });
        let weak_cb = Rc::downgrade(rc_self);
        glib::MainContext::default().spawn_local(async move {
            let Ok(paired) = rx.await else {
                return;
            };
            let Some(rc_cb) = weak_cb.upgrade() else {
                return;
            };
            let (existing, group, old_list) = {
                let mut st = rc_cb.borrow_mut();
                (
                    st.devices_list.clone(),
                    st.add_device_group.clone(),
                    st.add_device_list.take(),
                )
            };
            if let Some(prev) = old_list {
                group.remove(&prev);
            }

            let mut added_any = false;
            let list_box = gtk::ListBox::new();
            list_box.add_css_class("boxed-list");
            list_box.set_selection_mode(gtk::SelectionMode::None);

            for (addr, name) in paired {
                let mac = addr.to_string();
                if existing.contains_key(&mac) {
                    continue;
                }
                added_any = true;
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&name))
                    .subtitle(&mac)
                    .build();
                let add_btn = gtk::Button::with_label("Add");
                add_btn.add_css_class("suggested-action");
                add_btn.set_valign(gtk::Align::Center);
                let weak_add = Rc::downgrade(&rc_cb);
                let mac_add = mac.clone();
                let name_add = name.clone();
                add_btn.connect_clicked(move |_| {
                    let Some(rc_add) = weak_add.upgrade() else {
                        return;
                    };
                    let (devices_snapshot, overlay) = {
                        let mut st = rc_add.borrow_mut();
                        st.devices_list.insert(
                            mac_add.clone(),
                            DeviceData {
                                name: name_add.clone(),
                                type_: DeviceType::Nothing,
                                information: None,
                            },
                        );
                        (st.devices_list.clone(), st.toast_overlay.clone())
                    };
                    save_devices_map(&devices_snapshot);
                    Self::rebuild_rail(&rc_add);
                    show_toast(&overlay, &format!("Added {}", name_add), 2);
                    Self::select_page(&rc_add, ActivePage::Device(mac_add.clone()));
                });
                row.add_suffix(&add_btn);
                list_box.append(&row);
            }

            if !added_any {
                let empty = adw::ActionRow::builder()
                    .title("No new paired devices found")
                    .subtitle("Pair your earbuds in Bluetooth settings first.")
                    .build();
                list_box.append(&empty);
            }

            group.add(&list_box);
            rc_cb.borrow_mut().add_device_list = Some(list_box);
        });
    }
}

pub struct UiBackend {
    pub ui_rx: UnboundedReceiver<BluetoothUIMessage>,
    pub device_managers: Arc<RwLock<HashMap<String, DeviceManagers>>>,
    pub app_settings: AppSettings,
    pub stem_control: Arc<AtomicBool>,
    pub tray_handle: Option<Handle<MyTray>>,
    pub tokio_handle: tokio::runtime::Handle,
}

pub fn start_ui<F>(start_minimized: bool, start_backend: F)
where
    F: FnOnce() -> UiBackend + 'static,
{
    let app = adw::Application::builder()
        .application_id("me.rushabhp.librepods")
        .build();

    let start_backend_slot = Rc::new(RefCell::new(Some(start_backend)));
    let is_primary = Rc::new(Cell::new(false));
    let is_primary_startup = Rc::clone(&is_primary);

    // Only spawn the backend/tray and build the window on the primary instance so
    // secondary launches just forward activation to the running background instance.
    app.connect_startup(move |app| {
        is_primary_startup.set(true);
        let Some(start_fn) = start_backend_slot.borrow_mut().take() else {
            return;
        };
        let UiBackend {
            ui_rx,
            device_managers,
            app_settings,
            stem_control,
            tray_handle,
            tokio_handle,
        } = start_fn();

        let hold_guard = app.hold();
        style::apply_styles();

        let toast_overlay = adw::ToastOverlay::new();
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        root.set_vexpand(true);
        root.set_hexpand(true);

        // ── Left 76px Navigation Rail ───────────────────────────────
        let rail = gtk::Box::new(gtk::Orientation::Vertical, 8);
        rail.add_css_class("nav-rail");
        rail.set_size_request(76, -1);
        rail.set_hexpand(false);
        rail.set_margin_top(0);
        rail.set_margin_bottom(0);

        let rail_inner = gtk::Box::new(gtk::Orientation::Vertical, 8);
        rail_inner.set_margin_top(12);
        rail_inner.set_margin_bottom(12);
        rail_inner.set_margin_start(4);
        rail_inner.set_margin_end(4);
        rail_inner.set_vexpand(true);
        rail_inner.set_hexpand(false);
        rail_inner.set_halign(gtk::Align::Fill);

        let add_fab = gtk::Button::from_icon_name("list-add-symbolic");
        add_fab.add_css_class("nav-rail-fab");
        add_fab.set_halign(gtk::Align::Center);
        add_fab.set_tooltip_text(Some("Add Device"));

        let rail_devices_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        rail_devices_box.set_vexpand(true);
        rail_devices_box.set_halign(gtk::Align::Center);
        let rail_scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&rail_devices_box)
            .build();

        let rail_sep = gtk::Separator::new(gtk::Orientation::Horizontal);
        rail_sep.set_margin_start(8);
        rail_sep.set_margin_end(8);
        let rail_settings_holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        rail_settings_holder.set_halign(gtk::Align::Center);

        rail_inner.append(&add_fab);
        rail_inner.append(&rail_scroll);
        rail_inner.append(&rail_sep);
        rail_inner.append(&rail_settings_holder);
        rail.append(&rail_inner);

        // ── Right Pane: HeaderBar + Content Stack ───────────────────
        let right = gtk::Box::new(gtk::Orientation::Vertical, 0);
        right.set_hexpand(true);
        right.set_vexpand(true);

        let header = adw::HeaderBar::new();
        let title_lbl = gtk::Label::new(Some("LibrePods"));
        title_lbl.add_css_class("title-4");
        header.set_title_widget(Some(&title_lbl));

        let content_stack = gtk::Stack::new();
        content_stack.set_vexpand(true);
        content_stack.set_hexpand(true);
        content_stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        content_stack.set_transition_duration(140);

        let empty_page = adw::StatusPage::builder()
            .icon_name("audio-headphones-symbolic")
            .title("No device selected")
            .description("Connect your AirPods or click + in the rail to add a device.")
            .build();
        content_stack.add_named(&empty_page, Some("empty"));

        let disconnected_remove_btn = gtk::Button::with_label("Remove Device");
        disconnected_remove_btn.add_css_class("destructive-action");
        disconnected_remove_btn.add_css_class("pill");
        disconnected_remove_btn.set_halign(gtk::Align::Center);
        let disconnected_page = adw::StatusPage::builder()
            .icon_name("bluetooth-disabled-symbolic")
            .title("Device Disconnected")
            .description("This device is currently offline.")
            .child(&disconnected_remove_btn)
            .build();
        content_stack.add_named(&disconnected_page, Some("disconnected"));

        // ── Settings Page (AdwPreferencesPage) ──────────────────────
        let settings_page = adw::PreferencesPage::new();
        let appearance_group = adw::PreferencesGroup::builder()
            .title("Tray &amp; Startup")
            .build();

        let tray_row = adw::SwitchRow::builder()
            .title("Show Battery Percentage in Tray")
            .subtitle("Display numeric text in the tray icon instead of a ring gauge.")
            .active(app_settings.tray_text_mode)
            .build();
        let autostart_sync = Rc::new(Cell::new(false));
        let autostart_row = adw::SwitchRow::builder()
            .title("Launch at Login")
            .subtitle("Automatically start LibrePods minimized to the tray when you sign in.")
            .active(is_autostart_enabled())
            .build();
        let stem_row = adw::SwitchRow::builder()
            .title("Stem Press Track Control")
            .subtitle("Double press = next track, triple press = previous track.")
            .active(app_settings.stem_control)
            .build();

        let controls_group = adw::PreferencesGroup::builder()
            .title("Input &amp; Media")
            .build();
        controls_group.add(&stem_row);

        let about_group = adw::PreferencesGroup::builder().title("About").build();
        let (ver_row, _) = info_row("Version", env!("CARGO_PKG_VERSION"), false, &toast_overlay);
        let (plat_row, _) = info_row(
            "Platform",
            "Linux (Rust / GTK4 / libadwaita / BlueZ)",
            false,
            &toast_overlay,
        );
        let (vid_row, _) = info_row(
            "VendorID Spoofing",
            "DeviceID = bluetooth:004C:0000:0000",
            true,
            &toast_overlay,
        );
        about_group.add(&ver_row);
        about_group.add(&plat_row);
        about_group.add(&vid_row);

        appearance_group.add(&tray_row);
        appearance_group.add(&autostart_row);
        settings_page.add(&appearance_group);
        settings_page.add(&controls_group);
        settings_page.add(&about_group);
        content_stack.add_named(&settings_page, Some("settings"));

        // ── Add Device Page ─────────────────────────────────────────
        let add_page = adw::PreferencesPage::new();
        let add_device_group = adw::PreferencesGroup::builder()
            .title("Add Device")
            .description("Select a paired Bluetooth device to manage in LibrePods.")
            .build();
        add_page.add(&add_device_group);
        content_stack.add_named(&add_page, Some("add-device"));

        right.append(&header);
        right.append(&content_stack);

        root.append(&rail);
        root.append(&right);
        toast_overlay.set_child(Some(&root));

        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("LibrePods")
            .default_width(960)
            .default_height(720)
            .width_request(640)
            .height_request(460)
            .hide_on_close(true)
            .content(&toast_overlay)
            .build();

        let ui_state = Rc::new(RefCell::new(UiState {
            settings: app_settings.clone(),
            stem_control: Arc::clone(&stem_control),
            tray_handle: tray_handle.clone(),
            tokio_handle: tokio_handle.clone(),
            device_managers: Arc::clone(&device_managers),
            connected_devices: Vec::new(),
            devices_list: load_devices_map(),
            device_states: HashMap::new(),
            airpods_views: HashMap::new(),
            nothing_views: HashMap::new(),
            active_page: ActivePage::None,
            debounce_timers: HashMap::new(),
            custom_eq_timers: HashMap::new(),
            ha_timers: HashMap::new(),
            toast_overlay: toast_overlay.clone(),
            rail_devices_box,
            rail_settings_holder,
            content_stack,
            add_device_group,
            add_device_list: None,
            _hold: hold_guard,
        }));

        // Wire tray text mode toggle
        let weak_tray = Rc::downgrade(&ui_state);
        tray_row.connect_active_notify(move |r| {
            let Some(rc_tray) = weak_tray.upgrade() else {
                return;
            };
            let enabled = r.is_active();
            let (settings_snapshot, handle_opt, tokio_h) = {
                let mut st = rc_tray.borrow_mut();
                st.settings.tray_text_mode = enabled;
                (
                    st.settings.clone(),
                    st.tray_handle.clone(),
                    st.tokio_handle.clone(),
                )
            };
            settings_snapshot.save();
            if let Some(handle) = handle_opt {
                tokio_h.spawn(async move {
                    handle
                        .update(|tray: &mut MyTray| {
                            tray.text_mode = enabled;
                        })
                        .await;
                });
            }
        });

        // Wire Launch at Login toggle (XDG autostart)
        let overlay_auto = toast_overlay.downgrade();
        let sync_auto = autostart_sync.clone();
        autostart_row.connect_active_notify(move |r| {
            if sync_auto.get() {
                return;
            }
            let enabled = r.is_active();
            if let Err(e) = set_autostart_enabled(enabled) {
                error!("Failed to update autostart setting: {}", e);
                sync_auto.set(true);
                r.set_active(!enabled);
                sync_auto.set(false);
                if let Some(overlay) = overlay_auto.upgrade() {
                    show_toast(
                        &overlay,
                        &format!("Failed to update startup setting: {}", e),
                        4,
                    );
                }
            } else if let Some(overlay) = overlay_auto.upgrade() {
                let msg = if enabled {
                    "LibrePods will launch at login"
                } else {
                    "Removed LibrePods from login startup"
                };
                show_toast(&overlay, msg, 2);
            }
        });

        // Wire stem control toggle
        let weak_stem = Rc::downgrade(&ui_state);
        stem_row.connect_active_notify(move |r| {
            let Some(rc_stem) = weak_stem.upgrade() else {
                return;
            };
            let enabled = r.is_active();
            let bitmask = if enabled { 0x06 } else { 0x00 };
            let (settings_snapshot, targets, managers, tokio_h, overlay) = {
                let mut st = rc_stem.borrow_mut();
                st.settings.stem_control = enabled;
                st.stem_control.store(enabled, Ordering::Relaxed);
                let targets: Vec<String> = st
                    .connected_devices
                    .iter()
                    .filter(|mac| {
                        matches!(st.device_states.get(*mac), Some(DeviceState::AirPods(_)))
                    })
                    .cloned()
                    .collect();
                (
                    st.settings.clone(),
                    targets,
                    Arc::clone(&st.device_managers),
                    st.tokio_handle.clone(),
                    st.toast_overlay.clone(),
                )
            };
            settings_snapshot.save();
            for mac in targets {
                UiState::spawn_airpods_cmd(
                    Arc::clone(&managers),
                    tokio_h.clone(),
                    overlay.clone(),
                    mac,
                    ControlCommandIdentifiers::StemConfig,
                    vec![bitmask],
                );
            }
        });

        // Wire Remove Device button on disconnected page
        let weak_disc_rm = Rc::downgrade(&ui_state);
        disconnected_remove_btn.connect_clicked(move |_| {
            let Some(rc_disc_rm) = weak_disc_rm.upgrade() else {
                return;
            };
            let mac_opt = match &rc_disc_rm.borrow().active_page {
                ActivePage::Device(m) => Some(m.clone()),
                _ => None,
            };
            if let Some(mac) = mac_opt {
                UiState::remove_device(&rc_disc_rm, &mac);
            }
        });

        // Wire + FAB
        let weak_fab = Rc::downgrade(&ui_state);
        add_fab.connect_clicked(move |_| {
            if let Some(rc_fab) = weak_fab.upgrade() {
                UiState::select_page(&rc_fab, ActivePage::AddDevice);
            }
        });

        UiState::rebuild_rail(&ui_state);
        ui_state
            .borrow()
            .content_stack
            .set_visible_child_name("empty");

        // Register app.move-back action for desktop takeover notifications
        let move_back_action =
            gio::SimpleAction::new("move-back", Some(&String::static_variant_type()));
        let weak_mb_action = Rc::downgrade(&ui_state);
        move_back_action.connect_activate(move |_, param| {
            let Some(mac) = param.and_then(|v| v.get::<String>()) else {
                return;
            };
            let Some(rc_mb) = weak_mb_action.upgrade() else {
                return;
            };
            let (managers, tokio_h, overlay) = {
                let st = rc_mb.borrow();
                (
                    Arc::clone(&st.device_managers),
                    st.tokio_handle.clone(),
                    st.toast_overlay.clone(),
                )
            };
            UiState::spawn_move_back(managers, tokio_h, overlay, mac);
        });
        app.add_action(&move_back_action);

        // Drain BluetoothUIMessage channel on GTK main loop without polling
        let mut rx = ui_rx;
        let rc_bt = ui_state.clone();
        let app_cb = app.clone();
        let win_cb = window.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Some(msg) = rx.recv().await {
                UiState::handle_bt_message(&rc_bt, &app_cb, &win_cb, msg);
            }
            log::warn!("UI message channel closed; backend loop may have exited");
        });
    });

    let suppress_initial_present = Rc::new(Cell::new(start_minimized));
    app.connect_activate(move |app| {
        if suppress_initial_present.replace(false) {
            return;
        }
        if let Some(win) = app.windows().into_iter().next() {
            win.present();
        }
    });

    if start_minimized && is_app_id_owned("me.rushabhp.librepods") {
        info!("LibrePods is already running; skipping --start-minimized launch");
        return;
    }

    app.run_with_args::<&str>(&[]);
    if !is_primary.get() {
        info!("LibrePods is already running; activated existing window");
    }
}

fn is_app_id_owned(app_id: &str) -> bool {
    let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return false;
    };
    let Some(reply_type) = glib::VariantTy::new("(b)").ok() else {
        return false;
    };
    let params = glib::Variant::tuple_from_iter([app_id.to_variant()]);
    match conn.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&params),
        Some(reply_type),
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
    ) {
        Ok(reply) => reply.child_value(0).get::<bool>().unwrap_or(false),
        Err(_) => false,
    }
}

async fn load_paired_devices() -> Vec<(Address, String)> {
    let mut devices = Vec::new();
    let Ok(session) = bluer::Session::new().await else {
        error!("Failed to open BlueZ session while listing paired devices");
        return devices;
    };
    let Ok(adapter) = session.default_adapter().await else {
        error!("Failed to get default Bluetooth adapter");
        return devices;
    };
    let Ok(addresses) = adapter.device_addresses().await else {
        error!("Failed to list Bluetooth device addresses");
        return devices;
    };
    for addr in addresses {
        let Ok(device) = adapter.device(addr) else {
            continue;
        };
        if matches!(device.is_paired().await, Ok(true)) {
            let name = device
                .name()
                .await
                .ok()
                .flatten()
                .unwrap_or_else(|| "Unknown".to_string());
            devices.push((addr, name));
        }
    }
    devices.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
    devices
}
