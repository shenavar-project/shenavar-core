# The core of Shenavar: common tasks. `make` or `make help` lists them.
# There is no CI on every push: run `make ci` before committing. Each app's `make ci` runs this one
# too (the core is its `core/` submodule), and their release workflows run those first.

SHELL := bash
.DEFAULT_GOAL := help

VERSION := $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
MOCK_PORT ?= 8787
export MOCK_PORT

.PHONY: help
help: ## List the targets
	@awk 'BEGIN {FS = ":.*## "} /^##@/ {printf "\n%s\n", substr($$0, 5)} /^[a-z0-9-]+:.*## / {printf "  \033[36m%-16s\033[0m %s\n", $$1, $$2}' $(MAKEFILE_LIST)

##@ Checks

.PHONY: ci
ci: fmt-check lint test contract ## Everything CI checks

.PHONY: fmt
fmt: ## Format all code
	cargo fmt --all

.PHONY: fmt-check
fmt-check: ## Fail if code isn't formatted
	cargo fmt --all --check

.PHONY: lint
lint: ## Clippy on the workspace
	cargo clippy --workspace --all-targets -- -D warnings

.PHONY: test
test: ## All tests
	cargo test --workspace --no-fail-fast

.PHONY: test-rules
test-rules: ## Only the rules crate (add T=name to filter)
	cargo test -p rules $(T)

.PHONY: contract
contract: ## Contract suite against the mock, in sim and replay mode
	scripts/with-mock.sh --mode sim -- cargo test -p provider-elmosanat --test contract
	scripts/with-mock.sh --mode replay --fixtures fixtures/elmosanat-html -- \
		cargo test -p provider-elmosanat --test contract

.PHONY: fixtures
fixtures: ## Regenerate fixtures/mehr-1405 from the mock's personas
	cargo run -p mock-elmosanat -- --dump-fixtures fixtures/mehr-1405

.PHONY: es-schema
es-schema: ## Regenerate docs/elmosanat-es-schema.md from the new system's captured answers
	python3 -I scripts/es-schema.py fixtures/elmosanat-es-json > docs/elmosanat-es-schema.md

##@ Run

.PHONY: mock
mock: ## Fake server on 127.0.0.1:8787 (MOCK_PORT=…), sim mode, password demo
	cargo run -p mock-elmosanat -- --mode sim --port $(MOCK_PORT)

.PHONY: mock-replay
mock-replay: ## Fake server replaying the old site's captured pages
	cargo run -p mock-elmosanat -- --mode replay --fixtures fixtures/elmosanat-html --port $(MOCK_PORT)

.PHONY: mock-es
mock-es: ## Fake server replaying the new system's captured answers (any user; `wrong` is refused)
	cargo run -p mock-elmosanat -- --mode es-replay --fixtures fixtures/elmosanat-es-json --port $(MOCK_PORT)

.PHONY: office-check
office-check: ## Office only: login smoke test against the real server (ELMO_BASE_URL=https://…)
	python3 -I scripts/office-check.py

.PHONY: version
version: ## Print the core's version
	@echo $(VERSION)
