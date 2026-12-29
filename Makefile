# Fusion (called pytts before 2 Dec 2026, ADR-026) — `make` in this folder does everything: it installs what building needs
# (Homebrew on a Mac), builds the web app when it changed, the fusion program (Rust: the command line, the
# server and the web app in one binary; `pytts` stays a link to it) and, on a Mac, the desktop app. Run
# `make` again after every update; it only redoes what changed. `make help` lists the rest.

SHELL := /bin/bash
ROOT := $(CURDIR)
BIN := $(ROOT)/rust/app/target/release/fusion
# the program's name before the rename: a link beside it, and in ~/.local/bin, so `pytts` still runs it
OLD_BIN := $(ROOT)/rust/app/target/release/pytts
DESKTOP_APP := $(ROOT)/desktop/target/release/bundle/macos/Fusion.app
UNAME := $(shell uname -s)
# the name of the certificate that signs fusion on a Mac (`make signing` makes it once), so the
# Keychain's "Always Allow" lasts from one build to the next; unsigned, macOS asks again after every build
SIGN_ID ?= Fusion Local
UNAME_M := $(shell uname -m)
# features for the fusion program. On an Apple silicon Mac the sandbox (the microVM the chat's shell, exec.cli,
# the agent's shell, Label Studio and OpenRefine run in, ADR-031) is on by default; elsewhere it's off
# (FEATURES=sandbox turns it on where the host can run it; FEATURES= turns it off)
ifeq ($(UNAME)-$(UNAME_M),Darwin-arm64)
FEATURES ?= sandbox
else
FEATURES ?=
endif
# the update's zip: fusion.zip, else pytts.zip (its name before), in Downloads
# the Node versions the web build works with (CI uses 22; Node 27's alphas break its CSS step)
NODE_MIN := 20
NODE_MAX := 26
ZIP ?= $(firstword $(wildcard $(HOME)/Downloads/fusion.zip) $(wildcard $(HOME)/Downloads/pytts.zip) $(HOME)/Downloads/fusion.zip)

.DEFAULT_GOAL := all
.PHONY: all help tools web app desktop plugins plugins-wasm builtin-plugins linux-gpu run sandbox install update test clean signing hooks commits fmt version changelog release features scan a11y dmg dock-icon iphone iphone-cable iphone-simulator iphone-try
LINK := $(HOME)/.local/bin/fusion
OLD_LINK := $(HOME)/.local/bin/pytts

all: hooks tools web builtin-plugins app desktop ## Everything (the default)
	@echo
	@echo "Done."
	@echo "  fusion:       $(BIN)  (pytts: a link to it)"
	@if [ -d "$(DESKTOP_APP)" ]; then echo "  Desktop app:  $(DESKTOP_APP)  (open it, or drag it to Applications)"; fi
	@echo "  Start it:     make run"
	@if [ "$$(readlink "$(LINK)" 2>/dev/null)" != "$(BIN)" ] || [ "$$(readlink "$(OLD_LINK)" 2>/dev/null)" != "$(BIN)" ]; then \
	  echo "  In a terminal: make install (then fusion, and pytts, are this one)"; fi

help: ## This list
	@awk 'BEGIN {FS = ":.*## "} /^[a-z-]+:.*## / {printf "  make %-15s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

tools: ## Install what building needs (on a Mac with Homebrew); say what's missing elsewhere
	@command -v cargo >/dev/null || { \
	  echo "Rust isn't installed. Install it, open a new terminal, then run make again:"; \
	  echo "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh"; exit 1; }
	@if [ "$(UNAME)" = Darwin ]; then \
	  xcode-select -p >/dev/null 2>&1 || { echo "Installing Apple's command line tools: a window opens; run make again when it's done."; xcode-select --install; exit 1; }; \
	  missing=""; \
	  for t in cmake node ffmpeg; do command -v $$t >/dev/null || missing="$$missing $$t"; done; \
	  if [ -n "$$missing" ]; then \
	    command -v brew >/dev/null || { echo "Install Homebrew (https://brew.sh), then run make again. It's needed for:$$missing"; exit 1; }; \
	    echo "Installing with Homebrew:$$missing"; brew install $$missing; \
	  fi; \
	else \
	  for t in npm ffmpeg clang; do command -v $$t >/dev/null || { \
	    echo "$$t is missing. On Debian/Ubuntu: sudo apt-get install -y nodejs npm ffmpeg clang libclang-dev"; exit 1; }; done; \
	  sh rust/tools/cmake/cmake --version >/dev/null || exit 1; \
	fi

web: ## The web app (only when its sources changed)
	@if [ ! -f web/dist/index.html ] || [ -n "$$(find web/src web/index.html web/package.json -newer web/dist/index.html 2>/dev/null | head -1)" ]; then \
	  echo "Building the web app"; \
	  v=$$(node -p 'process.versions.node.split(".")[0]' 2>/dev/null || echo 0); \
	  if [ "$$v" -lt $(NODE_MIN) ] || [ "$$v" -gt $(NODE_MAX) ]; then \
	    for d in /opt/homebrew/opt/node@22/bin /usr/local/opt/node@22/bin /opt/homebrew/bin /usr/local/bin; do \
	      w=$$("$$d/node" -p 'process.versions.node.split(".")[0]' 2>/dev/null || echo 0); \
	      if [ "$$w" -ge $(NODE_MIN) ] && [ "$$w" -le $(NODE_MAX) ]; then \
	        echo "Using Node $$w from $$d: the web build doesn't work on Node $$v"; export PATH="$$d:$$PATH"; v=$$w; break; fi; \
	    done; \
	  fi; \
	  if [ "$$v" -lt $(NODE_MIN) ] || [ "$$v" -gt $(NODE_MAX) ]; then \
	    echo "The web app builds with Node $(NODE_MIN) to $(NODE_MAX); this is Node $$v. Install Node 22 (brew install node@22, or nvm install 22), then run make again"; exit 1; fi; \
	  npm --prefix web ci --include=dev && npm --prefix web run build; \
	else echo "The web app is up to date"; fi

app: web ## The fusion program (with the web app inside, built first when it changed): rust/app/target/release/fusion (and pytts, a link to it)
	cd rust/app && cargo build --release $(if $(FEATURES),--features $(FEATURES))
	@ln -sfn fusion "$(OLD_BIN)"
	@if [ "$(UNAME)" != Darwin ]; then exit 0; fi; \
	security find-certificate -c "$(SIGN_ID)" >/dev/null 2>&1 || $(MAKE) --no-print-directory signing || true; \
	if security find-certificate -c "$(SIGN_ID)" >/dev/null 2>&1 && \
	  codesign -f -s "$(SIGN_ID)" --identifier local.fusion "$(BIN)"; then \
	  echo "Signed fusion as $(SIGN_ID)"; \
	else \
	  echo "fusion isn't signed, so macOS will ask again about its Keychain items after each build: run make signing, then make"; \
	fi

signing: ## Once, on a Mac: a "Fusion Local" certificate in your login keychain that signs each build
	@if security find-certificate -c "$(SIGN_ID)" >/dev/null 2>&1; then echo "$(SIGN_ID) is already in your keychain"; exit 0; fi; \
	d=$$(mktemp -d "$${TMPDIR:-$$HOME}/fusion-sign.XXXXXX") || exit 1; \
	/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -subj "/CN=$(SIGN_ID)" \
	  -addext "keyUsage=critical,digitalSignature" -addext "extendedKeyUsage=critical,codeSigning" \
	  -keyout "$$d/key.pem" -out "$$d/cert.pem" 2>/dev/null && \
	/usr/bin/openssl pkcs12 -export -inkey "$$d/key.pem" -in "$$d/cert.pem" -out "$$d/id.p12" -passout pass:fusion && \
	security import "$$d/id.p12" -k "$$HOME/Library/Keychains/login.keychain-db" -P fusion -T /usr/bin/codesign; \
	rc=$$?; rm -f "$$d/key.pem" "$$d/cert.pem" "$$d/id.p12"; rmdir "$$d"; \
	if [ $$rc = 0 ]; then echo "Made $(SIGN_ID). Run make; the next start asks about the Keychain once more: choose Always Allow"; fi; \
	exit $$rc

desktop: app ## The desktop app (on a Mac: Fusion.app, running the fusion built here; skipped elsewhere)
	@if [ "$(UNAME)" != Darwin ]; then echo "The desktop app is built on a Mac: skipped"; exit 0; fi; \
	cargo tauri --version >/dev/null 2>&1 || cargo install tauri-cli --version '=3.0.0-alpha.6' --locked; \
	if security find-certificate -c "$(SIGN_ID)" >/dev/null 2>&1; then export APPLE_SIGNING_IDENTITY="$(SIGN_ID)"; fi; \
	$(MAKE) -C desktop ui && cd desktop || exit 1; \
	if siri="$$(../scripts/shortcuts.sh)"; then export FUSION_SHORTCUTS="$$siri"; \
	else echo "Siri and Shortcuts weren't built (see above), so this Fusion.app comes without them"; fi; \
	files="$$(../scripts/mac-extras.sh)"; \
	FUSION_BIN_BUILT="$(BIN)" cargo tauri build --bundles app --config '{"bundle":{"createUpdaterArtifacts":false,"macOS":{"files":'"$$files"'}}}'
	@# macOS caches an app's icon by its path: without this a rebuilt Fusion.app kept the old icon in the Dock and Finder.
	@# Re-registers this build and /Applications/Fusion.app; when the icon changed, restarts the Dock with a fresh cache.
	@scripts/dock-icon.sh

dock-icon: ## Make the Dock and Finder show Fusion.app's current icon (macOS caches the old one after a new logo)
	@FORCE=1 scripts/dock-icon.sh

dmg: desktop ## The Mac DMG testers download (dist/Fusion-VERSION-macOS-ARM64.dmg: the app with fusion inside, signed ad-hoc, READ ME FIRST)
	scripts/dmg.sh "$$(scripts/version.sh)" dist

iphone: ## The iPhone and iPad app with its keyboard, built and put on the connected device (Xcode and a free Apple account; WATCH=1: with the Apple Watch app; ios/README.md)
	@TEAM="$(TEAM)" DEVICE="$(DEVICE)" WATCH="$(WATCH)" ios/install.sh device

iphone-cable: ## The same over the cable alone, for a device Xcode can't connect to ("The tunnel connection failed")
	@TEAM="$(TEAM)" DEVICE="$(DEVICE)" WATCH="$(WATCH)" $(if $(CLEAR),CLEAR=1) ios/install.sh cable

iphone-simulator: ## The same in the simulator that's open
	@ios/install.sh simulator

iphone-try: ## The iPhone and iPad app in Apple's simulator, paired with an invented Fusion, left open to try by hand (ON=iphone or ON=ipad: only that one; TRY=stop stops it)
	@[ -d ios/build/Build/Products/Debug-iphonesimulator/Fusion.app ] || ios/install.sh build
	@[ -x rust/app/target/release/fusion ] || $(MAKE) app
	@[ -x rust/app/target/release/examples/try_phone ] || CARGO_TARGET_DIR="$(CURDIR)/rust/app/target" cargo build --release --example try_phone --manifest-path rust/phone/Cargo.toml
	@mkdir -p "$(HOME)/scratch/tmp" && TMPDIR="$(HOME)/scratch/tmp" TRY="$(or $(TRY),1)" python3 -I rust/tools/ios_screens.py $(ON)

plugins: ## The compute plugins (RunPod, AWS SageMaker, Lambda, Azure ML, OpenAI-compatible fine-tuning; ADR-041) built as WebAssembly and into fusion, which unpacks them on start (then set their keys in Settings › Plugins)
	$(MAKE) plugins-wasm
	$(MAKE) app
	@echo "Built into fusion: restart Fusion, then set the keys in Settings › Plugins"

builtin-plugins: # the compute plugins for fusion's build, when the wasm target can be had (a build without them still works)
	@$(MAKE) --no-print-directory plugins-wasm || echo "The compute plugins weren't built, so this fusion has none built in (make plugins-wasm says why)"

plugins-wasm: ## Only the compute plugins' .wasm files, beside their plugin.yml (release builds run this before fusion's build)
	rustup target add wasm32-wasip1
	@for p in runpod aws lambda azure openai; do \
	  cargo build --release --locked --target wasm32-wasip1 --manifest-path rust/plugins/compute/$$p/Cargo.toml \
	    --target-dir rust/app/target || exit 1; \
	  w=train; [ $$p = openai ] && w=finetune; \
	  cp rust/app/target/wasm32-wasip1/release/fusion-$$p.wasm rust/plugins/compute/$$p/$$w.wasm || exit 1; \
	done

linux-gpu: plugins-wasm ## On a Linux machine with NVIDIA's CUDA toolkit: the Fusion build that rented GPU machines download (dist/fusion-Linux-X64-cuda.tar.gz and its SHA-256)
	scripts/linux-gpu.sh dist

run: app ## Start Fusion (the server and the web app) from this folder
	$(BIN) serve

sandbox: app ## Boot the sandbox's microVM once and run a command in it (says so when this build has none)
	$(BIN) sandbox check

install: app ## Make `fusion` (and `pytts`) in a terminal this one: ~/.local/bin links to it (an older program there is kept as .old)
	@mkdir -p "$(dir $(LINK))"
	@for l in "$(LINK)" "$(OLD_LINK)"; do \
	  if [ -e "$$l" ] && [ ! -L "$$l" ]; then mv "$$l" "$$l.old" && echo "Kept the $$(basename "$$l") that was there as $$l.old"; fi; \
	  ln -sfn "$(BIN)" "$$l" && echo "$$l -> $(BIN)"; \
	done
	@case ":$$PATH:" in *":$(dir $(LINK)):"*|*":$(patsubst %/,%,$(dir $(LINK))):"*) ;; *) echo 'Put ~/.local/bin on your PATH: add the line  export PATH="$$HOME/.local/bin:$$PATH"  to ~/.zshrc, then open a new terminal';; esac

update: ## Unpack a new fusion.zip over this folder (ZIP=path; default ~/Downloads/fusion.zip, else pytts.zip), then make
	@test -f "$(ZIP)" || { echo "No zip at $(ZIP). Give its path: make update ZIP=/path/to/fusion.zip"; exit 1; }
	@tmp=$$(mktemp -d) && unzip -q "$(ZIP)" -d "$$tmp" && \
	  src="$$tmp/fusion"; [ -d "$$src" ] || src="$$tmp/pytts"; [ -d "$$src" ] || src="$$tmp"; \
	  cp -R "$$src"/. "$(ROOT)"/ && rm -rf "$$tmp" && echo "Unpacked $(ZIP)"
	@$(MAKE) all

# Conventional Commits, one version, release notes and releases: docs/releases.md
hooks: ## Turn on the git hooks in .githooks (commit messages are Conventional Commits; Rust is formatted)
	@if git rev-parse --git-dir >/dev/null 2>&1 && [ "$$(git config core.hooksPath)" != .githooks ]; then \
	  git config core.hooksPath .githooks && echo "Git hooks on (.githooks)"; fi

commits: ## Check this branch's commits since master are Conventional Commits, and one version everywhere
	@scripts/commits.sh range "$$(git merge-base HEAD origin/master 2>/dev/null || git merge-base HEAD master)..HEAD"
	@scripts/version.sh check

fmt: ## cargo fmt every Rust workspace (CHECK=1 only checks, as CI does)
	@scripts/fmt.sh $(if $(CHECK),--check)

version: ## Fusion's version (V=X.Y.Z writes it into every file that carries it)
	@if [ -n "$(V)" ]; then scripts/version.sh set "$(V)"; else scripts/version.sh; fi

changelog: ## What the next release would be, and its notes (nothing is written)
	@scripts/release.sh next $(if $(BUMP),--bump $(BUMP))
	@scripts/release.sh notes $(if $(BUMP),--bump $(BUMP))

release: ## The release commit: next version (BUMP=patch|minor|major forces it), notes into CHANGES.md; then tag and push
	@scripts/release.sh make $(if $(BUMP),--bump $(BUMP))

features: ## Write docs/FEATURES.md and docs/setup-steps.md from docs/features/features.json (CHECK=1 only checks)
	python3 -I rust/tools/features_doc.py $(if $(CHECK),--check)
	python3 -I rust/tools/setup_steps.py $(if $(CHECK),--check)
	python3 -I rust/tools/feature_use.py $(if $(CHECK),--check,--tested)

a11y: web app ## Accessibility check of every app page (WCAG 2.2 AA with axe, focus, Esc; docs/ACCESSIBILITY.md). Needs Python's playwright
	python3 rust/tools/a11y_check.py app

scan: ## Security scans: secrets in the whole history, advisories, licences (scripts/scan.sh)
	scripts/scan.sh

test: app ## The Rust app's tests
	cd rust/app && cargo test --release

clean: ## Remove what the builds made (the next make starts over)
	cd rust/app && cargo clean
	@if [ -d desktop/target ]; then cd desktop && cargo clean; fi
