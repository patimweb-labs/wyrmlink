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
RUN cargo build --release --locked -p wyrmlink-relay

FROM docker.io/library/debian:trixie-slim
COPY --from=build /app/target/release/wyrmlink-relay /usr/local/bin/wyrmlink-relay
USER 10001:10001
EXPOSE 8443/udp
ENTRYPOINT ["/usr/local/bin/wyrmlink-relay"]
CMD ["start"]
