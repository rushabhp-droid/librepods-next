use ab_glyph::ScaleFont;
use ksni::{Icon, ToolTip};
use tokio::sync::mpsc::UnboundedSender;

use crate::messages::BluetoothUIMessage;
use librepods_core::protocol_types::{BatteryStatus, ControlCommandIdentifiers};

#[derive(Debug)]
pub struct MyTray {
    pub conversation_detect_enabled: Option<bool>,
    pub battery_headphone: Option<u8>,
    pub battery_headphone_status: Option<BatteryStatus>,
    pub battery_l: Option<u8>,
    pub battery_l_status: Option<BatteryStatus>,
    pub battery_r: Option<u8>,
    pub battery_r_status: Option<BatteryStatus>,
    pub battery_c: Option<u8>,
    pub battery_c_status: Option<BatteryStatus>,
    pub connected: bool,
    pub supports_listening_mode: bool,
    pub supports_conversation_awareness: bool,
    pub supports_microphone_stream: bool,
    pub listening_mode: Option<u8>,
    pub allow_off_option: Option<u8>,
    pub text_mode: bool,
    pub mic_stream_enabled: bool,
    pub other_device_took_over: bool,
    pub mic_toggle_tx: Option<UnboundedSender<bool>>,
    pub move_back_tx: Option<UnboundedSender<()>>,
    pub command_tx: Option<UnboundedSender<(ControlCommandIdentifiers, Vec<u8>)>>,
    pub ui_tx: Option<UnboundedSender<BluetoothUIMessage>>,
}

impl MyTray {
    pub fn reset(&mut self) {
        self.connected = false;
        self.supports_listening_mode = false;
        self.supports_conversation_awareness = false;
        self.supports_microphone_stream = false;
        self.conversation_detect_enabled = None;
        self.battery_headphone = None;
        self.battery_headphone_status = None;
        self.battery_l = None;
        self.battery_l_status = None;
        self.battery_r = None;
        self.battery_r_status = None;
        self.battery_c = None;
        self.battery_c_status = None;
        self.listening_mode = None;
        self.allow_off_option = None;
        self.mic_stream_enabled = false;
        self.other_device_took_over = false;
        self.mic_toggle_tx = None;
        self.move_back_tx = None;
        self.command_tx = None;
    }
}

const OPTIONS_WITH_OFF: &[(&str, u8)] = &[
    ("Off", 0x01),
    ("Noise Cancellation", 0x02),
    ("Transparency", 0x03),
    ("Adaptive", 0x04),
];
const OPTIONS_NO_OFF: &[(&str, u8)] = &[
    ("Noise Cancellation", 0x02),
    ("Transparency", 0x03),
    ("Adaptive", 0x04),
];

fn battery_display_level(
    headphone: Option<u8>,
    headphone_status: Option<BatteryStatus>,
    left: Option<u8>,
    left_status: Option<BatteryStatus>,
    right: Option<u8>,
    right_status: Option<BatteryStatus>,
) -> Option<u8> {
    if let Some(h) = headphone {
        return (headphone_status != Some(BatteryStatus::Disconnected)).then_some(h);
    }
    let l = left.filter(|_| left_status != Some(BatteryStatus::Disconnected));
    let r = right.filter(|_| right_status != Some(BatteryStatus::Disconnected));
    match (l, r) {
        (Some(lv), Some(rv)) => Some(lv.min(rv)),
        (Some(lv), None) => Some(lv),
        (None, Some(rv)) => Some(rv),
        (None, None) => None,
    }
}

fn fitted_text_scale(raw_width: f32, base_scale: f32, canvas_width: f32, padding: f32) -> f32 {
    let max_width = (canvas_width - padding).max(1.0);
    if raw_width > max_width && raw_width > 0.0 {
        base_scale * (max_width / raw_width)
    } else {
        base_scale
    }
}

impl ksni::Tray for MyTray {
    fn id(&self) -> String {
        "librepods".into()
    }
    fn title(&self) -> String {
        "LibrePods".into()
    }
    fn icon_pixmap(&self) -> Vec<Icon> {
        let text = battery_display_level(
            self.battery_headphone,
            self.battery_headphone_status,
            self.battery_l,
            self.battery_l_status,
            self.battery_r,
            self.battery_r_status,
        )
        .map(|b| b.to_string())
        .unwrap_or_else(|| "?".to_string());
        let is_charging = |s: Option<BatteryStatus>| {
            matches!(
                s,
                Some(BatteryStatus::Charging | BatteryStatus::OptimizedCharging)
            )
        };
        let any_charging = is_charging(self.battery_headphone_status)
            || is_charging(self.battery_l_status)
            || is_charging(self.battery_r_status);
        vec![generate_icon(&text, self.text_mode, any_charging)]
    }
    fn tool_tip(&self) -> ToolTip {
        let format_component =
            |label: &str, level: Option<u8>, status: Option<BatteryStatus>| -> String {
                match status {
                    Some(BatteryStatus::Disconnected) => format!("{}: —", label),
                    _ => {
                        let pct = level
                            .map(|b| format!("{}%", b))
                            .unwrap_or_else(|| "?".to_string());
                        let suffix = if matches!(
                            status,
                            Some(BatteryStatus::Charging | BatteryStatus::OptimizedCharging)
                        ) {
                            "⚡"
                        } else {
                            ""
                        };
                        format!("{}: {}{}", label, pct, suffix)
                    }
                }
            };

        let description = if self.battery_headphone.is_some() {
            format_component("HP", self.battery_headphone, self.battery_headphone_status)
        } else {
            let l = format_component("L", self.battery_l, self.battery_l_status);
            let r = format_component("R", self.battery_r, self.battery_r_status);
            let c = format_component("C", self.battery_c, self.battery_c_status);
            format!("{}  {}  {}", l, r, c)
        };

        ToolTip {
            icon_name: "".to_string(),
            icon_pixmap: vec![],
            title: "LibrePods Battery".to_string(),
            description,
        }
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let mut items: Vec<ksni::MenuItem<Self>> = vec![
            StandardItem {
                label: "Open Window".into(),
                icon_name: "window-new".into(),
                activate: Box::new(|this: &mut Self, _token| {
                    if let Some(tx) = &this.ui_tx
                        && let Err(e) = tx.send(BluetoothUIMessage::OpenWindow)
                    {
                        log::warn!("Tray failed to send OpenWindow: {}", e);
                    }
                }),
                ..Default::default()
            }
            .into(),
        ];

        if self.connected && self.other_device_took_over && self.move_back_tx.is_some() {
            items.push(
                StandardItem {
                    label: "Move back to this PC".into(),
                    icon_name: "audio-headphones".into(),
                    activate: Box::new(|this: &mut Self, _token| {
                        if let Some(tx) = &this.move_back_tx {
                            if let Err(e) = tx.send(()) {
                                log::warn!("Tray failed to send move-back request: {}", e);
                            } else {
                                this.other_device_took_over = false;
                            }
                        }
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }

        if self.connected && self.supports_listening_mode {
            let allow_off = self.allow_off_option == Some(0x01);
            let options = if allow_off {
                OPTIONS_WITH_OFF
            } else {
                OPTIONS_NO_OFF
            };
            let selected = self
                .listening_mode
                .and_then(|mode| options.iter().position(|&(_, val)| val == mode))
                .unwrap_or(usize::MAX);
            items.push(
                RadioGroup {
                    selected,
                    select: Box::new(move |this: &mut Self, current, _token| {
                        if let Some(tx) = &this.command_tx {
                            let Some(&(_, value)) = options.get(current) else {
                                log::warn!(
                                    "Tray received out-of-range listening mode index {}",
                                    current
                                );
                                return;
                            };
                            match tx.send((ControlCommandIdentifiers::ListeningMode, vec![value])) {
                                Ok(()) => {
                                    this.listening_mode = Some(value);
                                }
                                Err(e) => {
                                    log::warn!("Tray failed to send ListeningMode command: {}", e);
                                }
                            }
                        }
                    }),
                    options: options
                        .iter()
                        .map(|&(label, _)| RadioItem {
                            label: label.into(),
                            ..Default::default()
                        })
                        .collect(),
                }
                .into(),
            );
        }

        if self.connected && self.supports_conversation_awareness {
            items.push(MenuItem::Separator);
            items.push(
                CheckmarkItem {
                    label: "Conversation Awareness".into(),
                    checked: self.conversation_detect_enabled.unwrap_or(false),
                    enabled: self.conversation_detect_enabled.is_some(),
                    activate: Box::new(|this: &mut Self, _token| {
                        if let Some(tx) = &this.command_tx
                            && let Some(is_enabled) = this.conversation_detect_enabled
                        {
                            let new_state = !is_enabled;
                            let value = if new_state { 0x01 } else { 0x02 };
                            match tx.send((
                                ControlCommandIdentifiers::ConversationDetectConfig,
                                vec![value],
                            )) {
                                Ok(()) => {
                                    this.conversation_detect_enabled = Some(new_state);
                                }
                                Err(e) => {
                                    log::warn!(
                                        "Tray failed to send ConversationDetectConfig: {}",
                                        e
                                    );
                                }
                            }
                        }
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }

        if self.connected && self.supports_microphone_stream && self.mic_toggle_tx.is_some() {
            items.push(MenuItem::Separator);
            items.push(
                CheckmarkItem {
                    label: "High-Quality Mic (AAC-ELD)".into(),
                    checked: self.mic_stream_enabled,
                    enabled: true,
                    activate: Box::new(|this: &mut Self, _token| {
                        if let Some(tx) = &this.mic_toggle_tx {
                            let new_state = !this.mic_stream_enabled;
                            match tx.send(new_state) {
                                Ok(()) => {
                                    this.mic_stream_enabled = new_state;
                                }
                                Err(e) => {
                                    log::warn!("Tray failed to send mic stream toggle: {}", e);
                                }
                            }
                        }
                    }),
                    ..Default::default()
                }
                .into(),
            );
        }

        items.push(MenuItem::Separator);
        items.push(
            StandardItem {
                label: "Quit".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|this: &mut Self, _token| {
                    if let Some(tx) = &this.ui_tx {
                        if let Err(e) = tx.send(BluetoothUIMessage::Quit) {
                            log::warn!("Tray failed to send Quit: {}", e);
                        }
                    } else {
                        log::warn!("Tray quit requested but UI channel is unavailable");
                    }
                }),
                ..Default::default()
            }
            .into(),
        );
        items
    }
}

fn measure_text_width(font: &impl ab_glyph::Font, scale: ab_glyph::PxScale, text: &str) -> f32 {
    let scaled = font.as_scaled(scale);
    text.chars()
        .map(|c| scaled.h_advance(font.glyph_id(c)))
        .sum()
}

fn generate_icon(text: &str, text_mode: bool, charging: bool) -> Icon {
    use ab_glyph::{FontRef, PxScale};
    use image::{ImageBuffer, Rgba};
    use imageproc::drawing::draw_text_mut;
    use std::sync::{Mutex, OnceLock};

    static FONT: OnceLock<Option<FontRef<'static>>> = OnceLock::new();
    type CachedIcon = (String, bool, bool, Icon);
    static ICON_CACHE: OnceLock<Mutex<Option<CachedIcon>>> = OnceLock::new();

    let cache = ICON_CACHE.get_or_init(|| Mutex::new(None));
    {
        let guard = cache.lock().unwrap_or_else(|e| {
            log::warn!("Tray icon cache mutex poisoned; recovering");
            e.into_inner()
        });
        if let Some((cached_text, cached_mode, cached_charging, cached_icon)) = guard.as_ref()
            && cached_text == text
            && *cached_mode == text_mode
            && *cached_charging == charging
        {
            return cached_icon.clone();
        }
    }

    let width = 64;
    let height = 64;

    let mut img = ImageBuffer::from_fn(width, height, |_, _| Rgba([0u8, 0u8, 0u8, 0u8]));

    let font_opt = FONT.get_or_init(|| {
        let font_data = include_bytes!("../../../assets/font/DejaVuSans.ttf");
        match FontRef::try_from_slice(font_data) {
            Ok(f) => Some(f),
            Err(e) => {
                log::error!("Failed to parse embedded DejaVuSans.ttf: {}", e);
                None
            }
        }
    });
    let Some(font) = font_opt.as_ref() else {
        return Icon {
            width: width as i32,
            height: height as i32,
            data: vec![0u8; (width * height * 4) as usize],
        };
    };
    if !text_mode {
        let percentage = text.parse::<f32>().unwrap_or(0.0) / 100.0;

        let center_x = width as f32 / 2.0;
        let center_y = height as f32 / 2.0;
        let inner_radius = 22.0_f32;
        let outer_radius = 28.0_f32;
        let inner_sq = inner_radius * inner_radius;
        let outer_sq = outer_radius * outer_radius;
        let two_pi = 2.0 * std::f32::consts::PI;
        let half_pi = std::f32::consts::PI / 2.0;
        let cutoff = percentage * two_pi;

        for y in 0..height {
            let dy = y as f32 - center_y;
            let dy_sq = dy * dy;
            for x in 0..width {
                let dx = x as f32 - center_x;
                let dist_sq = dx * dx + dy_sq;
                if dist_sq > inner_sq && dist_sq <= outer_sq {
                    let angle_from_top = (dy.atan2(dx) + half_pi).rem_euclid(two_pi);
                    let color = if angle_from_top <= cutoff {
                        if percentage <= 0.2 && !charging {
                            Rgba([224u8, 27u8, 36u8, 255u8]) // Adwaita Red #e01b24
                        } else {
                            Rgba([53u8, 132u8, 228u8, 255u8]) // Adwaita Blue #3584e4
                        }
                    } else {
                        Rgba([154u8, 153u8, 150u8, 180u8]) // Neutral track
                    };
                    img.put_pixel(x, y, color);
                }
            }
        }
        if charging {
            let symbol = "⚡";
            let scale = PxScale::from(40.0);
            let color = Rgba([53u8, 132u8, 228u8, 255u8]); // Adwaita Blue #3584e4
            let symbol_width = measure_text_width(font, scale, symbol);
            let x = ((width as f32 - symbol_width) / 2.0).max(0.0).round() as i32;
            let y = ((height as f32 - scale.y) / 2.0).max(0.0).round() as i32;
            draw_text_mut(&mut img, color, x, y, scale, font, symbol);
        }
    } else {
        const BASE_TEXT_SCALE: f32 = 46.0;
        const HORIZONTAL_PADDING: f32 = 10.0;
        let base_scale = PxScale::from(BASE_TEXT_SCALE);
        let raw_width = measure_text_width(font, base_scale, text);
        let scale = PxScale::from(fitted_text_scale(
            raw_width,
            BASE_TEXT_SCALE,
            width as f32,
            HORIZONTAL_PADDING,
        ));
        let outline_color = Rgba([0u8, 0u8, 0u8, 190u8]);
        let color = if charging {
            Rgba([53u8, 132u8, 228u8, 255u8]) // Adwaita Blue #3584e4
        } else {
            Rgba([255u8, 255u8, 255u8, 255u8])
        };

        let text_width = measure_text_width(font, scale, text);
        let x = ((width as f32 - text_width) / 2.0).max(0.0).round() as i32;
        let y = ((height as f32 - scale.y) / 2.0).max(0.0).round() as i32;

        // Draw a compact rounded dark outline so text stays readable on both light and dark panels.
        for dy in -2i32..=2 {
            for dx in -2i32..=2 {
                if (dx != 0 || dy != 0) && dx * dx + dy * dy <= 4 {
                    draw_text_mut(&mut img, outline_color, x + dx, y + dy, scale, font, text);
                }
            }
        }
        draw_text_mut(&mut img, color, x, y, scale, font, text);
    }

    let mut data = img.into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        px.rotate_right(1);
    }

    let icon = Icon {
        width: width as i32,
        height: height as i32,
        data,
    };
    let mut guard = cache.lock().unwrap_or_else(|e| {
        log::warn!("Tray icon cache mutex poisoned; recovering");
        e.into_inner()
    });
    *guard = Some((text.to_string(), text_mode, charging, icon.clone()));
    icon
}

#[cfg(test)]
mod tests {
    use super::*;
    use ab_glyph::{FontRef, PxScale};

    #[test]
    fn battery_display_level_picks_lowest_connected_component() {
        assert_eq!(
            battery_display_level(
                Some(80),
                Some(BatteryStatus::NotCharging),
                Some(10),
                Some(BatteryStatus::NotCharging),
                Some(20),
                Some(BatteryStatus::NotCharging),
            ),
            Some(80)
        );
        assert_eq!(
            battery_display_level(
                Some(80),
                Some(BatteryStatus::Disconnected),
                Some(10),
                Some(BatteryStatus::NotCharging),
                Some(20),
                Some(BatteryStatus::NotCharging),
            ),
            None
        );
        assert_eq!(
            battery_display_level(
                None,
                None,
                Some(75),
                Some(BatteryStatus::NotCharging),
                Some(42),
                Some(BatteryStatus::NotCharging),
            ),
            Some(42)
        );
        assert_eq!(
            battery_display_level(
                None,
                None,
                Some(15),
                Some(BatteryStatus::Disconnected),
                Some(60),
                Some(BatteryStatus::Charging),
            ),
            Some(60)
        );
        assert_eq!(
            battery_display_level(
                None,
                None,
                Some(15),
                Some(BatteryStatus::Disconnected),
                Some(60),
                Some(BatteryStatus::Disconnected),
            ),
            None
        );
    }

    #[test]
    fn fitted_text_scale_shrinks_100_to_fit_64px_canvas() {
        assert_eq!(fitted_text_scale(30.0, 46.0, 64.0, 6.0), 46.0);
        let scaled = fitted_text_scale(87.8, 46.0, 64.0, 6.0);
        assert!(scaled < 46.0);

        let font_data = include_bytes!("../../../assets/font/DejaVuSans.ttf");
        let font = FontRef::try_from_slice(font_data).expect("embedded font parses");
        let raw_100 = measure_text_width(&font, PxScale::from(46.0), "100");
        assert!(raw_100 > 64.0);

        let fit_scale = fitted_text_scale(raw_100, 46.0, 64.0, 10.0);
        let fitted_100 = measure_text_width(&font, PxScale::from(fit_scale), "100");
        assert!(fitted_100 <= 54.5, "fitted width was {}", fitted_100);
    }
}
