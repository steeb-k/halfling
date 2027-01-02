# The halfling shell, its lock and login screens, its dropdown terminal, its
# settings application and halflingctl.
{
  lib,
  rustPlatform,
  pkg-config,
  wrapGAppsHook4,
  gtk4,
  gtk4-layer-shell,
  libadwaita,
  linux-pam,
  vte-gtk4,
  gsettings-desktop-schemas,
  niri,
  greetd,
  runtimeShell,
  curl,
  wf-recorder,
  ffmpeg_8,
  gnome,
  librsvg,
  webp-pixbuf-loader,
  xkeyboard_config,
  hwdata,
}:
let
  root = ../.;

  # The screen recorder. The patch lets it leave the pointer out, record a still
  # screen and stop at once; see the notes in it. The shell looks for `--no-cursor`
  # in `--help` to know it.
  recorder = wf-recorder.overrideAttrs (old: {
    patches = (old.patches or [ ]) ++ [ ./wf-recorder.patch ];
  });

  # What gdk-pixbuf reads besides its own formats: the logo is SVG, and
  # many wallpapers are WebP.
  pixbufLoaders = gnome._gdkPixbufCacheBuilder_DO_NOT_USE {
    extraLoaders = [
      librsvg
      webp-pixbuf-loader
    ];
  };
in
rustPlatform.buildRustPackage {
  pname = "halfling";
  version = "0.1.0";

  src = lib.fileset.toSource {
    inherit root;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../crates
      ../data
    ];
  };
  cargoLock.lockFile = ../Cargo.lock;

  nativeBuildInputs = [
    pkg-config
    wrapGAppsHook4
  ];
  buildInputs = [
    gtk4
    gtk4-layer-shell
    libadwaita
    linux-pam
    vte-gtk4
    # org.gnome.desktop.interface, for the desktop-wide color scheme.
    gsettings-desktop-schemas
  ];

  # For the tests, and for the wrappers below.
  env.GDK_PIXBUF_MODULE_FILE = pixbufLoaders;
  env.HALFLING_NEEDS_WEBP = "1";
  # The names of keyboard layouts and their options, for the settings
  # application.
  env.HALFLING_XKB_RULES = "${xkeyboard_config}/share/X11/xkb/rules/evdev.lst";
  # The names of graphics chips, for About.
  env.HALFLING_PCI_IDS = "${hwdata}/share/hwdata/pci.ids";

  # The tests check the generated config with the real niri.
  nativeCheckInputs = [ niri ];

  # The shell, the lock and login screens, the terminal and the settings
  # application are the GTK programs. halflingctl stays an unwrapped binary so that it starts instantly from a keybind.
  dontWrapGApps = true;
  postFixup = ''
    # The recorder, and ffmpeg and ffprobe to finish and check what it writes.
    wrapGApp $out/bin/halfling --prefix PATH : ${
      lib.makeBinPath [
        recorder
        ffmpeg_8
        curl
      ]
    }
    # curl asks for the weather, and for the cities to choose from.
    wrapGApp $out/bin/halfling-settings --prefix PATH : ${lib.makeBinPath [ curl ]}
    wrapGApp $out/bin/halfling-lock
    wrapGApp $out/bin/halfling-greeter
    wrapGApp $out/bin/halfling-terminal
  '';

  postInstall = ''
    install -Dm644 data/halfling.service $out/lib/systemd/user/halfling.service
    substituteInPlace $out/lib/systemd/user/halfling.service \
      --replace-fail @bindir@ $out/bin

    install -Dm644 data/halfling-lockd.service $out/lib/systemd/user/halfling-lockd.service
    substituteInPlace $out/lib/systemd/user/halfling-lockd.service \
      --replace-fail @bindir@ $out/bin

    install -Dm644 data/halfling-terminal.service \
      $out/lib/systemd/user/halfling-terminal.service
    substituteInPlace $out/lib/systemd/user/halfling-terminal.service \
      --replace-fail @bindir@ $out/bin

    # The prompt for fish, and what starts fish in kitty.
    install -Dm644 data/fish/halfling.fish $out/share/fish/vendor_conf.d/halfling.fish
    substituteInPlace $out/share/fish/vendor_conf.d/halfling.fish \
      --replace-fail @datadir@ $out/share
    install -Dm644 data/starship.toml $out/share/halfling/starship.toml
    install -Dm644 data/kitty.conf $out/share/halfling/kitty.conf

    install -Dm755 data/halfling-session $out/bin/halfling-session
    substituteInPlace $out/bin/halfling-session --replace-fail @bindir@ $out/bin
    install -Dm644 data/halfling.desktop $out/share/wayland-sessions/halfling.desktop
    substituteInPlace $out/share/wayland-sessions/halfling.desktop \
      --replace-fail @bindir@ $out/bin

    # What greetd runs, with greetd's own prompt to fall back on.
    install -Dm755 data/halfling-greeter-session $out/bin/halfling-greeter-session
    substituteInPlace $out/bin/halfling-greeter-session \
      --replace-fail '/usr/bin/env bash' ${runtimeShell} \
      --replace-fail @bindir@ $out/bin \
      --replace-fail @datadir@ $out/share \
      --replace-fail @niri@ niri \
      --replace-fail @agreety@ ${greetd}/bin/agreety
    install -Dm644 crates/halfling-greeter/src/greeter.kdl $out/share/halfling/greeter.kdl

    # Restarts a hung greetd when the login screen asks.
    install -Dm755 data/halfling-greeter-recover $out/libexec/halfling-greeter-recover
    substituteInPlace $out/libexec/halfling-greeter-recover \
      --replace-fail '/usr/bin/env bash' ${runtimeShell}
    for unit in service path; do
      install -Dm644 data/halfling-greeter-recover.$unit \
        $out/lib/systemd/system/halfling-greeter-recover.$unit
    done
    substituteInPlace $out/lib/systemd/system/halfling-greeter-recover.service \
      --replace-fail @libexecdir@ $out/libexec

    # The backend for the Inhibit portal, which the shell serves itself; this
    # is how xdg-desktop-portal finds it.
    install -Dm644 data/halfling.portal $out/share/xdg-desktop-portal/portals/halfling.portal

    # The application icon, and the logo files.
    mkdir -p $out/share/icons
    cp -r data/icons/hicolor $out/share/icons/
    install -Dm644 -t $out/share/halfling/logo data/logo/*.svg

    # Draws the boot splash theme at build time (`plymouth/theme.nix`); not a
    # program for anybody's PATH.
    mkdir -p $out/libexec
    mv $out/bin/halfling-plymouth-theme $out/libexec/

    # What the settings application runs as root through pkexec to change the
    # login screen, and the polkit action that names it by this path.
    mv $out/bin/halfling-login-helper $out/libexec/
    install -Dm644 data/polkit/org.halfling.settings.login.policy \
      $out/share/polkit-1/actions/org.halfling.settings.login.policy
    substituteInPlace $out/share/polkit-1/actions/org.halfling.settings.login.policy \
      --replace-fail @libexecdir@ $out/libexec

    # The same for the login shell: fish for whoever runs it.
    mv $out/bin/halfling-shell-helper $out/libexec/
    install -Dm644 data/polkit/org.halfling.settings.shell.policy \
      $out/share/polkit-1/actions/org.halfling.settings.shell.policy
    substituteInPlace $out/share/polkit-1/actions/org.halfling.settings.shell.policy \
      --replace-fail @libexecdir@ $out/libexec

    # What launchers list as "Settings".
    install -Dm644 data/dev.halfling.Settings.desktop \
      $out/share/applications/dev.halfling.Settings.desktop
    substituteInPlace $out/share/applications/dev.halfling.Settings.desktop \
      --replace-fail @bindir@ $out/bin
  '';

  # What `services.displayManager.sessionPackages` asks for.
  passthru.providedSessions = [ "halfling" ];

  meta = {
    mainProgram = "halfling";
    license = lib.licenses.gpl3Plus;
  };
}
