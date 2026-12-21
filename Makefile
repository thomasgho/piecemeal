.PHONY: help setup fmt lint build test check e2e mutants dependencies

help:
	@echo 'make setup         Install the Git hooks'
	@echo 'make fmt           Format the Rust code'
	@echo 'make lint          Check formatting, Clippy and Lean'
	@echo 'make build         Build into dist/'
	@echo 'make test          Run all tests'
	@echo 'make check         Lint and test, as CI does'
	@echo 'make e2e           Run against a real OpenShell gateway'
	@echo 'make mutants       Check that the tests notice planted bugs (hours)'
	@echo 'make dependencies  Audit the dependencies'

setup:
	git config --local core.hooksPath .githooks

fmt:
	cargo fmt

lint:
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings
	cargo clippy --locked --lib --no-default-features -- -D warnings
	cargo clippy --locked --test integration -- -D warnings
	cd kernel && lake --wfail lint

build:
	cd kernel && lake build
	install -Dm755 -s kernel/.lake/build/bin/kernel dist/libexec/piecemeal/kernel
	install -D dist/libexec/piecemeal/kernel target/libexec/piecemeal/kernel
	PIECEMEAL_KERNEL_SHA256=$$(sha256sum dist/libexec/piecemeal/kernel | cut -d ' ' -f 1) \
		cargo build --locked --release
	install -Dm755 target/release/piecemeal dist/bin/piecemeal

test: build
	cargo test --locked
	cargo test --locked --test integration
	bash .githooks/test.sh

check: lint test

e2e: build
	bash e2e/openshell.sh
	bash e2e/openclaw.sh

mutants: build
	cargo test --locked --test integration kernel_mutants -- --ignored
	cargo mutants --in-place

dependencies:
	cargo deny --locked check
