{ self }:
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.librepods;
in
{
  options.services.librepods = {
    enable = lib.mkEnableOption "LibrePods Bluetooth support and package installation";

    package = lib.mkOption {
      type = lib.types.package;
      default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
      defaultText = lib.literalExpression "inputs.librepods.packages.\${pkgs.stdenv.hostPlatform.system}.default";
      description = "The LibrePods package to install.";
    };

    installPackage = lib.mkOption {
      type = lib.types.bool;
      default = true;
      description = "Whether to add LibrePods to `environment.systemPackages`.";
    };

    spoofAppleVendorId = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Configure BlueZ to advertise Apple's vendor ID
        (`DeviceID = bluetooth:004C:0000:0000`). Required on hardware to unlock
        Apple-only features such as Hearing Aid, Transparency Customization, and
        Loud Sound Reduction. You may need to re-pair your AirPods after enabling.
      '';
    };

    enableBluetoothExperimental = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Enable BlueZ experimental features (`Experimental = true`). Required for
        the BLE advertisement monitor (`org.bluez.AdvertisementMonitorManager1`).
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    hardware.bluetooth.enable = lib.mkDefault true;

    hardware.bluetooth.settings = lib.mkMerge [
      (lib.mkIf cfg.spoofAppleVendorId {
        General.DeviceID = "bluetooth:004C:0000:0000";
      })
      (lib.mkIf cfg.enableBluetoothExperimental {
        General.Experimental = true;
      })
    ];

    environment.systemPackages = lib.mkIf cfg.installPackage [ cfg.package ];
  };
}
