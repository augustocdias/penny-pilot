# Dev image for Takt: runs penny-pilot's Linux jobs (cargo test, nix build) in
# this container on any of the fleet's machines. The flake's devShell supplies
# the Rust toolchain, so this image only needs Nix plus what `nix develop`
# requires to fetch the flake inputs.
FROM nixos/nix:latest

# Flakes + the unified CLI: the penny-pilot flake is fetched and evaluated.
RUN echo "experimental-features = nix-command flakes" >> /etc/nix/nix.conf

# The job runs as a non-root uid, so it needs the Nix var dir (DB, profiles)
# writable to evaluate the flake and build without a root daemon.
RUN chmod -R a+rwX /nix/var

# The nixos/nix base already carries git and CA certs, so enabling flakes is
# all that is missing.

WORKDIR /work
