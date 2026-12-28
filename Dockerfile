FROM docker.io/library/rust:1.100-slim-trixie AS build
# Weniger gleichzeitige Compiler schonen einen kleinen Server.
ARG JOBS=2
ENV CARGO_BUILD_JOBS=$JOBS
RUN apt-get update \
 && apt-get install -y --no-install-recommends cmake g++ make \
 && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN cargo build --release --locked -p wyrmlink-server

FROM docker.io/library/debian:trixie-slim
COPY --from=build /app/target/release/wyrmlink-server /usr/local/bin/wyrmlink-server
USER 10001:10001
EXPOSE 8080/tcp 8443/udp
HEALTHCHECK --interval=30s --timeout=5s --start-period=5s CMD ["/usr/local/bin/wyrmlink-server", "gesund"]
ENTRYPOINT ["/usr/local/bin/wyrmlink-server"]
