.PHONY: all test check clean

all: bin/tmux-pluck

bin:
	mkdir -p $@

bin/tmux-pluck: Cargo.toml Cargo.lock $(wildcard src/*.rs) Makefile | bin
	cargo build --release --locked --target-dir target
	cp target/release/tmux-pluck $@.new
	mv $@.new $@

test: all
	cargo test --release --locked
	./tests/terminal.sh

check:
	cargo fmt --check
	cargo clippy --release --locked --all-targets -- -D warnings
	shellcheck pluck.tmux tests/*.sh

clean:
	cargo clean --target-dir target
	rm -f bin/tmux-pluck
