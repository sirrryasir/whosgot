{
  description = "whosgot: see what holds your local dev ports, and stop it safely";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" "x86_64-darwin" "aarch64-darwin" ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      manifest = (nixpkgs.lib.importTOML ./Cargo.toml).workspace.package;
    in
    {
      packages = forAll (pkgs: rec {
        whosgot = pkgs.rustPlatform.buildRustPackage {
          pname = "whosgot";
          version = manifest.version;
          src = self;
          cargoLock.lockFile = ./Cargo.lock;
          cargoBuildFlags = [ "--package" "whosgot" ];
          env.WHOSGOT_COMMIT = self.rev or self.dirtyRev or "unknown";
          # The gate runs in CI. Tests that touch the real process table do not fit the Nix sandbox.
          doCheck = false;
          meta = {
            description = "See what holds your local dev ports, and stop it safely";
            homepage = manifest.repository;
            license = with pkgs.lib.licenses; [ mit ];
            mainProgram = "whosgot";
          };
        };
        default = whosgot;
      });

      apps = forAll (pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.whosgot}/bin/whosgot";
        };
      });

      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [ cargo rustc clippy rustfmt cargo-insta ];
        };
      });
    };
}
