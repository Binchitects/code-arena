# Code Arena's build steps, the same on a developer's machine, in the build image and in CI.
CARGO ?= cargo
VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

.PHONY: ci fmt lint test build dist dist-all clean web vsix vsix-all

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

# The VS Code extension (editors/vscode) as a .vsix; not part of ci. TARGET may be win32-x64 or win32-arm64 (the program then is a code-arena.exe).
# Bundling a program takes both: make vsix BINARY=<path to code-arena> TARGET=<os>-<arch, like linux-x64>.
vsix:
	@if [ -n "$(BINARY)$(TARGET)" ] && { [ -z "$(BINARY)" ] || [ -z "$(TARGET)" ]; }; then \
		echo "make vsix: give both BINARY=<path to code-arena> and TARGET=<os>-<arch, like linux-x64>, or neither" >&2; exit 2; fi
	editors/vscode/scripts/build-vsix.sh $(if $(BINARY),--binary $(BINARY) --target $(TARGET))

# The extension's packages for every platform it ships (linux-x64, linux-arm64, darwin-x64, darwin-arm64), each with the
# program from the release packages in dist/ (PACKAGES=dist, OUT=dist): dist/code-arena-vscode-VERSION-TARGET.vsix.
# A platform with no package in dist/ is skipped with a warning. Needs the page: web/node_modules (npm ci).
vsix-all:
	scripts/vsix-all.sh $(if $(PACKAGES),$(PACKAGES),dist) $(if $(OUT),$(OUT),dist)

clean:
	$(CARGO) clean
	rm -rf dist web/dist web/dist-vscode
