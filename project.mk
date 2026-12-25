.PHONY: ffmpeg

setup: ffmpeg

ffmpeg:
	command -v ffmpeg > /dev/null || { \
	  test -n "$(CI)" || { echo "the tests need ffmpeg on the path" >&2; exit 1; }; \
	  case "$$(uname)" in \
	    Linux) sudo apt-get update && sudo apt-get install -y --no-install-recommends ffmpeg ;; \
	    Darwin) brew install ffmpeg ;; \
	    *) choco install ffmpeg --yes --no-progress ;; \
	  esac; \
	}

.PHONY: promise

promise:
	cargo test --release --test cli -- --ignored --nocapture hundreds
