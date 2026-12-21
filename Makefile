.PHONY: help setup fmt lint build test check

help:
	@echo 'make setup    Configure local Git hooks'
	@echo 'make fmt      Format Rust sources'
	@echo 'make lint     Check Rust formatting, Clippy and Lean'
	@echo 'make build    Build the native bundle in dist/'
	@echo 'make test     Run kernel and installation tests'
	@echo 'make check    Run all CI checks'

setup:
	git config --local core.hooksPath .githooks

fmt:
	cargo fmt

lint:
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings
	cargo clippy --locked --lib --no-default-features -- -D warnings
	cargo clippy --locked --test bundle --test ledger --test admission --test serve --test fleet --test providers -- -D warnings
	cd kernel && lake --wfail lint

build:
	cd kernel && lake build
	install -Dm755 -s kernel/.lake/build/bin/kernel dist/libexec/piecemeal/kernel
	PIECEMEAL_KERNEL_SHA256=$$(sha256sum dist/libexec/piecemeal/kernel | cut -d ' ' -f 1) \
		cargo build --locked --release
	install -Dm755 target/release/piecemeal dist/bin/piecemeal

test: build
	cargo test --locked
	cargo test --locked --test bundle --test ledger --test admission --test serve --test fleet --test providers
	python3 tests/histories.py
	python3 tests/session.py
	python3 tests/mutants.py
	bash tests/install.sh
	bash tests/hooks.sh

check: lint test
