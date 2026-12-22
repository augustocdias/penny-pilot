{
  description = "Penny Pilot, a self-hosted personal budget app";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # gpui tracks the latest stable Rust, and nixpkgs' rustc trails it by a release.
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
    }:
    let
      systems = [
        "aarch64-darwin"
        "x86_64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          let
            pkgs = import nixpkgs {
              inherit system;
              overlays = [ (import rust-overlay) ];
            };
          in
          f {
            inherit pkgs;
            rust = pkgs.rust-bin.stable.latest.default;
            # gpui draws through Wayland, X11, EGL and fonts on Linux (its crate docs).
            desktopInputs = pkgs.lib.optionals pkgs.stdenv.hostPlatform.isLinux [
              pkgs.fontconfig
              pkgs.freetype
              pkgs.libglvnd
              pkgs.libxkbcommon
              pkgs.vulkan-loader
              pkgs.wayland
              pkgs.wayland-protocols
            ];
          }
        );
    in
    {
      packages = forAllSystems (
        { pkgs, rust, desktopInputs }:
        let
          rustPlatform = pkgs.makeRustPlatform {
            cargo = rust;
            rustc = rust;
          };
        in
        rec {
          penny-pilot = rustPlatform.buildRustPackage {
            pname = "penny-pilot";
            version = "0.1.0";
            src = self;
            cargoLock.lockFile = ./Cargo.lock;
            # The shell's window test finds nav items through gpui's debug selectors, which a
            # release-profile build does not record.
            checkType = "debug";
            nativeBuildInputs = [
              pkgs.cmake
              pkgs.pkg-config
            ];
            # The cargo hook links system libraries through pkg-config.
            buildInputs = [ pkgs.sqlite ] ++ desktopInputs;
            # The webhook and model HTTP clients refuse to build without a CA store, and the
            # build sandbox has none.
            nativeCheckInputs = [ pkgs.cacert ];
            # nixpkgs' cargo hook sets AWS_LC_SYS_USE_SYSTEM=1 and expects a system AWS-LC;
            # this project builds the bundled one, so override the hook after it runs.
            preBuild = ''
              export AWS_LC_SYS_USE_SYSTEM=0
            '';
            meta = {
              description = "Self-hosted personal budget app";
              mainProgram = "penny-pilot";
            };
          };
          default = penny-pilot;
        }
      );

      devShells = forAllSystems (
        { pkgs, rust, desktopInputs }: {
          default = pkgs.mkShell {
            packages = [
              rust
              pkgs.pkg-config
              pkgs.sqlite
            ] ++ desktopInputs;
          };
        }
      );

      nixosModules.default =
        { config, lib, pkgs, ... }:
        let
          cfg = config.services.penny-pilot;
          toml = pkgs.formats.toml { };
          environment = {
            PENNY_PILOT_CONFIG = "/etc/penny-pilot/config.toml";
            PENNY_PILOT_BASE_PATH = cfg.dataDir;
          };
        in
        {
          options.services.penny-pilot = {
            enable = lib.mkEnableOption "Penny Pilot";

            package = lib.mkOption {
              type = lib.types.package;
              default = self.packages.${pkgs.stdenv.hostPlatform.system}.default;
              description = "The Penny Pilot server package.";
            };

            settings = lib.mkOption {
              type = toml.type;
              default = { };
              description = ''
                App/behavior configuration, written to `config.toml` (ADR-0010).
                Provider API keys and OAuth client secrets belong in the OS keychain,
                never in this file.
              '';
            };

            user = lib.mkOption {
              type = lib.types.str;
              default = "penny-pilot";
              description = "The user the server runs as.";
            };

            dataDir = lib.mkOption {
              type = lib.types.str;
              default = "/var/lib/penny-pilot";
              description = "Holds the SQLite file, logs and backups.";
            };
          };

          config = lib.mkIf cfg.enable {
            users.groups.${cfg.user} = { };

            users.users.${cfg.user} = {
              isSystemUser = true;
              group = cfg.user;
              home = cfg.dataDir;
            };

            environment.etc."penny-pilot/config.toml".source =
              toml.generate "penny-pilot-config.toml" cfg.settings;

            systemd.services.penny-pilot = {
              description = "Penny Pilot server";
              wantedBy = [ "multi-user.target" ];
              after = [ "network.target" ];
              inherit environment;
              serviceConfig = {
                ExecStart = "${cfg.package}/bin/penny-pilot serve";
                User = cfg.user;
                Group = cfg.user;
                WorkingDirectory = cfg.dataDir;
                StateDirectory = "penny-pilot";
                Restart = "on-failure";
              };
            };

            systemd.services.penny-pilot-schedule = {
              description = "Penny Pilot scheduler";
              inherit environment;
              serviceConfig = {
                Type = "oneshot";
                ExecStart = "${cfg.package}/bin/penny-pilot schedule:run";
                User = cfg.user;
                Group = cfg.user;
                WorkingDirectory = cfg.dataDir;
                StateDirectory = "penny-pilot";
              };
            };

            systemd.services.penny-pilot-queue = {
              description = "Penny Pilot queue worker";
              wantedBy = [ "multi-user.target" ];
              after = [ "network.target" ];
              inherit environment;
              serviceConfig = {
                ExecStart = "${cfg.package}/bin/penny-pilot queue:work --concurrency ${
                  toString (cfg.settings.queue.concurrency or 1)
                }";
                User = cfg.user;
                Group = cfg.user;
                WorkingDirectory = cfg.dataDir;
                StateDirectory = "penny-pilot";
                Restart = "always";
              };
            };

            # `schedule:run` runs the tasks due in this minute, so the timer ticks every
            # minute rather than once a day.
            systemd.timers.penny-pilot-schedule = {
              wantedBy = [ "timers.target" ];
              timerConfig.OnCalendar = "*:0/1";
            };
          };
        };

      formatter = forAllSystems ({ pkgs, ... }: pkgs.nixfmt-rfc-style);
    };
}
