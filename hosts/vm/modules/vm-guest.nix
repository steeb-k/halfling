# libvirt / SPICE guest integration, carried over from the original install.
{ pkgs, ... }:

{
  # SPICE guest integration
  services.spice-vdagentd.enable = true;

  # Per-session SPICE agent. Needed for clipboard sharing.
  systemd.user.services.spice-vdagent = {
    description = "SPICE session agent";
    wantedBy = [ "graphical-session.target" ];
    partOf = [ "graphical-session.target" ];
    after = [ "graphical-session.target" ];
    serviceConfig = {
      ExecStart = "${pkgs.spice-vdagent}/bin/spice-vdagent -x";
      Restart = "on-failure";
      RestartSec = 2;
    };
  };

  # QEMU guest agent
  services.qemuGuest.enable = true;

  # Host-to-guest folder sharing
  services.spice-webdavd.enable = true;

  # Lets Nautilus browse the shared folder. GNOME used to pull this in.
  services.gvfs.enable = true;
}
