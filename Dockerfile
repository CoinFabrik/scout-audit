# Stage 1: Builder
# Using the latest Rust image to set up the build environment
FROM rust:1.92 AS builder
SHELL ["/bin/bash", "-c"]

# Copy and set permissions for the entrypoint script
COPY entrypoint.sh /usr/src/scout/entrypoint.sh

# Copy local cargo-scout-audit project files
COPY . /usr/src/scout-audit

# Install cargo-scout-audit from the local crate path inside the workspace
WORKDIR /usr/src/scout-audit/apps/cargo-scout-audit
RUN cargo install --path crates/cargo-scout-audit --locked
RUN cargo install dylint-link --locked
RUN rustup target add wasm32v1-none --toolchain nightly-2025-09-18
RUN rustup target add wasm32-unknown-unknown --toolchain nightly-2025-09-18

WORKDIR /usr/src/scout-audit/nightly/2025-09-18/detectors/ink
RUN cargo build --release
WORKDIR /usr/src/scout-audit/nightly/2025-09-18/detectors/rust
RUN cargo build --release
WORKDIR /usr/src/scout-audit/nightly/2025-09-18/detectors/soroban
RUN cargo build --release
WORKDIR /usr/src/scout-audit/nightly/2025-09-18/detectors/substrate-pallets
RUN cargo build --release

# Stage 2: Final
# Base image with Rust slim version for the runtime environment
FROM rust:1.92 AS final

# Install only necessary runtime dependencies
RUN apt-get update && apt-get install -y \
    libcurl4 libssl-dev pkg-config curl ca-certificates libdbus-1-3 libudev1 \
    protobuf-compiler \
    clang libclang-dev \
    && rm -rf /var/lib/apt/lists/*

# Copy the .rustup directory from the builder stage
COPY --from=builder /usr/local/rustup /usr/local/rustup
ENV PATH="/usr/local/rustup/bin:$PATH"

# Copy necessary binaries from the builder stage
COPY --from=builder /usr/local/cargo/bin/cargo-scout-audit /usr/local/cargo/bin/
COPY --from=builder /usr/local/cargo/bin/dylint-link /usr/local/cargo/bin/
COPY --from=builder /usr/src/scout/entrypoint.sh /usr/local/bin/
COPY --from=builder /usr/src/scout-audit /scout-audit

# SDK 30 analysis runs through the genuine Stellar contract build pipeline.
RUN bash /scout-audit/scripts/install-stellar-cli.sh /usr/local/bin

# Ensure the script and binaries are executable
RUN chmod +x /usr/local/bin/entrypoint.sh /usr/local/cargo/bin/*

# Define volume for application data
VOLUME /scoutme

# Set the entrypoint to the script
ENTRYPOINT ["/usr/local/bin/entrypoint.sh"]
