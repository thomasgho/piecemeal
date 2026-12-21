.PHONY: help setup fmt lint build test check dependencies mutants

help:
	@echo 'make setup    Configure local Git hooks'
	@echo 'make fmt      Format Rust sources'
	@echo 'make lint     Check Rust formatting, Clippy and Lean'
	@echo 'make build    Build the native bundle in dist/'
	@echo 'make test     Run kernel and installation tests'
	@echo 'make check    Run all of the above checks'
	@echo 'make dependencies  Check the dependencies, with cargo-deny'
	@echo 'make mutants  Look for changes to the deciding code that no test notices, with'
	@echo '              cargo-mutants (hours)'

setup:
	git config --local core.hooksPath .githooks

fmt:
	cargo fmt

lint:
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings
	cargo clippy --locked --lib --no-default-features -- -D warnings
	cargo clippy --locked --test it -- -D warnings
	cd kernel && lake --wfail lint

build:
	cd kernel && lake build
	install -Dm755 -s kernel/.lake/build/bin/kernel dist/libexec/piecemeal/kernel
	PIECEMEAL_KERNEL_SHA256=$$(sha256sum dist/libexec/piecemeal/kernel | cut -d ' ' -f 1) \
		cargo build --locked --release
	install -Dm755 target/release/piecemeal dist/bin/piecemeal

test: build
	cargo test --locked
	cargo test --locked --test it
	python3 tests/kernel/histories.py
	python3 tests/kernel/session.py
	python3 tests/kernel/mutants.py
	bash tests/install.sh
	bash tests/hooks.sh

check: lint test

dependencies:
	cargo deny --locked check

mutants: build
	cargo mutants --in-place
