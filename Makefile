


target/release/ltaskmgr:
	cargo build -r

install:
	cp target/release/ltaskmgr /usr/local/bin/