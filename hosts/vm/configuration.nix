{ pkgs, ... }:

{
  imports = [
    ./hardware-configuration.nix
    ./modules/vm-guest.nix
    ./modules/desktop.nix
  ];

  boot.loader.systemd-boot.enable = true;
  boot.loader.efi.canTouchEfiVariables = true;

  networking.hostName = "nixos";
  networking.networkmanager.enable = true;

  time.timeZone = "America/Phoenix";
  i18n.defaultLocale = "en_US.UTF-8";

  nix.settings.experimental-features = [
    "nix-command"
    "flakes"
  ];
  nixpkgs.config.allowUnfree = true;

  users.users.steeb = {
    isNormalUser = true;
    description = "steeb";
    extraGroups = [
      "networkmanager"
      "wheel"
    ];
  };

  programs.firefox.enable = true;
  environment.systemPackages = with pkgs; [
    git
    vim
    # For putting things on the clipboard when testing.
    wl-clipboard
  ];

  # Records the release this machine was installed with. Do not bump on upgrade.
  system.stateVersion = "26.11";
}
