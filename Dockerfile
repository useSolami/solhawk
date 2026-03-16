# # Define the binary name once
# Base 
FROM rust:1.93.0 AS base
RUN cargo install --locked cargo-chef
ARG BIN_NAME=ogre

FROM base AS planner
WORKDIR /app
COPY . .
RUN cargo chef prepare --recipe-path recipe.json
# Builder
FROM base AS builder
ENV OPENSSL_NO_ASM=1
ARG BIN_NAME=ogre
WORKDIR /app
RUN apt-get update -y && \
    apt-get install -y libsasl2-dev cmake protobuf-compiler libudev-dev build-essential pkg-config libasound2-dev
COPY --from=planner /app/recipe.json recipe.json
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git \
    --mount=type=cache,id=target-${BIN_NAME},target=/app/target,sharing=locked,mode=0777 \
    cargo chef cook --release --recipe-path recipe.json
COPY . .
RUN --mount=type=cache,id=cargo-registry,target=/usr/local/cargo/registry \
    --mount=type=cache,id=cargo-git,target=/usr/local/cargo/git \
    --mount=type=cache,id=target-${BIN_NAME},target=/app/target,sharing=locked,mode=0777 \
    cargo build --release --bin $BIN_NAME && \
    rm -rf /app/binary && \
    cp /app/target/release/$BIN_NAME /app/binary && \
    test -f /app/binary && echo "Verified /app/binary is a file"
# Runtime
FROM debian:trixie-slim AS runtime
ARG BIN_NAME=ogre
EXPOSE 8080
EXPOSE 80
RUN apt-get update -y && \
    apt-get install -y libsasl2-dev cmake protobuf-compiler libudev1 && \
    rm -rf /usr/local/bin/executable
COPY --from=builder /app/binary /usr/local/bin/executable
RUN test -f /usr/local/bin/executable && echo "Verified executable is a file"
ENTRYPOINT ["/usr/local/bin/executable"]
