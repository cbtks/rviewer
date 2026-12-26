# コピー元: /home/chiba/git/rmemo/Makefile (コミット 161e005241cbf22e742b22aa837f6badd936e476700eb8b8b45ae914ec2fcf07)
PREFIX ?= $(HOME)/.local
APP_ID := io.github.cbtks.Rviewer
ICONDIR = $(PREFIX)/share/icons/hicolor
ICON_SIZES = 16 32 48 64 128 256
WIN_TARGET := x86_64-pc-windows-gnu

.PHONY: build run test lint check-windows install uninstall install-rv uninstall-rv

build:
	cargo build --workspace

run:
	cargo run -p rviewer --

test:
	cargo test --workspace
	python3 -B -m unittest discover -s tools/rv

lint:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings

check-windows:
	cargo check --workspace --all-targets --target $(WIN_TARGET)
	cargo clippy --workspace --all-targets --target $(WIN_TARGET) -- -D warnings

# sudo 不要。PREFIX (既定 ~/.local) の下へ導入する。
install:
	cargo build --release -p rviewer
	install -Dm755 target/release/rviewer $(PREFIX)/bin/rviewer
	install -Dm644 data/$(APP_ID).desktop $(PREFIX)/share/applications/$(APP_ID).desktop
	for s in $(ICON_SIZES); do \
	  install -Dm644 crates/rviewer/assets/icons/rviewer-$$s.png $(ICONDIR)/$${s}x$${s}/apps/rviewer.png; \
	done
	install -Dm644 crates/rviewer/assets/icons/rviewer.svg $(ICONDIR)/scalable/apps/rviewer.svg
	-update-desktop-database $(PREFIX)/share/applications
	-gtk-update-icon-cache -q -t $(ICONDIR)

uninstall:
	rm -f $(PREFIX)/bin/rviewer
	rm -f $(PREFIX)/share/applications/$(APP_ID).desktop
	for s in $(ICON_SIZES); do rm -f $(ICONDIR)/$${s}x$${s}/apps/rviewer.png; done
	rm -f $(ICONDIR)/scalable/apps/rviewer.svg
	-update-desktop-database $(PREFIX)/share/applications
	-gtk-update-icon-cache -q -t $(ICONDIR)

# rviewer にファイルを開くよう頼むコマンド rv。Claude Code が動くコンピューターで使う (install には含めない)。
# rv の目印 (tools/rv/rv の説明の 1 行目)。これが無いファイルは、ほかのコマンドとみなして触らない。
RV_MARK := rviewer の「MCP」のリソースに、ファイルを開くよう頼むコマンド。

install-rv:
	@f="$(PREFIX)/bin/rv"; if { [ -e "$$f" ] || [ -L "$$f" ]; } && ! grep -qF '$(RV_MARK)' "$$f"; then \
	  echo "エラー: 別の rv があるので、上書きしません: $$f" >&2; exit 1; \
	fi
	install -Dm755 tools/rv/rv $(PREFIX)/bin/rv
	@set -f; IFS=:; for d in $$PATH; do f="$${d:-.}/rv"; \
	  if [ -f "$$f" ] && [ -x "$$f" ] && ! [ "$$f" -ef "$(PREFIX)/bin/rv" ]; then \
	    echo "警告: PATH に別の rv があります: $$f" >&2; \
	  fi; \
	done

uninstall-rv:
	@f="$(PREFIX)/bin/rv"; if [ ! -e "$$f" ] && [ ! -L "$$f" ]; then :; \
	elif grep -qF '$(RV_MARK)' "$$f"; then rm -f "$$f" && echo "削除しました: $$f"; \
	else echo "このリポジトリの rv ではないので、削除しません: $$f" >&2; fi
