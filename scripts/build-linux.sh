#!/usr/bin/env bash
set -euo pipefail

usage() {
    printf 'Usage: %s [appimage|deb|rpm|all]\n' "${0##*/}"
}

if [[ $# -gt 1 ]]; then
    usage >&2
    exit 2
fi
case "${1:-appimage}" in
    appimage|deb|rpm) formats=("${1:-appimage}") ;;
    all) formats=(appimage deb rpm) ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
esac

if [[ $(uname -s) != Linux || $(uname -m) != x86_64 || $EUID -eq 0 ]]; then
    printf 'Build as a regular user on Linux x86_64.\n' >&2
    exit 1
fi

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
frontend="$root/frontend"
tauri="$frontend/src-tauri"
work="$root/build/linux"
toolchain="$work/toolchain"
resources="$tauri/resources/linux"
backend_bundle="$resources/onyx-backend"
target=x86_64-unknown-linux-gnu
python_version=3.14.11
python_release=20261215
python_sha=a4077fcbc4043af06bde0e6739bacc660dcbacb52d39d0f69287031f6113d018
requirements="$root/scripts/requirements-linux.lock"

export LC_ALL=C.UTF-8
umask 022
for command in cargo cc pkg-config node npm curl sha256sum tar flock ldd strip; do
    if ! command -v "$command" >/dev/null; then
        printf 'Missing build tool: %s. See README.md.\n' "$command" >&2
        exit 1
    fi
done
if ! node -e 'const [major, minor] = process.versions.node.split(".").map(Number); process.exit(major > 22 || (major === 22 && minor >= 12) ? 0 : 1)'; then
    printf 'Node.js 22.12 or newer is required.\n' >&2
    exit 1
fi
if ! pkg-config --print-errors --exists 'gtk+-3.0 >= 3.24' 'webkit2gtk-4.1 >= 2.40'; then
    printf 'Install the GTK 3 and WebKitGTK 4.1 development packages from README.md.\n' >&2
    exit 1
fi
if ! pkg-config --print-errors --exists ayatana-appindicator3-0.1; then
    printf 'Install the Ayatana AppIndicator development package from docs/building.md.\n' >&2
    exit 1
fi
if [[ ${formats[0]} == appimage ]] && ! command -v patchelf >/dev/null; then
    printf 'AppImage packaging requires patchelf.\n' >&2
    exit 1
fi
printf 'Build host: %s, WebKitGTK %s\n' "$(getconf GNU_LIBC_VERSION)" "$(pkg-config --modversion webkit2gtk-4.1)"

mkdir -p -- "$toolchain" "$resources"
exec 9>"$work/build.lock"
if ! flock -n 9; then
    printf 'A Linux build is already running in this checkout.\n' >&2
    exit 1
fi

python_home="$toolchain/python-$python_version-$python_release"
archive="$python_home.tar.gz"
if [[ ! -f $archive ]]; then
    url="https://github.com/astral-sh/python-build-standalone/releases/download/$python_release"
    url+="/cpython-$python_version%2B$python_release-$target-install_only.tar.gz"
    curl --fail --silent --show-error --location --retry 3 --output "$archive.download" "$url"
    mv -- "$archive.download" "$archive"
fi
printf '%s  %s\n' "$python_sha" "$archive" | sha256sum --check
if [[ ! -x $python_home/bin/python3 ]]; then
    mkdir -p -- "$python_home"
    tar -xzf "$archive" -C "$python_home" --strip-components=1
fi

read -r dependency_hash _ < <(sha256sum "$requirements")
venv="$work/python-$python_version-${dependency_hash:0:12}"
"$python_home/bin/python3" -I -m venv "$venv"
builder="$venv/bin/python"
"$builder" -I -m pip --disable-pip-version-check install \
    --only-binary=:all: --require-hashes -r "$requirements"

cd -- "$root"
engine_target="$work/engine-target"
CARGO_TARGET_DIR="$engine_target" cargo build --locked --release --target "$target" \
    --manifest-path "$root/engine/Cargo.toml"

pack=(
    --onedir --console --clean --noconfirm --noupx --strip
    --name onyx-backend --paths "$root" --distpath "$resources"
    --workpath "$work/pyinstaller" --specpath "$work"
    --collect-submodules uvicorn
)
for distribution in fastapi uvicorn cryptography; do
    pack+=(--recursive-copy-metadata "$distribution")
done
for distribution in httptools websockets python-dotenv PyYAML watchfiles uvloop; do
    pack+=(--copy-metadata "$distribution")
done
PYINSTALLER_CONFIG_DIR="$work/pyinstaller-cache" \
    "$builder" -I -m PyInstaller "${pack[@]}" "$root/scripts/desktop-entrypoint.py"
install -m 755 "$engine_target/$target/release/engine" "$backend_bundle/engine"
chmod 755 "$backend_bundle/onyx-backend"
install -m 644 "$python_home/lib/python${python_version%.*}/LICENSE.txt" "$backend_bundle/LICENSE-Python.txt"

cd -- "$frontend"
npm ci
bundles=$(IFS=,; printf '%s' "${formats[*]}")
tauri_target="$work/tauri-target"
stamp=$(mktemp "$work/bundle-start.XXXXXX")
trap 'rm -f -- "$stamp"' EXIT
CARGO_TARGET_DIR="$tauri_target" npm run tauri -- build --ci --target "$target" \
    --bundles "$bundles" --config src-tauri/tauri.linux-bundle.conf.json -- --locked

printf '\nLinux packages\n'
for format in "${formats[@]}"; do
    extension=$format
    if [[ $format == appimage ]]; then
        extension=AppImage
    fi
    directory="$tauri_target/$target/release/bundle/$format"
    mapfile -d '' -t artifacts < <(find "$directory" -maxdepth 1 -type f -name "*.$extension" -newer "$stamp" -print0)
    if [[ ${#artifacts[@]} -ne 1 ]]; then
        printf 'Expected one new .%s package in %s.\n' "$extension" "$directory" >&2
        exit 1
    fi
    stat --printf '%n (%s bytes)\n' "${artifacts[0]}"
done
