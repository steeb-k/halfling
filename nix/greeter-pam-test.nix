# The `greetd` PAM stack the module generates, for every combination of
# modules. It fails the evaluation, so nothing here is ever run.
{
  lib,
  pkgs,
  nixosSystem,
  halflingModule,
}:
let
  # Stands for Gaze's NixOS module, which is not an input: the same options,
  # and a rule added the same way.
  gazeStub = {
    options.security.pam.services = lib.mkOption {
      type = lib.types.attrsOf (
        lib.types.submodule (
          { config, ... }:
          {
            options.gaze = {
              enable = lib.mkOption {
                type = lib.types.bool;
                default = false;
              };
              control = lib.mkOption {
                type = lib.types.str;
                default = "sufficient";
              };
            };
            config.rules.auth.gaze = lib.mkIf config.gaze.enable {
              order = -10;
              control = config.gaze.control;
              modulePath = "/stub/pam_gaze.so";
            };
          }
        )
      );
    };
  };

  evaluate =
    {
      biometrics,
      fprintd,
      gaze,
      shells,
    }:
    (nixosSystem {
      system = pkgs.stdenv.hostPlatform.system;
      modules = [
        halflingModule
        {
          boot.isContainer = true;
          system.stateVersion = "26.11";
          programs.halfling = {
            enable = true;
            greeter = {
              enable = true;
              inherit biometrics;
              requireListedShell = shells;
            };
          };
          # An unusual shell, one given as a path, and two that turn people away.
          users.users = {
            unusual = {
              isNormalUser = true;
              shell = pkgs.nushell;
              ignoreShellProgramCheck = true;
            };
            bypath = {
              isNormalUser = true;
              shell = "/opt/shells/oddsh";
            };
            turned-away = {
              isNormalUser = true;
              shell = pkgs.shadow;
            };
            also-turned-away = {
              isNormalUser = true;
              shell = "/run/current-system/sw/bin/false";
            };
          };
          services.fprintd.enable = fprintd;
          services.gnome.gnome-keyring.enable = true;
          # Things somebody may have added to `login`.
          security.pam.services.login = {
            googleAuthenticator.enable = true;
            rules.auth.site = {
              order = 1;
              control = "required";
              modulePath = "/stub/pam_site.so";
              args = [ "strict" ];
            };
          };
        }
      ]
      ++ lib.optionals (gaze != null) [
        gazeStub
        { security.pam.services.halfling-greeter-face.gaze.enable = gaze; }
      ];
    }).config;

  # The auth lines, as words.
  auth =
    config: service:
    lib.filter (line: lib.hasPrefix "auth " line) (
      lib.splitString "\n" config.security.pam.services.${service}.text
    );
  mentions = part: lib.filter (lib.hasInfix part);

  check =
    case:
    let
      config = evaluate case;
      greetd = auth config "greetd";
      face = case.biometrics && case.gaze == true;
      finger = case.biometrics && case.fprintd;
      listed = lib.splitString "\n" config.environment.etc.shells.text;
      expected =
        lib.optional case.shells "pam_shells.so"
        ++ lib.optional face "halfling-greeter-auth face"
        ++ lib.optional finger "halfling-greeter-auth fingerprint"
        ++ [ "substack halfling-greeter-password" ];
      require = what: ok: lib.assertMsg ok "${builtins.toJSON case}: ${what}:\n${toString greetd}";
    in
    assert require "the lines and their order" (
      lib.length greetd == lib.length expected
      && lib.all lib.id (lib.zipListsWith lib.hasInfix expected greetd)
    );
    # No line jumps, so none can jump past the password.
    assert require "a jump" (
      lib.all (line: builtins.match ".*=[0-9].*" line == null) (
        greetd ++ auth config "halfling-greeter-password"
      )
    );
    assert require "a factor's control" (
      lib.all (lib.hasInfix "[success=done default=ignore]") (mentions "pam_exec.so" greetd)
    );
    assert require "a biometric module that would block" (
      lib.all
        (
          service:
          mentions "pam_fprintd" (auth config service) == [ ]
          && mentions "pam_gaze" (auth config service) == [ ]
        )
        [
          "greetd"
          "halfling-greeter-password"
        ]
    );
    assert require "the password and keyring lines" (
      mentions "pam_unix.so" (auth config "halfling-greeter-password") != [ ]
      && mentions "pam_gnome_keyring.so" (auth config "halfling-greeter-password") != [ ]
    );
    # Nothing that `login` asks for is left out, and nothing is added.
    assert require "the rest of login's rules" (
      auth config "halfling-greeter-password"
      == lib.filter (line: !lib.hasInfix "pam_fprintd" line) (auth config "login")
      && mentions "pam_google_authenticator" (auth config "halfling-greeter-password") != [ ]
      && mentions "pam_site.so strict" (auth config "halfling-greeter-password") != [ ]
    );
    assert require "the listed shells: ${toString listed}" (
      lib.all (shell: lib.elem shell listed) [
        "/run/current-system/sw/bin/nu"
        "/opt/shells/oddsh"
        "/run/current-system/sw/bin/bash"
      ]
      && lib.all (shell: !lib.hasSuffix "/nologin" shell && !lib.hasSuffix "/false" shell) listed
    );
    # Nothing turns a failed `pam_shells` into a success, and only it is asked.
    assert require "the shell rule" (
      lib.all (lib.hasPrefix "auth required ") (mentions "pam_shells.so" greetd)
      && mentions "sufficient" greetd == [ ]
    );
    assert require "the fingerprint service" (
      (
        mentions "pam_fprintd.so max-tries=3 timeout=30" (auth config "halfling-greeter-fingerprint") != [ ]
      ) == case.fprintd
    );
    assert require "the face service" (
      (mentions "pam_gaze.so local" (auth config "halfling-greeter-face") != [ ]) == (case.gaze == true)
    );
    # A message is only good to read where its assertion failed.
    assert require "failed assertions" (
      lib.all (
        a: a.assertion || !(lib.hasInfix "halfling" a.message || lib.hasInfix "Gaze" a.message)
      ) config.assertions
    );
    true;

  cases = lib.cartesianProduct {
    biometrics = [
      true
      false
    ];
    fprintd = [
      true
      false
    ];
    # null: Gaze's module is not imported.
    gaze = [
      null
      false
      true
    ];
    shells = [
      true
      false
    ];
  };
in
assert lib.all check cases;
pkgs.runCommand "halfling-greeter-pam" { } ''
  echo "${toString (lib.length cases)} combinations" > $out
''
