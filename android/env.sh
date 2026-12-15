# Android build tools (outside the project, in Android Studio's usual place ~/Android).
# Any of these can be set before sourcing this file to use other copies.
export ANDROID_SDK_ROOT="${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}"
export ANDROID_HOME="$ANDROID_SDK_ROOT"
export ANDROID_NDK="${ANDROID_NDK:-$ANDROID_SDK_ROOT/ndk/27.2.12479018}"
export ANDROID_AVD_HOME="${ANDROID_AVD_HOME:-$HOME/Android/avd}"
export JAVA_HOME="${JAVA_HOME:-$HOME/Android/jdk}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/Android/rustup}"
export CARGO_HOME="${CARGO_HOME:-$HOME/Android/cargo}"
export PATH="$CARGO_HOME/bin:$JAVA_HOME/bin:$ANDROID_SDK_ROOT/cmdline-tools/latest/bin:$ANDROID_SDK_ROOT/platform-tools:$ANDROID_SDK_ROOT/emulator:$PATH"
