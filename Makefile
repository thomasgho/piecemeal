.PHONY: help setup fmt lint kernel test build check package e2e mutants dependencies

help:
	@echo 'make setup         Install the Git hooks'
	@echo 'make kernel        Build the kernel, which cargo test needs'
	@echo 'make test          Run the tests'
	@echo 'make fmt           Format the Rust code'
	@echo 'make lint          Check formatting, Clippy and Lean'
	@echo 'make build         Build a release into dist/'
	@echo 'make check         Everything CI runs, except the audit of the dependencies'
	@echo 'make package       Build and test the deb, the rpm and the archive (podman)'
	@echo 'make dependencies  Audit the dependencies'
	@echo 'make e2e           Run against a real OpenShell gateway'
	@echo 'make mutants       Check that the Rust tests notice planted bugs (hours)'

setup:
	git config --local core.hooksPath .githooks

fmt:
	cargo fmt

lint:
	cargo fmt --check
	cargo clippy --locked --all-targets -- -D warnings
	cargo clippy --locked --lib --no-default-features -- -D warnings
	cd kernel && lake --wfail lint

kernel:
	cd kernel && lake build
	install -D kernel/.lake/build/bin/kernel target/libexec/piecemeal/kernel

test: kernel
	cd kernel && lake test
	cargo test --locked
	cargo test --locked --lib --no-default-features

build: kernel
	install -Dm755 -s kernel/.lake/build/bin/kernel dist/libexec/piecemeal/kernel
	PIECEMEAL_KERNEL_SHA256=$$(sha256sum dist/libexec/piecemeal/kernel | cut -d ' ' -f 1) \
		cargo build --locked --release
	install -Dm755 target/release/piecemeal dist/bin/piecemeal

check: lint test build
	cargo test --locked --test integration -- --ignored
	bash .githooks/test.sh

package:
	podman build --file packaging/Containerfile --output dist/packages .
	packaging/test.sh

dependencies:
	cargo deny --locked check

e2e: build
	bash tests/e2e/openshell.sh
	bash tests/e2e/openclaw.sh
	bash tests/e2e/build-and-release.sh

mutants: kernel
	cargo mutants --in-place
