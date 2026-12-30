use gtk::gdk::Display;
use gtk4 as gtk;
use libadwaita as adw;
use librepods_core::settings::MyTheme;
use std::cell::RefCell;

const APP_CSS: &str = r#"
.nav-rail {
    background-color: @sidebar_bg_color;
    border-right: 1px solid @borders;
}

.nav-rail-fab {
    background-color: @accent_bg_color;
    color: @accent_fg_color;
    border-radius: 14px;
    min-width: 44px;
    min-height: 44px;
    padding: 0;
    border: none;
}

.nav-rail-fab:hover {
    background-color: shade(@accent_bg_color, 1.08);
}

.nav-rail-item {
    background: transparent;
    border: none;
    box-shadow: none;
    padding: 3px 0;
    border-radius: 10px;
}

.nav-rail-item .rail-pill {
    border-radius: 99px;
    min-width: 48px;
    min-height: 28px;
    color: alpha(@window_fg_color, 0.72);
    background: transparent;
}

.nav-rail-item:hover .rail-pill {
    background-color: alpha(@window_fg_color, 0.08);
}

.nav-rail-item.active .rail-pill {
    background-color: alpha(@accent_bg_color, 0.22);
    color: @accent_color;
}

.nav-rail-item .rail-label {
    font-size: 11px;
    color: alpha(@window_fg_color, 0.72);
    font-weight: 500;
}

.nav-rail-item.active .rail-label {
    color: @window_fg_color;
    font-weight: 600;
}

.status-dot {
    min-width: 7px;
    min-height: 7px;
    border-radius: 99px;
    background-color: alpha(@window_fg_color, 0.35);
}

.status-dot.connected {
    background-color: @accent_bg_color;
}

.hero-card {
    background-color: @card_bg_color;
    color: @card_fg_color;
    border: 1px solid @borders;
    border-radius: 18px;
    padding: 20px;
}

.battery-tile {
    background-color: alpha(@window_fg_color, 0.05);
    border: 1px solid @borders;
    border-radius: 12px;
    padding: 10px 14px;
    color: @window_fg_color;
}

.battery-bar trough {
    background-color: alpha(@window_fg_color, 0.14);
    min-height: 4px;
    border-radius: 99px;
}

.battery-bar progress {
    background-color: @accent_bg_color;
    min-height: 4px;
    border-radius: 99px;
}

.battery-bar.warning progress {
    background-color: @warning_color;
}

.battery-bar.low progress {
    background-color: @error_color;
}

.status-pill {
    background-color: alpha(@accent_bg_color, 0.18);
    color: @accent_color;
    border-radius: 99px;
    padding: 3px 10px;
    font-size: 12px;
    font-weight: 600;
}

.status-pill.offline {
    background-color: alpha(@window_fg_color, 0.10);
    color: alpha(@window_fg_color, 0.65);
}

.linked-pill {
    background-color: alpha(@window_fg_color, 0.06);
    border: 1px solid @borders;
    border-radius: 99px;
    padding: 3px;
}

.linked-pill button {
    background: transparent;
    border: none;
    box-shadow: none;
    border-radius: 99px;
    color: alpha(@window_fg_color, 0.72);
    font-size: 12px;
    font-weight: 600;
    padding: 6px 14px;
    min-height: 28px;
}

.linked-pill button:hover {
    background-color: alpha(@window_fg_color, 0.08);
    color: @window_fg_color;
}

.linked-pill button:checked {
    background-color: @accent_bg_color;
    color: @accent_fg_color;
}

.chip-toggle {
    background: transparent;
    border: 1px solid @borders;
    border-radius: 8px;
    color: alpha(@window_fg_color, 0.72);
    font-size: 12px;
    font-weight: 600;
    padding: 5px 12px;
    min-height: 28px;
}

.chip-toggle:hover {
    background-color: alpha(@window_fg_color, 0.08);
    color: @window_fg_color;
}

.chip-toggle:checked {
    background-color: alpha(@accent_bg_color, 0.18);
    border-color: @accent_bg_color;
    color: @accent_color;
}

.percent-badge {
    color: @accent_color;
    font-weight: 700;
    font-size: 13px;
}

.dim-caption {
    color: alpha(@window_fg_color, 0.62);
    font-size: 11px;
}

.mono-value {
    font-family: monospace;
    color: alpha(@window_fg_color, 0.65);
    font-size: 12px;
}
"#;

thread_local! {
    static ACTIVE_PROVIDER: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
}

pub fn apply_theme(theme: MyTheme) {
    let style_manager = adw::StyleManager::default();
    if theme.is_dark() {
        style_manager.set_color_scheme(adw::ColorScheme::ForceDark);
    } else {
        style_manager.set_color_scheme(adw::ColorScheme::ForceLight);
    }

    let Some(display) = Display::default() else {
        return;
    };

    ACTIVE_PROVIDER.with(|slot| {
        if slot.borrow().is_some() {
            return;
        }
        let provider = gtk::CssProvider::new();
        provider.load_from_string(APP_CSS);
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        *slot.borrow_mut() = Some(provider);
    });
}
