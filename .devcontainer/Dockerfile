# Dev image for Takt: runs penny-pilot's Linux jobs (cargo test, nix build) in
# this container on any of the fleet's machines. The flake's devShell supplies
# the Rust toolchain, so this image only needs Nix plus what `nix develop`
# requires to fetch the flake inputs.
FROM nixos/nix:latest

# Flakes + the unified CLI: the penny-pilot flake is fetched and evaluated.
RUN echo "experimental-features = nix-command flakes" >> /etc/nix/nix.conf

# git + CA certs so `nix develop` can pull the flake's nixpkgs input over HTTPS.
RUN nix profile install nixpkgs#git nixpkgs#cacert

WORKDIR /work
