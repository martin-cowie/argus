.PHONY: build run test lint app icon clean

build:
	cargo build

run:
	cargo run

test:
	cargo test

lint:
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings

# macOS only: wraps a release build in dist/Argus.app.
app:
	./scripts/bundle.sh

# Regenerates assets/AppIcon.png from the SVG; needs rsvg-convert (brew install librsvg).
# Apple's icon grid centres 824px of artwork on a 1024px canvas.
icon:
	rsvg-convert --width 824 --height 824 --page-width 1024 --page-height 1024 --left 100 --top 100 \
		--output assets/AppIcon.png assets/AppIcon.svg

clean:
	cargo clean
	rm -rf dist
