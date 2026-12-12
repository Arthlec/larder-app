#!/usr/bin/env bash
# Builds a signed release APK of Larder for arm64 phones, into dist/.
#
# Needs dx 0.7.10, JDK 21, the Android SDK (platform 34, build-tools 34) and
# NDK, and the aarch64-linux-android Rust target (see README → Android), plus
# the signing keystore, whose password is read from the macOS Keychain.
#
# dx signs a release build only when Dioxus.toml has a [bundle.android]
# table with the keystore and its passwords. The table is added for the
# build and removed afterwards, so the password never stays in the file.
# dx also copies the password into the Gradle file it generates, which is
# deleted after the build for the same reason.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
export JAVA_HOME=${JAVA_HOME:-/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home}
export ANDROID_HOME=${ANDROID_HOME:-/opt/homebrew/share/android-commandlinetools}
export ANDROID_NDK_HOME=${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)}
keystore=${LARDER_KEYSTORE:-$HOME/.android/larder-release.jks}
build_tools="$ANDROID_HOME/build-tools/34.0.0"

[ -f "$keystore" ] || { echo "no keystore at $keystore (README → Release APK)" >&2; exit 1; }
password=$(security find-generic-password -s larder-android-keystore -w) || {
    echo "no password in the Keychain under 'larder-android-keystore'" >&2
    exit 1
}
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$root/Cargo.toml" | head -1)

dioxus_toml="$root/crates/app/Dioxus.toml"
generated_gradle="$root/target/dx/larder/release/android/app/app/build.gradle.kts"
backup=$(mktemp)
cp "$dioxus_toml" "$backup"
trap 'cp "$backup" "$dioxus_toml"; rm -f "$backup" "$generated_gradle"' EXIT
# dx 0.7.10 appends jks_file to the workspace root, even an absolute path.
keystore_from_root=$(perl -MFile::Spec -e 'print File::Spec->abs2rel(@ARGV)' "$keystore" "$root")
cat >>"$dioxus_toml" <<EOF

[bundle.android]
jks_file = "$keystore_from_root"
jks_password = "$password"
key_alias = "larder"
key_password = "$password"
EOF

bundle_dir=$(mktemp -d)
cd "$root/crates/app"
# --release on the bundle command itself: dx bundle builds the app again.
dx bundle --platform android --release --locked --package-types apk \
    --target aarch64-linux-android --out-dir "$bundle_dir"

apk=$(find "$bundle_dir" -name '*.apk' | head -1)
[ -n "$apk" ] || { echo "dx produced no APK in $bundle_dir" >&2; exit 1; }

# Rust creates these through JNI only. The release build's code shrinker
# removes them unless they are marked @Keep, and the app then cannot start.
classes=$("$build_tools/dexdump" "$apk" 2>/dev/null | grep "Class descriptor")
for class in LarderKeys LarderReminders ReminderWorker; do
    grep -q "Lcom/larder/reminders/$class;" <<<"$classes" ||
        { echo "the APK lacks com.larder.reminders.$class" >&2; exit 1; }
done

mkdir -p "$root/dist"
out="$root/dist/larder-$version.apk"
cp "$apk" "$out"

"$build_tools/apksigner" verify --print-certs "$out" | grep -E "DN|SHA-256"
shasum -a 256 "$out"
