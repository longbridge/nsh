{
  description = "Native Shell (nsh) CLI";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
      ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});

      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
      cliCargoToml = builtins.fromTOML (builtins.readFile ./crates/nsh-cli/Cargo.toml);

      mkNsh =
        pkgs:
        pkgs.callPackage (
          {
            git,
            lib,
            oniguruma,
            pkg-config,
            rustPlatform,
            versionCheckHook,
            zstd,
          }:
          let
            gitRev = self.rev or null;
          in
          rustPlatform.buildRustPackage {
            pname = "nsh";
            version = cargoToml.workspace.package.version;

            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.difference ./. (
                lib.fileset.unions (
                  map lib.fileset.maybeMissing [
                    ./website
                    ./docs
                    ./skills
                    ./.github
                    ./flake.nix
                    ./flake.lock
                  ]
                )
              );
            };

            cargoLock.lockFile = ./Cargo.lock;

            nativeBuildInputs = [
              pkg-config
              rustPlatform.bindgenHook
            ];

            buildInputs = [
              oniguruma
              zstd
            ];

            nativeCheckInputs = [
              git
            ];

            env = {
              RUSTONIG_SYSTEM_LIBONIG = true;
              ZSTD_SYS_USE_PKG_CONFIG = true;
            };

            cargoBuildFlags = [
              "--package"
              "nsh-cli"
            ];

            cargoTestFlags = [
              "--package"
              "nsh-cli"
            ];

            checkFlags = [
              # Requires network access to download the native TypeScript compiler from npm.
              "--skip=check::check_keeps_t_permissive_without_locales"
              "--skip=check::check_typechecks_translations_from_locales"
            ];

            # Sandbox tests invoke `cargo` and `git` against temporary fixtures.
            preCheck = ''
              export HOME="$TMPDIR"
            '';

            nativeInstallCheckInputs = [
              versionCheckHook
            ];

            doInstallCheck = true;

            # Stamp the source revision in sandboxed builds where `.git` is absent.
            postPatch = lib.optionalString (gitRev != null) ''
              printf '{"git":{"sha1":"%s"}}\n' ${lib.escapeShellArg gitRev} > crates/nsh-cli/.cargo_vcs_info.json
            '';

            meta = {
              description = cliCargoToml.package.description;
              homepage = cargoToml.workspace.package.homepage;
              license = lib.licenses.asl20;
              mainProgram = "nsh";
              platforms = lib.platforms.unix;
            };
          }
        ) { };
    in
    {
      packages = forAllSystems (pkgs: rec {
        nsh = mkNsh pkgs;
        default = nsh;
      });

      apps = forAllSystems (pkgs: rec {
        nsh = {
          type = "app";
          program = nixpkgs.lib.getExe self.packages.${pkgs.stdenv.hostPlatform.system}.nsh;
          meta = self.packages.${pkgs.stdenv.hostPlatform.system}.nsh.meta;
        };
        default = nsh;
      });

      overlays.default = final: _prev: {
        nsh = mkNsh final;
      };
    };
}
