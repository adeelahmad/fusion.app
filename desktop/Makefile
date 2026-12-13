# Common tasks. `make help` lists them.
APP := fusion-desktop
.DEFAULT_GOAL := help

UI_DEPS := ui-react/node_modules
$(UI_DEPS): ui-react/package-lock.json
	npm --prefix ui-react ci --include=dev
	@touch $(UI_DEPS)
ui: $(UI_DEPS) ## Build the React UI (the app embeds ui-react/dist)
	npm --prefix ui-react run build

.PHONY: help setup dev build test lint check-windows fmt audit self-test fuzz ui db-up db-down docker-test hooks clean

help: ## Show this help
	@awk 'BEGIN {FS = ":.*## "} /^[a-zA-Z_-]+:.*## / {printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

setup: hooks ## Install the Tauri CLI and git hooks
	cargo install tauri-cli --version '=3.0.0-alpha.6' --locked

hooks: ## Install pre-commit (and commit-msg) hooks
	pre-commit install --hook-type pre-commit --hook-type commit-msg

dev: ## Run the app with hot reload
	cargo tauri dev

build: ui ## Build installers for this machine (signed updater archives only with TAURI_SIGNING_PRIVATE_KEY set)
	cargo tauri build $(if $(TAURI_SIGNING_PRIVATE_KEY),,--config '{"bundle":{"createUpdaterArtifacts":false}}')

test: ui ## Tests: Rust
	cargo test --workspace

lint: ui ## Formatting, clippy, eslint and the pre-commit hooks
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings
	npm --prefix ui-react run lint
	pre-commit run --all-files

# From Linux or macOS: cargo-xwin fetches the MSVC CRT and Windows SDK headers (C deps such
# as ring need them); nothing is linked. On Windows itself, plain `cargo clippy` does this.
WIN_TARGET := x86_64-pc-windows-msvc
check-windows: ui ## Type-check and clippy the Windows build from here (cargo-xwin, no linking)
	rustup target add $(WIN_TARGET)
	@cargo xwin --version >/dev/null 2>&1 || cargo install --locked cargo-xwin
	cargo xwin clippy --workspace --all-targets --target $(WIN_TARGET) -- -D warnings

fmt: ## Format everything
	cargo fmt --all
	npm --prefix ui-react run format

# Each tool runs when it is installed; a missing one is skipped with the command that installs it.
audit: ## Supply chain: cargo-deny (deny.toml), cargo-audit, npm audit
	@fail=0; \
	if cargo deny --version >/dev/null 2>&1; then echo "== cargo deny check"; cargo deny check || fail=1; \
	else echo "skip cargo-deny: cargo install --locked cargo-deny"; fi; \
	if cargo audit --version >/dev/null 2>&1; then echo "== cargo audit"; cargo audit || fail=1; \
	else echo "skip cargo-audit: cargo install --locked cargo-audit"; fi; \
	if command -v npm >/dev/null 2>&1; then echo "== npm audit (ui-react, shipped packages)"; npm --prefix ui-react audit --omit=dev || fail=1; \
	else echo "skip npm audit: install Node.js (https://nodejs.org)"; fi; \
	exit $$fail

FUZZ_SECONDS ?= 60
# Outside the workspace (fuzz/Cargo.toml): nightly only. One target per parser of outside input.
fuzz: ## Fuzz every parser for FUZZ_SECONDS each (needs nightly and cargo-fuzz)
	@cargo +nightly --version >/dev/null 2>&1 || { echo "needs nightly: rustup toolchain install nightly"; exit 1; }
	@cargo fuzz --version >/dev/null 2>&1 || { echo "needs cargo-fuzz: cargo install cargo-fuzz"; exit 1; }
	@for t in $$(cargo +nightly fuzz list); do \
		echo "== fuzz $$t ($(FUZZ_SECONDS) s)"; \
		cargo +nightly fuzz run $$t -- -max_total_time=$(FUZZ_SECONDS) -rss_limit_mb=4096 || exit 1; \
	done

self-test: ui ## What CI checks on every installer
	cargo run -p $(APP) -- --self-test

db-up: ## Postgres + pgvector in Docker (then: export APP_PG_URL=postgres://app:app@localhost:5433/app)
	docker compose up -d db

db-down: ## Stop it
	docker compose down

docker-test: ## Run the tests in the Linux build container
	docker compose run --rm build make test

clean: ## Remove build output
	cargo clean
	rm -rf ui-react/dist
