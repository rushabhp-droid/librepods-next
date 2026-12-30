use std::io;
use std::path::{Path, PathBuf};

const DESKTOP_FILENAME: &str = "me.rushabhp.librepods.desktop";

pub fn get_autostart_path() -> PathBuf {
    crate::settings::xdg_config_home()
        .join("autostart")
        .join(DESKTOP_FILENAME)
}

pub fn resolve_exec_path() -> io::Result<PathBuf> {
    if let Ok(appimage) = std::env::var("APPIMAGE")
        && !appimage.is_empty()
    {
        return Ok(PathBuf::from(appimage));
    }
    std::env::current_exe()
}

fn escape_desktop_exec_arg(arg: &str) -> io::Result<String> {
    if arg.chars().any(|c| matches!(c, '\n' | '\r' | '\0')) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "exec path must not contain newlines or NUL bytes",
        ));
    }

    // Per freedesktop Desktop Entry Specification (Exec key):
    // - '%' field-code markers must be doubled to '%%'.
    // - If the argument contains any reserved character, wrap it in double quotes
    //   and escape '"', '`', '$', and '\' with a backslash.
    let needs_quoting = arg.chars().any(|c| {
        matches!(
            c,
            ' ' | '\t'
                | '"'
                | '\''
                | '\\'
                | '>'
                | '<'
                | '~'
                | '|'
                | '&'
                | ';'
                | '$'
                | '*'
                | '?'
                | '#'
                | '('
                | ')'
                | '`'
                | '='
        )
    });

    let mut out = String::with_capacity(arg.len() + if needs_quoting { 2 } else { 0 });
    if needs_quoting {
        out.push('"');
    }
    for ch in arg.chars() {
        match ch {
            '%' => out.push_str("%%"),
            '"' | '`' | '$' | '\\' if needs_quoting => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    if needs_quoting {
        out.push('"');
    }
    Ok(out)
}

pub fn build_autostart_desktop_entry(exec_path: &Path) -> io::Result<String> {
    let exec_str = exec_path.to_str().ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "exec path must be valid UTF-8")
    })?;
    let quoted_exec = escape_desktop_exec_arg(exec_str)?;
    Ok(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=LibrePods\n\
         Comment=Control your AirPods on Linux\n\
         Exec={quoted_exec} --start-minimized\n\
         Icon=me.rushabhp.librepods\n\
         Terminal=false\n\
         Categories=Utility;\n\
         X-GNOME-Autostart-enabled=true\n"
    ))
}

pub fn is_autostart_enabled() -> bool {
    is_autostart_enabled_at(&get_autostart_path())
}

pub fn is_autostart_enabled_at(path: &Path) -> bool {
    path.exists()
}

pub fn set_autostart_enabled(enabled: bool) -> io::Result<()> {
    let exec_path = resolve_exec_path()?;
    set_autostart_enabled_at(&get_autostart_path(), &exec_path, enabled)
}

pub fn set_autostart_enabled_at(path: &Path, exec_path: &Path, enabled: bool) -> io::Result<()> {
    if enabled {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = build_autostart_desktop_entry(exec_path)?;
        std::fs::write(path, content)
    } else {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autostart_desktop_entry_format() {
        let entry = build_autostart_desktop_entry(Path::new("/usr/bin/librepods")).unwrap();
        assert!(entry.contains("Type=Application\n"));
        assert!(entry.contains("Exec=/usr/bin/librepods --start-minimized\n"));
        assert!(entry.contains("X-GNOME-Autostart-enabled=true\n"));

        let spaced = build_autostart_desktop_entry(Path::new("/opt/My Apps/librepods")).unwrap();
        assert!(spaced.contains("Exec=\"/opt/My Apps/librepods\" --start-minimized\n"));
    }

    #[test]
    fn autostart_desktop_entry_escapes_reserved_chars_and_rejects_control_chars() {
        let special = build_autostart_desktop_entry(Path::new(
            r#"/opt/My $Apps/100% "fast" `bin`\librepods"#,
        ))
        .unwrap();
        assert!(special.contains(
            r#"Exec="/opt/My \$Apps/100%% \"fast\" \`bin\`\\librepods" --start-minimized"#
        ));

        let percent_only = build_autostart_desktop_entry(Path::new("/opt/100%/librepods")).unwrap();
        assert!(percent_only.contains("Exec=/opt/100%%/librepods --start-minimized\n"));

        assert!(build_autostart_desktop_entry(Path::new("/opt/bad\nexec")).is_err());
        assert!(build_autostart_desktop_entry(Path::new("/opt/bad\rexec")).is_err());
        assert!(build_autostart_desktop_entry(Path::new("/opt/bad\0exec")).is_err());
    }

    #[test]
    fn autostart_toggle_round_trip() {
        let dir = std::env::temp_dir().join(format!("librepods_autostart_{}", std::process::id()));
        let path = dir.join("autostart").join(DESKTOP_FILENAME);
        let exec = Path::new("/usr/local/bin/librepods");

        assert!(!is_autostart_enabled_at(&path));
        set_autostart_enabled_at(&path, exec, true).unwrap();
        assert!(is_autostart_enabled_at(&path));
        let written = std::fs::read_to_string(&path).unwrap();
        assert!(written.contains("Exec=/usr/local/bin/librepods --start-minimized"));

        set_autostart_enabled_at(&path, exec, false).unwrap();
        assert!(!is_autostart_enabled_at(&path));
        // Idempotent disable
        set_autostart_enabled_at(&path, exec, false).unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }
}
