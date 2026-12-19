# Dev image for Takt: runs penny-pilot's Linux jobs (cargo test, nix build) in
# this container on any of the fleet's machines. The flake's devShell supplies
# the Rust toolchain, so this image only needs Nix plus what `nix develop`
# requires to fetch the flake inputs.
FROM nixos/nix:latest

# Flakes + the unified CLI: the penny-pilot flake is fetched and evaluated.
RUN echo "experimental-features = nix-command flakes" >> /etc/nix/nix.conf

# The job runs as a non-root uid, so give it ownership of Nix's store and var
# so `nix develop` works without a root daemon.
RUN chown -R 1000:1000 /nix

# The checkout is mounted from the host, owned by another uid; let git read it.
RUN git config --system --add safe.directory '*'

# The nixos/nix base already carries git and CA certs, so enabling flakes is
# all that is missing.

WORKDIR /work
