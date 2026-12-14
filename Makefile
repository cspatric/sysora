CARGO ?= cargo
DOCKER ?= docker
IMAGE ?= ghcr.io/cspatric/sysora
TAG ?= dev
BINARY ?= target/release/sysora
INTERVAL ?= 10s
DURATION ?= 60

.DEFAULT_GOAL := help

.PHONY: build release test fmt fmt-check lint doc deny run snapshot footprint cross-check docker clean help

build:
	$(CARGO) build --workspace --locked

release:
	$(CARGO) build --release --locked -p sysora-cli

test:
	$(CARGO) test --workspace --locked

fmt:
	$(CARGO) fmt --all

fmt-check:
	$(CARGO) fmt --all --check

lint: fmt-check
	$(CARGO) clippy --workspace --all-targets --locked -- -D warnings

doc:
	RUSTDOCFLAGS="-D warnings" $(CARGO) doc --workspace --no-deps --locked

deny:
	$(CARGO) deny check

run:
	$(CARGO) run -p sysora-cli -- run

snapshot:
	$(CARGO) run -p sysora-cli -- snapshot

footprint: release
	scripts/footprint.sh $(BINARY) $(INTERVAL) $(DURATION)

cross-check: release
	scripts/cross-check.sh $(BINARY)

docker:
	$(DOCKER) build --tag $(IMAGE):$(TAG) .

clean:
	$(CARGO) clean

help:
	@echo "Targets:"
	@echo "  build       build the whole workspace"
	@echo "  release     build the optimized sysora binary"
	@echo "  test        run every test and doctest"
	@echo "  fmt         format the code"
	@echo "  fmt-check   fail when the code is not formatted"
	@echo "  lint        fmt-check, then clippy with warnings denied"
	@echo "  doc         build the documentation with warnings denied"
	@echo "  deny        check licenses, advisories, bans and sources with cargo-deny"
	@echo "  run         run the agent in the foreground"
	@echo "  snapshot    print what the collectors see right now"
	@echo "  footprint   measure the CPU and memory of a release agent for DURATION seconds"
	@echo "  cross-check compare the metrics with free, df, vmstat and iostat on this host"
	@echo "  docker      build the container image as $(IMAGE):$(TAG)"
	@echo "  clean       remove build artifacts"
	@echo "  help        print this list"
