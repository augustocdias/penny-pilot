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
        {
          pkgs,
          rust,
          desktopInputs,
        }:
        let
          rustPlatform = pkgs.makeRustPlatform {
            cargo = rust;
            rustc = rust;
          };

          # One workspace crate as its own package, so a host builds only what it runs.
          crate =
            {
              pname,
              package,
              mainProgram,
              description,
              desktop ? false,
            }:
            rustPlatform.buildRustPackage {
              inherit pname;
              version = "0.1.0";
              src = self;
              cargoLock.lockFile = ./Cargo.lock;
              cargoBuildFlags = [
                "-p"
                package
              ];
              cargoTestFlags = [
                "-p"
                package
              ];
              # The shell's window test finds nav items through gpui's debug selectors, which a
              # release-profile build does not record.
              checkType = if desktop then "debug" else "release";
              nativeBuildInputs = [
                pkgs.cmake
                pkgs.pkg-config
              ];
              # The cargo hook links system libraries through pkg-config.
              buildInputs = [ pkgs.sqlite ] ++ pkgs.lib.optionals desktop desktopInputs;
              # The webhook and model HTTP clients refuse to build without a CA store, and the
              # build sandbox has none.
              nativeCheckInputs = [ pkgs.cacert ];
              # nixpkgs' cargo hook sets AWS_LC_SYS_USE_SYSTEM=1 and expects a system AWS-LC;
              # this project builds the bundled one, so override the hook after it runs.
              preBuild = ''
                export AWS_LC_SYS_USE_SYSTEM=0
              '';
              meta = { inherit description mainProgram; };
            };
        in
        rec {
          server = crate {
            pname = "penny-pilot-server";
            package = "penny-pilot-server";
            mainProgram = "penny-pilot";
            description = "Penny Pilot's server: HTTP API, MCP endpoint and CLI";
          };
          app = crate {
            pname = "penny-pilot-desktop";
            package = "penny-pilot-app";
            mainProgram = "penny-pilot-desktop";
            description = "Penny Pilot's desktop client";
            desktop = true;
          };
          penny-pilot = pkgs.symlinkJoin {
            name = "penny-pilot-0.1.0";
            paths = [
              server
              app
            ];
            meta = server.meta // {
              description = "Self-hosted personal budget app: server and desktop client";
            };
          };
          default = penny-pilot;
        }
      );

      devShells = forAllSystems (
        {
          pkgs,
          rust,
          desktopInputs,
        }:
        {
          default = pkgs.mkShell {
            packages = [
              rust
              pkgs.pkg-config
              pkgs.sqlite
            ]
            ++ desktopInputs;
          };
        }
      );

      # `services.penny-pilot` runs the server; `programs.penny-pilot` installs the desktop
      # client. Each has its own `enable`, so a host takes only the half it uses.
      nixosModules.default =
        {
          config,
          lib,
          pkgs,
          ...
        }:
        let
          cfg = config.services.penny-pilot;
          app = config.programs.penny-pilot;
          packages = self.packages.${pkgs.stdenv.hostPlatform.system};
          toml = pkgs.formats.toml { };
          # What every server command shares: the config file, the state and the secrets.
          common = {
            environment = {
              PENNY_PILOT_CONFIG = "/etc/penny-pilot/config.toml";
              PENNY_PILOT_BASE_PATH = cfg.dataDir;
              # glibc keeps one heap per busy thread and never returns it; two cap the
              # memory a burst of requests leaves behind.
              MALLOC_ARENA_MAX = "2";
            };
            serviceConfig = {
              User = cfg.user;
              Group = cfg.user;
              WorkingDirectory = cfg.dataDir;
              StateDirectory = "penny-pilot";
              LoadCredential = lib.mapAttrsToList (name: path: "${name}:${path}") cfg.credentials;
              MemoryMax = lib.mkIf (cfg.memoryMax != null) cfg.memoryMax;
            };
          };
          command =
            args: extra:
            lib.recursiveUpdate common (
              lib.recursiveUpdate { serviceConfig.ExecStart = "${lib.getExe cfg.package} ${args}"; } extra
            );
        in
        {
          options.services.penny-pilot = {
            enable = lib.mkEnableOption "the Penny Pilot server, queue worker and scheduler";

            package = lib.mkOption {
              type = lib.types.package;
              default = packages.server;
              defaultText = lib.literalExpression "penny-pilot.packages.\${system}.server";
              description = "The Penny Pilot server package.";
            };

            settings = lib.mkOption {
              type = toml.type;
              default = { };
              description = ''
                App/behavior configuration, written to `config.toml` (ADR-0010). The file is
                read-only, so onboarding's provider and backup steps answer 409: set them here.
              '';
            };

            credentials = lib.mkOption {
              type = lib.types.attrsOf lib.types.path;
              default = { };
              example = lib.literalExpression ''
                { anthropic_api_key = config.sops.secrets.anthropic_api_key.path; }
              '';
              description = ''
                Secrets by Penny Pilot name (`openai_api_key`, `anthropic_api_key`), each a
                file outside the store. systemd hands them to the server through
                `LoadCredential=`, and the server reads them instead of the OS keychain
                (ADR-0010).
              '';
            };

            memoryMax = lib.mkOption {
              type = lib.types.nullOr lib.types.str;
              default = null;
              example = "512M";
              description = ''
                systemd `MemoryMax=` for the server, the queue worker and the scheduler, each
                on its own; `null` leaves them unlimited.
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

          options.programs.penny-pilot = {
            enable = lib.mkEnableOption "the Penny Pilot desktop client";

            package = lib.mkOption {
              type = lib.types.package;
              default = packages.app;
              defaultText = lib.literalExpression "penny-pilot.packages.\${system}.app";
              description = "The Penny Pilot desktop client package.";
            };
          };

          config = lib.mkMerge [
            (lib.mkIf app.enable {
              environment.systemPackages = [ app.package ];
            })

            (lib.mkIf cfg.enable {
              users.groups.${cfg.user} = { };

              users.users.${cfg.user} = {
                isSystemUser = true;
                group = cfg.user;
                home = cfg.dataDir;
              };

              environment.systemPackages = [ cfg.package ];

              environment.etc."penny-pilot/config.toml".source =
                toml.generate "penny-pilot-config.toml" cfg.settings;

              systemd.services.penny-pilot = command "serve" {
                description = "Penny Pilot server";
                wantedBy = [ "multi-user.target" ];
                after = [ "network.target" ];
                serviceConfig.Restart = "on-failure";
              };

              systemd.services.penny-pilot-schedule = command "schedule:run" {
                description = "Penny Pilot scheduler";
                serviceConfig.Type = "oneshot";
              };

              # Only `serve` migrates, so the worker exits until it has; the delay keeps those
              # exits under systemd's start limit.
              systemd.services.penny-pilot-queue =
                command "queue:work --concurrency ${toString (cfg.settings.queue.concurrency or 1)}"
                  {
                    description = "Penny Pilot queue worker";
                    wantedBy = [ "multi-user.target" ];
                    after = [
                      "network.target"
                      "penny-pilot.service"
                    ];
                    serviceConfig = {
                      Restart = "always";
                      RestartSec = 10;
                    };
                  };

              # `schedule:run` runs the tasks due in this minute, so the timer ticks every
              # minute rather than once a day.
              systemd.timers.penny-pilot-schedule = {
                wantedBy = [ "timers.target" ];
                timerConfig.OnCalendar = "*:0/1";
              };
            })
          ];
        };

      formatter = forAllSystems ({ pkgs, ... }: pkgs.nixfmt-rfc-style);
    };
}
