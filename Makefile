# MAKEFILE_LIST is whitespace-separated, so lastword/abspath/dir split paths
# that contain spaces. This Makefile has no includes, so trim the leading
# separator and let the shell resolve the directory.
MAKEFILE_PATH := $(strip $(MAKEFILE_LIST))
ROOT := $(shell dirname -- "$(MAKEFILE_PATH)")/
mkscripts := $(ROOT)mkscripts
CARGO-VERSION := $(shell cargo --version 2>/dev/null)
KEYS ?= ask
BUILD ?= ask

.PHONY: all push help check-binaries vim-features configuration ca fmt lint test check build install
.NOTPARALLEL: all

all: check-binaries vim-features configuration ca build # Check dependencies, install config, generate CA, build
push: check lint test fmt # Run all development checks

help: # Show help for each of the Makefile recipes.
	@grep -E '^[a-zA-Z0-9_-]+:.*#' "$(MAKEFILE_PATH)" | sort | while IFS= read -r l; do \
		target=$$(printf '%s\n' "$$l" | cut -f 1 -d':'); \
		desc=$$(printf '%s\n' "$$l" | cut -f 2- -d'#'); \
		printf '\033[1;32m%s\033[00m:%s\n' "$$target" "$$desc"; \
	done

check-binaries: # Check required binaries
	@sh "$(mkscripts)/check_binaries.sh"

vim-features: # Check for vim features
	@sh "$(mkscripts)/check_vim_features.sh"

configuration: # Copy configuration
	@sh "$(mkscripts)/confirm.sh" KEYS "$(KEYS)" "Copy zxc's keymap configuration ? [y/N] "; \
	rc=$$?; \
	case $$rc in \
	0) sh "$(mkscripts)/zxc_config.sh" && sh "$(mkscripts)/vim_config.sh" && sh "$(mkscripts)/vim_ft_config.sh" ;; \
	1) sh "$(mkscripts)/zxc_config.sh" && echo "Configuration not copied." ;; \
	*) exit $$rc ;; \
	esac

ca: # Generate ca certificate
	@sh "$(mkscripts)/ca.sh"

fmt: # Run cargo fmt
	@echo "Formatting....."
	@cargo +nightly fmt --all --check

lint: # Run cargo clippy
	@echo "Linting....."
	@cargo clippy --workspace --all-targets --all-features -- -Dwarnings

test: # Run cargo nextest
	@echo "Running tests....."
	@cargo nextest r

check: # Run cargo check
	@echo "Checking....."
	@cargo check --workspace --all-targets --all-features

build: # Build binary
	@sh "$(mkscripts)/confirm.sh" BUILD "$(BUILD)" "Build Binaries ? [y/N] "; \
	rc=$$?; \
	case $$rc in \
	0) \
		if [ -z "$(CARGO-VERSION)" ]; then \
			echo "cargo not found. Cannot build binaries. Install cargo or download binaries from github release"; \
			exit 1; \
		fi; \
		echo "Building....."; \
		cargo build --release ;; \
	1) echo "Binaries not built. Download binaries from github release" ;; \
	*) exit $$rc ;; \
	esac

install: # Build release binary
	@cargo build -r
