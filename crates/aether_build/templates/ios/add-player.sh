#!/bin/sh
# Xcode runs this to put the player into the app.
set -e
ready="$PROJECT_DIR/player/$PLATFORM_NAME/player"
if [ -f "$ready" ]; then
    cp "$ready" "$TARGET_BUILD_DIR/$EXECUTABLE_PATH"
    chmod +x "$TARGET_BUILD_DIR/$EXECUTABLE_PATH"
    exit 0
fi
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
case "$PLATFORM_NAME" in
    iphonesimulator) target=aarch64-apple-ios-sim ;;
    *) target=aarch64-apple-ios ;;
esac
if [ ! -f "$AETHER_SOURCE/apps/aether_runtime/Cargo.toml" ]; then
    echo "error: set the build setting AETHER_SOURCE to the folder of Aether's source code"
    exit 1
fi
# This names the SDK for iPhones, but parts of the build run on the Mac.
unset SDKROOT
export CARGO_TARGET_DIR="$PROJECT_TEMP_DIR/player"
rustup target add "$target"
cd "$AETHER_SOURCE"
cargo build --locked --release -p aether_runtime --bin aether_runtime {{features}} --target "$target"
cp "$CARGO_TARGET_DIR/$target/release/aether_runtime" "$TARGET_BUILD_DIR/$EXECUTABLE_PATH"
