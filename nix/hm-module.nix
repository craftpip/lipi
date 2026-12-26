# Home-manager module for Lipi speech-to-text
#
# Provides a systemd user service for autostart.
# Usage: imports = [ lipi.homeManagerModules.default ];
#        services.lipi.enable = true;
{
  config,
  lib,
  pkgs,
  ...
}:
let
  cfg = config.services.lipi;
in
{
  options.services.lipi = {
    enable = lib.mkEnableOption "Lipi speech-to-text user service";

    package = lib.mkOption {
      type = lib.types.package;
      defaultText = lib.literalExpression "lipi.packages.\${system}.lipi";
      description = "The Lipi package to use.";
    };
  };

  config = lib.mkIf cfg.enable {
    systemd.user.services.lipi = {
      Unit = {
        Description = "Lipi speech-to-text";
        After = [ "graphical-session.target" ];
        PartOf = [ "graphical-session.target" ];
      };
      Service = {
        ExecStart = "${cfg.package}/bin/lipi";
        Restart = "on-failure";
        RestartSec = 5;
      };
      Install.WantedBy = [ "graphical-session.target" ];
    };
  };
}
