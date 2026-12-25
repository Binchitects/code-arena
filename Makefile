# Code Arena's build steps, the same on a developer's machine, in the build image and in CI.
CARGO ?= cargo
VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

.PHONY: ci fmt lint test build dist dist-all clean web vsix vscode-real

ci: fmt lint test

fmt:
	$(CARGO) fmt --all --check

lint:
	$(CARGO) clippy --workspace --all-targets --locked -- -D warnings

test:
	$(CARGO) test --workspace --locked

# The IDE's page (web/dist), built into the binary: npm ci when its packages are not there yet.
web:
	cd web && { [ -d node_modules ] || npm ci; } && npm test && npm run build

build: web
	$(CARGO) build --release --locked

# Static Linux binary in dist/ (in the build image): no native window, a static binary cannot load the GPU's libraries.
dist: web
	$(CARGO) build --release --locked -p ca-cli --no-default-features --target x86_64-unknown-linux-musl
	mkdir -p dist
	scripts/package.sh x86_64-unknown-linux-musl linux-x64-static $(VERSION)

# Every system this image builds: Linux x64 with the native window (glibc 2.36 and later), Linux x64 and arm64 static
# (the IDE served to a browser), Windows x64 with the native window. macOS is built on macOS.
dist-all: web
	$(CARGO) build --release --locked -p ca-cli --target x86_64-unknown-linux-gnu
	$(CARGO) build --release --locked -p ca-cli --no-default-features --target x86_64-unknown-linux-musl
	$(CARGO) build --release --locked -p ca-cli --no-default-features --target aarch64-unknown-linux-musl
	$(CARGO) build --release --locked -p ca-cli --target x86_64-pc-windows-gnu
	mkdir -p dist
	scripts/package.sh x86_64-unknown-linux-gnu linux-x64 $(VERSION)
	scripts/package.sh x86_64-unknown-linux-musl linux-x64-static $(VERSION)
	scripts/package.sh aarch64-unknown-linux-musl linux-arm64-static $(VERSION)
	scripts/package.sh x86_64-pc-windows-gnu win-x64 $(VERSION)

# The VS Code extension (editors/vscode) as the universal .vsix, with no program inside. The ones with the program are
# made of a release's archives: scripts/vsix-all.sh. Not part of ci. Needs the page: web/node_modules (npm ci).
vsix:
	editors/vscode/scripts/build-vsix.sh

# The extension's package with the program inside, in the VS Code installed here, with no window on the screen, a stand-in
# model and all of its folders in one new folder (editors/vscode/test/real/run.js). Linux; skipped with a word where
# there is no VS Code. CLI names the static program that goes into the package, built with
# `cargo build -p ca-cli --no-default-features --target x86_64-unknown-linux-musl` (or aarch64).
MACHINE := $(shell uname -m)
CLI ?= target/$(MACHINE)-unknown-linux-musl/debug/code-arena
VSIX_TARGET := $(if $(filter aarch64 arm64,$(MACHINE)),linux-arm64,linux-x64)
vscode-real:
	PATH="$$PWD/web/node_modules/.bin:$$PATH" editors/vscode/scripts/build-vsix.sh --binary $(CLI) --target $(VSIX_TARGET) --out target/vscode-real.vsix
	node editors/vscode/test/real/run.js --vsix target/vscode-real.vsix --pictures target/vscode-pictures $(if $(OLD),--old $(OLD))

clean:
	$(CARGO) clean
	rm -rf dist web/dist web/dist-vscode
