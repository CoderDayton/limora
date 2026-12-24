{
  description = "Terminal workspace for coding agents";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
    in
    {
      packages.${system} = {
        default = self.packages.${system}.limora;
        limora = pkgs.callPackage ./packaging/nix/package.nix { };
        limora-core = pkgs.callPackage ./packaging/nix/package.nix { coreOnly = true; };
      };
    };
}
