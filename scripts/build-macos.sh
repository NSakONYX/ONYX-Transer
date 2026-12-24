#!/usr/bin/env bash
set -euo pipefail

usage() {
    printf 'Usage: %s [aarch64-apple-darwin|x86_64-apple-darwin] [--test]\n' "${0##*/}"
}

if [[ ${1:-} == --help || ${1:-} == -h ]]; then
    usage
    exit 0
fi
if [[ $# -gt 2 || (${2:-} != "" && ${2:-} != --test) ]]; then
    usage >&2
    exit 2
fi
if [[ $(uname -s) != Darwin || $EUID -eq 0 ]]; then
    printf 'Build as a regular user on macOS.\n' >&2
    exit 1
fi

architecture=$(uname -m)
case "$architecture" in
    arm64)
        native_target=aarch64-apple-darwin
        dmg_arch=aarch64
        node_arch=arm64
        python_sha=1484d8e95022ead98930a7adb668a33f318c23e99ac148b416d8b9c31f37fcd9
        ;;
    x86_64)
        native_target=x86_64-apple-darwin
        dmg_arch=x64
        node_arch=x64
        python_sha=addf05290dabf0e21a07d7e623529e5beda6df65d1e7b8d3118a04e5862be4c4
        ;;
    *) printf 'Unsupported macOS architecture: %s\n' "$architecture" >&2; exit 1 ;;
esac
target="${1:-$native_target}"
if [[ $target != "$native_target" || $(sysctl -n sysctl.proc_translated 2>/dev/null || true) == 1 ]]; then
    printf 'Build %s on a native runner of that architecture (host: %s).\n' "$target" "$native_target" >&2
    exit 1
fi

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
frontend="$root/frontend"
tauri="$frontend/src-tauri"
work="$root/build/macos/$target"
toolchain="$work/toolchain"
resources="$tauri/resources/macos"
requirements="$root/scripts/requirements-macos.lock"
python_version=3.14.11
python_release=20261215
bundle_config="$tauri/tauri.macos-bundle.conf.json"

umask 022
for command in cargo node npm curl shasum tar xcrun codesign hdiutil; do
    if ! command -v "$command" >/dev/null; then
        printf 'Missing build tool: %s. See README.md.\n' "$command" >&2
        exit 1
    fi
done
if ! node -e 'const [major, minor] = process.versions.node.split(".").map(Number); process.exit(process.arch === process.argv[1] && (major > 22 || (major === 22 && minor >= 12)) ? 0 : 1)' "$node_arch"; then
    printf 'Native Node.js 22.12 or newer is required.\n' >&2
    exit 1
fi
xcrun --sdk macosx --show-sdk-path
if [[ $architecture == x86_64 ]]; then
    openssl_dir="${OPENSSL_DIR:-}"
    if [[ -z $openssl_dir ]] && command -v brew >/dev/null; then
        openssl_dir=$(brew --prefix openssl@3)
    fi
    if [[ ! -f $openssl_dir/lib/libcrypto.a || ! -f $openssl_dir/lib/libssl.a ]]; then
        printf 'Intel builds require OpenSSL static libraries. Install openssl@3 or set OPENSSL_DIR.\n' >&2
        exit 1
    fi
fi

export MACOSX_DEPLOYMENT_TARGET
MACOSX_DEPLOYMENT_TARGET=$(node -p 'require(process.argv[1]).bundle.macOS.minimumSystemVersion' "$bundle_config")
export APPLE_SIGNING_IDENTITY="${APPLE_SIGNING_IDENTITY:--}"
if [[ $APPLE_SIGNING_IDENTITY == - ]]; then
    unset APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID \
        APPLE_API_KEY APPLE_API_ISSUER APPLE_API_KEY_PATH
fi

mkdir -p -- "$toolchain" "$resources"
lock="$root/build/macos/build.lock"
if ! mkdir -- "$lock"; then
    printf 'A macOS build lock exists at %s.\n' "$lock" >&2
    exit 1
fi
unpacked=
cleanup() {
    if [[ -n $unpacked ]]; then
        rm -rf -- "$unpacked"
    fi
    rmdir -- "$lock"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

python_home="$toolchain/python-$python_version-$python_release"
archive="$python_home.tar.gz"
if [[ ! -f $archive ]]; then
    url="https://github.com/astral-sh/python-build-standalone/releases/download/$python_release"
    url+="/cpython-$python_version%2B$python_release-$target-install_only.tar.gz"
    curl --fail --silent --show-error --location --retry 3 --output "$archive.download" "$url"
    printf '%s  %s\n' "$python_sha" "$archive.download" | shasum -a 256 --check
    mv -- "$archive.download" "$archive"
else
    printf '%s  %s\n' "$python_sha" "$archive" | shasum -a 256 --check
fi
if [[ ! -d $python_home ]]; then
    unpacked=$(mktemp -d "$toolchain/unpack.XXXXXX")
    tar -xzf "$archive" -C "$unpacked" --strip-components=1
    mv -- "$unpacked" "$python_home"
    unpacked=
fi

read -r dependency_hash _ < <(shasum -a 256 "$requirements")
venv="$work/python-$python_version-${dependency_hash:0:12}"
"$python_home/bin/python3" -I -m venv "$venv"
builder="$venv/bin/python"
pip_install=("$builder" -I -m pip --disable-pip-version-check install --only-binary=:all: --require-hashes)
if [[ $architecture == x86_64 ]]; then
    # Intel wheels are unavailable for this cryptography release. Install its
    # pinned build dependencies before building the pinned sdist with OpenSSL.
    sed '/^cryptography==/d' "$requirements" > "$work/requirements-build.lock"
    sed -n '/^cryptography==/p' "$requirements" > "$work/requirements-cryptography.lock"
    "${pip_install[@]}" -r "$work/requirements-build.lock"
    PATH="$venv/bin:$PATH" OPENSSL_DIR="$openssl_dir" OPENSSL_STATIC=1 \
        "${pip_install[@]}" --no-binary=cryptography --no-build-isolation --no-cache-dir \
        --no-deps --force-reinstall -r "$work/requirements-cryptography.lock"
else
    "${pip_install[@]}" -r "$requirements"
fi

cd -- "$root"
engine_target="$work/engine-target"
CARGO_TARGET_DIR="$engine_target" cargo build --locked --release --target "$target" \
    --manifest-path "$root/engine/Cargo.toml"
engine="$engine_target/$target/release/engine"

PYINSTALLER_CONFIG_DIR="$work/pyinstaller-cache" PYINSTALLER_STRICT_BUNDLE_CODESIGN_ERROR=1 \
    "$builder" -I -m PyInstaller --clean --noconfirm --distpath "$resources" \
    --workpath "$work/pyinstaller" "$root/scripts/macos-backend.spec" -- "$architecture" "$engine"

cd -- "$frontend"
npm ci
tauri_target="$work/tauri-target"
CI=true CARGO_TARGET_DIR="$tauri_target" npm run tauri -- build --ci --target "$target" \
    --bundles dmg --config "$bundle_config" -- --locked

product=$(node -p 'require(process.argv[1]).productName' "$tauri/tauri.conf.json")
version=$(node -p 'require(process.argv[1]).version' "$tauri/tauri.conf.json")
bundle_dir="$tauri_target/$target/release/bundle"
dmg="$bundle_dir/dmg/${product}_${version}_${dmg_arch}.dmg"
verify=("$dmg" "$architecture" "$product.app" "$MACOSX_DEPLOYMENT_TARGET")
if [[ ${2:-} == --test ]]; then
    verify+=(--smoke)
fi
"$builder" -I "$root/scripts/verify-macos.py" "${verify[@]}"

if [[ ${2:-} == --test ]]; then
    npm test
    CARGO_TARGET_DIR="$tauri_target" cargo test --locked --release --target "$target" \
        --manifest-path "$tauri/Cargo.toml" --features tauri/custom-protocol
    CARGO_TARGET_DIR="$engine_target" cargo test --locked --release --target "$target" \
        --manifest-path "$root/engine/Cargo.toml"
    cd -- "$root"
    ONYX_ENGINE_PATH="$engine" "$builder" -B -m unittest -v \
        backend.tests.test_desktop.ManagedBackendTests.test_port_authentication_and_controlled_shutdown \
        backend.tests.test_desktop.ManagedBackendTests.test_parent_eof_releases_profile \
        backend.tests.test_desktop.ManagedBackendTests.test_profile_collision_and_initialization_failure \
        backend.tests.test_desktop.ManagedBackendTests.test_ephemeral_ports_and_bind_conflict \
        backend.tests.test_history_settings.DatabaseHistoryTests \
        backend.tests.test_history_settings.HistorySettingsApiTests.test_query_validation_history_and_settings_survive_reopen \
        backend.tests.test_pairing.SecurityTests
fi

printf '\nmacOS package\n'
stat -f '%N (%z bytes)' "$dmg"
