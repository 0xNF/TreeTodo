{
  description = "TreeTodo - a tree-structured todo app (Tauri desktop UI + headless CLI)";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  # nixpkgs has one Rust version, often older than the pinned one. This has them all.
  inputs.rust-overlay = {
    url = "github:oxalica/rust-overlay";
    inputs.nixpkgs.follows = "nixpkgs";
  };

  outputs =
    {
      self,
      nixpkgs,
      rust-overlay,
    }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system: f (nixpkgs.legacyPackages.${system}.extend rust-overlay.overlays.default)
        );

      # The same compiler as outside Nix.
      toolchain = pkgs: pkgs.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;

      # Native libraries Tauri links against on Linux (GTK3 + WebKitGTK 4.1).
      tauriLibs =
        pkgs: with pkgs; [
          webkitgtk_4_1
          gtk3
          libsoup_3
          glib
          glib-networking
          openssl
          # nixpkgs' Rust hooks set LIBSQLITE3_SYS_USE_PKG_CONFIG, so rusqlite
          # links the nixpkgs sqlite instead of compiling its bundled copy.
          sqlite
        ];
    in
    {
      packages = forAllSystems (
        pkgs:
        let
          inherit (pkgs) lib;
          cargoToml = lib.importTOML ./Cargo.toml;
          rustPlatform = pkgs.makeRustPlatform {
            cargo = toolchain pkgs;
            rustc = toolchain pkgs;
          };
          # Without this feature Tauri compiles in dev mode; with it the
          # frontend in ./ui is embedded and served via the custom protocol.
          features = [ "tauri/custom-protocol" ];
        in
        {
          default = self.packages.${pkgs.stdenv.hostPlatform.system}.treetodo;

          treetodo = rustPlatform.buildRustPackage {
            pname = cargoToml.package.name;
            inherit (cargoToml.package) version;

            # Only what the build needs, so editing unrelated files (or the
            # co-located treetodo.db) does not trigger a rebuild.
            src = lib.fileset.toSource {
              root = ./.;
              fileset = lib.fileset.unions [
                ./Cargo.toml
                ./Cargo.lock
                ./build.rs
                ./config.example.toml
                ./tauri.conf.json
                ./src
                ./tests
                ./ui
                ./icons
                ./capabilities
              ];
            };

            cargoLock.lockFile = ./Cargo.lock;

            buildFeatures = features;

            # The build cannot see the repository.
            env.GIT_COMMIT =
              if self ? rev then
                lib.substring 0 12 self.rev
              else if self ? dirtyRev then
                "${lib.substring 0 12 self.dirtyRev}-dirty"
              else
                "unknown";

            nativeBuildInputs = with pkgs; [
              cargo-cyclonedx
              pkg-config
              wrapGAppsHook3
            ];
            buildInputs = tauriLibs pkgs;

            postInstall = ''
              # Full icon for large sizes; a simplified variant for 32px and below.
              icons=$out/share/icons/hicolor
              install -Dm644 icons/icon.svg $icons/scalable/apps/treetodo.svg
              install -Dm644 icons/icon.png $icons/256x256/apps/treetodo.png
              for size in 16 24 32; do
                install -Dm644 icons/''${size}x''${size}.png \
                  $icons/''${size}x''${size}/apps/treetodo.png
              done
              install -Dm644 ${
                pkgs.makeDesktopItem {
                  name = "treetodo";
                  desktopName = "TreeTodo";
                  comment = "Tree-structured todo list";
                  exec = "treetodo";
                  icon = "treetodo";
                  categories = [
                    "Office"
                    "ProjectManagement"
                  ];
                }
              }/share/applications/treetodo.desktop \
                $out/share/applications/treetodo.desktop

              # The SBOM, as `just release` makes it.
              SOURCE_DATE_EPOCH=${toString (self.lastModified or 1)} cargo cyclonedx --format json \
                --spec-version 1.5 --describe binaries --features ${lib.concatStringsSep "," features} \
                --target ${pkgs.stdenv.hostPlatform.rust.rustcTarget}
              mkdir -p $out/share/sbom
              sed "s|file://$PWD|file://.|g" treetodo_bin.cdx.json > $out/share/sbom/treetodo.cdx.json
            '';

            meta = {
              description = "Tree-structured todo app with a desktop UI and a headless CLI";
              mainProgram = "treetodo";
              platforms = lib.platforms.linux;
            };
          };
        }
      );

      apps = forAllSystems (pkgs: {
        default = {
          type = "app";
          program = nixpkgs.lib.getExe self.packages.${pkgs.stdenv.hostPlatform.system}.treetodo;
        };
      });

      devShells = forAllSystems (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.treetodo ];
          packages = with pkgs; [
            just
            mise
            rust-analyzer
          ];
          # Lets a `cargo run` binary find GSettings schemas and TLS backends.
          shellHook = ''
            export XDG_DATA_DIRS="${pkgs.gsettings-desktop-schemas}/share/gsettings-schemas/${pkgs.gsettings-desktop-schemas.name}:${pkgs.gtk3}/share/gsettings-schemas/${pkgs.gtk3.name}''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
            export GIO_MODULE_DIR="${pkgs.glib-networking}/lib/gio/modules"
          '';
        };
      });

      formatter = forAllSystems (pkgs: pkgs.nixfmt);
    };
}
