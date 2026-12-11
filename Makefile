.PHONY: check test fmt clippy run secrets
check: secrets fmt clippy test
fmt:
	cargo fmt --all -- --check
clippy:
	cargo clippy --workspace --all-targets -- -D warnings
test:
	cargo test --workspace
run:
	cargo run -p va-server
secrets:
	scripts/check-secrets.sh
