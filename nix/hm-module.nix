{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.programs.librepods;
  jsonFormat = pkgs.formats.json { };
  execCmd = lib.concatStringsSep " " (
    [ (lib.getExe cfg.package) ] ++ map lib.escapeShellArg cfg.extraArgs
  );
  autostartExecCmd = lib.concatStringsSep " " (
    [
      (lib.getExe cfg.package)
      "--start-minimized"
    ]
    ++ map lib.escapeShellArg cfg.extraArgs
  );
  settingsType = lib.types.submodule {
    freeformType = jsonFormat.type;
    options = {
      theme = lib.mkOption {
        type = lib.types.enum [
          "Dark"
          "Light"
        ];
        default = "Dark";
        description = "UI color scheme (`Dark` or `Light`) using default GTK4/libadwaita styling.";
      };

      tray_text_mode = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = "Show battery percentage text instead of ring gauges in the system tray icon.";
      };

      stem_control = lib.mkOption {
        type = lib.types.bool;
        default = false;
        description = "Enable stem double/triple-press track controls via MPRIS.";
      };
    };
  };
  devicePrefType = lib.types.submodule {
    freeformType = jsonFormat.type;
    options = {
      autoConnect = lib.mkOption {
        type = lib.types.bool;
        default = true;
        description = "Whether to automatically connect to this device when detected via BLE.";
      };
    };
  };
in
{
  options.programs.librepods = {
    enable = lib.mkEnableOption "LibrePods";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "inputs.librepods.packages.\${pkgs.stdenv.hostPlatform.system}.default";
      description = "The LibrePods package to install.";
    };

    settings = lib.mkOption {
      type = lib.types.nullOr settingsType;
      default = null;
      description = ''
        Declarative contents of `$XDG_CONFIG_HOME/librepods/app_settings.json`.
        When left `null`, Home Manager does not manage the file so changes made
        in the LibrePods GUI remain writable.
      '';
      example = lib.literalExpression ''
        {
          theme = "Dark";
          tray_text_mode = true;
          stem_control = true;
        }
      '';
    };

    preferences = lib.mkOption {
      type = lib.types.attrsOf devicePrefType;
      default = { };
      description = ''
        Per-device preferences keyed by Bluetooth MAC address, written to
        `$XDG_CONFIG_HOME/librepods/preferences.json`.
        When left empty, Home Manager does not manage the file.
      '';
      example = lib.literalExpression ''
        {
          "AA:BB:CC:DD:EE:FF".autoConnect = true;
        }
      '';
    };

    autostart = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Create `$XDG_CONFIG_HOME/autostart/me.rushabhp.librepods.desktop` to
        launch LibrePods minimized to the system tray on login.
      '';
    };

    extraArgs = lib.mkOption {
      type = lib.types.listOf lib.types.str;
      default = [ ];
      description = "Extra CLI arguments passed when launching LibrePods via autostart or systemd.";
      example = [ "--debug" ];
    };

    systemd.enable = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = "Enable a systemd user service to run LibrePods.";
    };
  };

  config = lib.mkIf cfg.enable {
    home.packages = [ cfg.package ];

    xdg.configFile."librepods/app_settings.json" = lib.mkIf (cfg.settings != null) {
      source = jsonFormat.generate "librepods-app-settings.json" cfg.settings;
    };

    xdg.configFile."librepods/preferences.json" = lib.mkIf (cfg.preferences != { }) {
      source = jsonFormat.generate "librepods-preferences.json" cfg.preferences;
    };

    xdg.configFile."autostart/me.rushabhp.librepods.desktop" = lib.mkIf cfg.autostart {
      text = ''
        [Desktop Entry]
        Type=Application
        Name=LibrePods
        Comment=Control your AirPods on Linux
        Exec=${autostartExecCmd}
        Icon=me.rushabhp.librepods
        Terminal=false
        Categories=Utility;
        X-GNOME-Autostart-enabled=true
      '';
    };

    systemd.user.services.librepods = lib.mkIf cfg.systemd.enable {
      Unit = {
        Description = "LibrePods AirPods manager";
        After = [ "graphical-session.target" ];
        PartOf = [ "graphical-session.target" ];
      };
      Service = {
        ExecStart = execCmd;
        Restart = "on-failure";
        RestartSec = 5;
      };
      Install = {
        WantedBy = [ "graphical-session.target" ];
      };
    };

    assertions = [
      {
        assertion = !(cfg.autostart && cfg.systemd.enable);
        message = "programs.librepods: enable either `autostart` or `systemd.enable`, not both.";
      }
    ];
  };
}
