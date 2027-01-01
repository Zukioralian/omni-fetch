{
  description = "omni-fetch, system information in the terminal";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "x86_64-darwin"
        "aarch64-darwin"
      ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
      # The version comes from Cargo.toml, so the flake does not drift
      # from the crate version on a release bump.
      cargoToml = nixpkgs.lib.importTOML ./Cargo.toml;
    in
    {
      packages = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
          omni-fetch = pkgs.rustPlatform.buildRustPackage {
            pname = "omni-fetch";
            version = cargoToml.package.version;

            src = self;
            cargoLock.lockFile = ./Cargo.lock;

            meta = {
              description = "System information in the terminal, fast";
              homepage = "https://github.com/Zukioralian/omni-fetch";
              license = pkgs.lib.licenses.mit;
              mainProgram = "omni-fetch";
              platforms = pkgs.lib.platforms.unix;
            };
          };
        in
        {
          default = omni-fetch;
          inherit omni-fetch;
        }
      );

      apps = forAllSystems (system: {
        default = {
          type = "app";
          program = "${self.packages.${system}.default}/bin/omni-fetch";
        };
      });

      devShells = forAllSystems (
        system:
        let
          pkgs = nixpkgs.legacyPackages.${system};
        in
        {
          default = pkgs.mkShell {
            nativeBuildInputs = with pkgs; [
              rustc
              cargo
            ];
          };
        }
      );
    };
}
