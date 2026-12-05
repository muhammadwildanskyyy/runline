export MACOSX_DEPLOYMENT_TARGET := 14.0

RUST_TARGET := aarch64-apple-darwin
RUST_TARGET_DIR := target/$(RUST_TARGET)/release
UNIFFI_OUT := target/uniffi-swift
MACOS_APP_DIR := macos-app
APP_BUNDLE := target/macos/Runline.app
ENTITLEMENTS := $(MACOS_APP_DIR)/Runline.entitlements
APP_IDENTITY ?=
CLI_BIN := $(RUST_TARGET_DIR)/runline
BRAND_ASSETS_DIR := target/brand-assets
BRAND_ASSETS_STAMP := $(BRAND_ASSETS_DIR)/.stamp

.PHONY: all build rust-build bindings swift-build brand-assets app release check run clean

all: build

build: app

rust-build:
	cargo build --release --target $(RUST_TARGET) -p runline-ffi -p runline-cli

bindings: rust-build
	@mkdir -p $(UNIFFI_OUT) \
		$(MACOS_APP_DIR)/Sources/RunlineApp/Bridges \
		$(MACOS_APP_DIR)/Sources/runline_coreFFI/include \
		$(MACOS_APP_DIR)/Lib
	cargo run -p runline-ffi --bin uniffi-bindgen -- generate \
		--library $(RUST_TARGET_DIR)/librunline_core.dylib \
		--language swift \
		--out-dir $(UNIFFI_OUT)
	cp $(UNIFFI_OUT)/runline_core.swift $(MACOS_APP_DIR)/Sources/RunlineApp/Bridges/runline_core.swift
	cp $(UNIFFI_OUT)/runline_coreFFI.h $(MACOS_APP_DIR)/Sources/runline_coreFFI/include/runline_coreFFI.h
	cp $(UNIFFI_OUT)/runline_coreFFI.modulemap $(MACOS_APP_DIR)/Sources/runline_coreFFI/include/module.modulemap
	cp $(RUST_TARGET_DIR)/librunline_core.a $(MACOS_APP_DIR)/Lib/librunline_core.a

swift-build: bindings
	@mkdir -p target/clang-module-cache
	cd $(MACOS_APP_DIR) && CLANG_MODULE_CACHE_PATH=$(CURDIR)/target/clang-module-cache swift build -c release --arch arm64 --disable-sandbox

$(BRAND_ASSETS_STAMP): assets/logo.png assets/icon.png scripts/generate-brand-assets.sh scripts/render-brand-assets.swift
	./scripts/generate-brand-assets.sh $(BRAND_ASSETS_DIR)
	@touch $(BRAND_ASSETS_STAMP)

brand-assets: $(BRAND_ASSETS_STAMP)

app: swift-build brand-assets
	@mkdir -p $(APP_BUNDLE)/Contents/MacOS $(APP_BUNDLE)/Contents/Resources
	cp $(BRAND_ASSETS_DIR)/AppIcon.icns $(APP_BUNDLE)/Contents/Resources/AppIcon.icns
	cp $(BRAND_ASSETS_DIR)/MenuBarIcon.png $(APP_BUNDLE)/Contents/Resources/MenuBarIcon.png
	cp $(BRAND_ASSETS_DIR)/MenuBarIcon@2x.png $(APP_BUNDLE)/Contents/Resources/MenuBarIcon@2x.png
	BIN_DIR=$$(cd $(MACOS_APP_DIR) && CLANG_MODULE_CACHE_PATH=$(CURDIR)/target/clang-module-cache swift build -c release --arch arm64 --disable-sandbox --show-bin-path) && \
		cp "$$BIN_DIR/RunlineApp" $(APP_BUNDLE)/Contents/MacOS/RunlineApp
	printf '%s\n' \
		'<?xml version="1.0" encoding="UTF-8"?>' \
		'<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">' \
		'<plist version="1.0">' \
		'<dict>' \
		'  <key>CFBundleDevelopmentRegion</key><string>en</string>' \
		'  <key>CFBundleExecutable</key><string>RunlineApp</string>' \
		'  <key>CFBundleIdentifier</key><string>com.runline.app</string>' \
		'  <key>CFBundleIconFile</key><string>AppIcon</string>' \
		'  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>' \
		'  <key>CFBundleName</key><string>Runline</string>' \
		'  <key>CFBundlePackageType</key><string>APPL</string>' \
		'  <key>CFBundleShortVersionString</key><string>0.1.0</string>' \
		'  <key>CFBundleVersion</key><string>1</string>' \
		'  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>' \
		'  <key>LSMinimumSystemVersion</key><string>14.0</string>' \
		'  <key>LSUIElement</key><true/>' \
		'  <key>NSAppleEventsUsageDescription</key><string>Runline uses Apple Events to open container shells and logs in your terminal app and to manage Docker Desktop.</string>' \
		'  <key>NSHighResolutionCapable</key><true/>' \
		'</dict>' \
		'</plist>' > $(APP_BUNDLE)/Contents/Info.plist
	@if [ -n "$(APP_IDENTITY)" ]; then \
		codesign --force --options runtime --entitlements $(ENTITLEMENTS) --sign "$(APP_IDENTITY)" $(APP_BUNDLE); \
	else \
		codesign --force --entitlements $(ENTITLEMENTS) --sign - $(APP_BUNDLE); \
	fi

release: app
	chmod +x scripts/package-release.sh
	./scripts/package-release.sh

check:
	cargo fmt --all -- --check
	cargo clippy --workspace --all-targets -- -D warnings
	cargo test --workspace
	$(MAKE) build

run: app
	open $(APP_BUNDLE)

clean:
	cargo clean
	rm -rf $(MACOS_APP_DIR)/.build $(MACOS_APP_DIR)/Lib $(MACOS_APP_DIR)/Sources/RunlineApp/Bridges $(MACOS_APP_DIR)/Sources/runline_coreFFI/include $(APP_BUNDLE)
