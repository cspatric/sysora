ARG RUST_VERSION=1.89

FROM rust:${RUST_VERSION}-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
RUN cargo build --locked --release -p sysora-cli \
    && mkdir -p /rootfs/usr/local/bin /rootfs/usr/share/sysora/models /rootfs/run/sysora \
    && cp target/release/sysora /rootfs/usr/local/bin/sysora
COPY models/sysora-trained/manifest.toml models/sysora-trained/manifest.toml.sig models/sysora-trained/NOTICE models/sysora-trained/*.safetensors /rootfs/usr/share/sysora/models/
RUN chmod 0644 /rootfs/usr/share/sysora/models/* \
    && printf '[models]\ndir = "/rootfs/usr/share/sysora/models"\n\n[trust]\nrequire_signed_models = true\n' > /tmp/models.toml \
    && /rootfs/usr/local/bin/sysora models verify --config /tmp/models.toml

FROM gcr.io/distroless/static-debian12:nonroot
LABEL org.opencontainers.image.title="Sysora" \
      org.opencontainers.image.description="Read-only Linux host observer that watches procfs and cgroup v2 and writes anomaly records as JSON lines. Ships the sysora-trained model pack." \
      org.opencontainers.image.source="https://github.com/cspatric/sysora" \
      org.opencontainers.image.licenses="Apache-2.0"
COPY --from=build /rootfs/usr/local/bin/sysora /usr/local/bin/sysora
COPY --from=build /rootfs/usr/share/sysora /usr/share/sysora
COPY --from=build --chown=65532:65532 /rootfs/run/sysora /run/sysora
USER 65532:65532
HEALTHCHECK --interval=30s --timeout=5s --start-period=30s --retries=3 \
    CMD ["/usr/local/bin/sysora", "health"]
ENTRYPOINT ["/usr/local/bin/sysora"]
CMD ["run"]
