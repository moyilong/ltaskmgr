PREFIX ?= /usr/local

.PHONY: install
install:
	cargo install --path . --locked --bin ltaskmgr --root "$(PREFIX)" --force
