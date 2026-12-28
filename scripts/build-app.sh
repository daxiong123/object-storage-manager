#!/usr/bin/env bash
# 一键构建并打包 Stratum.app（macOS），产出 Homebrew cask 可安装的 zip。
#
# 用法：
#   ./scripts/build-app.sh           # release 构建 + 打包
#   ./scripts/build-app.sh --rebuild # 强制重新构建
#   ./scripts/build-app.sh --no-build  # 仅用现有 target/release 二进制打包
#
# 可选环境变量（有证书时提供；不设 = ad-hoc，应用内自动更新仍可用）：
#   CODESIGN_IDENTITY="Developer ID Application: ..."   # 不设 = 保持 ad-hoc 签名
#   NOTARY_PROFILE="stratum-notary"                     # xcrun notarytool 的 keychain profile
#
# 产物：
#   dist/Stratum-v{version}-macos-{arch}.zip
#   dist/latest.json                       （自动更新清单，随 zip 一起上传 GitHub Release）
#   本地候选版只写入 dist/rc/{version}/，校验清单为 rc.json，不用于自动更新。
# 脚本会打印该 zip 的 sha256，供 Homebrew cask / latest.json 使用。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# 非交互 shell 通常未加载 rustup 环境，确保能找到 cargo/rustc
if [[ -x "$HOME/.cargo/bin/cargo" ]]; then
 export PATH="$HOME/.cargo/bin:$PATH"
fi

BIN_NAME="Stratum"
CRATE="object-storage-desktop"
ARCH="$(uname -m)" # arm64 / x86_64
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"

if [[ -z "$VERSION" ]]; then
  echo "错误：无法从 Cargo.toml 解析版本号" >&2
  exit 1
fi

DIST_DIR="dist"
MANIFEST_NAME="latest.json"
SHORT_VERSION="$VERSION"
BUILD_VERSION="$VERSION"
if [[ "$VERSION" =~ ^([0-9]+[.][0-9]+[.][0-9]+)-rc[.]([1-9][0-9]{0,2})$ ]]; then
  SHORT_VERSION="${BASH_REMATCH[1]}"
  RC_NUMBER="${BASH_REMATCH[2]}"
  if (( RC_NUMBER > 255 )); then
    echo "错误：候选版序号必须在 1 到 255 之间" >&2
    exit 1
  fi
  BUILD_VERSION="${SHORT_VERSION}fc${RC_NUMBER}"
  DIST_DIR="dist/rc/$VERSION"
  MANIFEST_NAME="rc.json"
elif [[ ! "$VERSION" =~ ^[0-9]+[.][0-9]+[.][0-9]+$ ]]; then
  echo "错误：打包仅支持 x.y.z 或 x.y.z-rc.N，实际为 $VERSION" >&2
  exit 1
fi

BUILD=1
case "${1:-}" in
  "" | "--rebuild") BUILD=1 ;;
  "--no-build") BUILD=0 ;;
  *) echo "未知参数：${1:-}（支持 --rebuild / --no-build）" >&2; exit 1 ;;
esac

APP_BUNDLE="$DIST_DIR/Stratum.app"
# 资产名带 `v`：Homebrew cask 的 URL 用的是 `Stratum-v#{version}-...`，
# 三者（脚本产物 / release 资产 / cask URL）必须同名，否则 cask 会指向不存在的文件。
ZIP_FILE="$DIST_DIR/Stratum-v${VERSION}-macos-${ARCH}.zip"

echo "==> 版本 : $VERSION"
echo "==> 架构 : $ARCH"
echo "==> 目标 : $ZIP_FILE"

# 1. 构建 release 二进制
if [[ "$BUILD" == "1" ]]; then
  echo "==> cargo build --release --locked -p $CRATE"
  cargo build --release --locked -p "$CRATE"
else
  echo "==> 跳过构建，使用现有 target/release/$BIN_NAME"
fi

BIN="target/release/$BIN_NAME"
if [[ ! -x "$BIN" ]]; then
  echo "错误：找不到 ${BIN}，请先构建" >&2
  exit 1
fi

# 2. 组装 .app 目录结构
rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

echo "==> 拷贝二进制"
cp "$BIN" "$APP_BUNDLE/Contents/MacOS/$BIN_NAME"
strip -x "$APP_BUNDLE/Contents/MacOS/$BIN_NAME"

# 3. 生成浅/深双模图标（优先用 Xcode actool 编译 Assets.car + AppIcon.icns；
#    无 Xcode 时回退 iconutil 仅产出 AppIcon.icns，运行时仍由应用内双模 PNG 同步 Dock 图标）
ICON_LIGHT="crates/ui/assets/app-icon-light.png"
ICON_DARK="crates/ui/assets/app-icon-dark.png"
ICON_TMP="$(mktemp -d)"
trap 'rm -rf "$ICON_TMP"' EXIT

if xcrun --find actool >/dev/null 2>&1; then
  echo "==> 编译双模 AppIcon（Assets.car + AppIcon.icns）"
  XCASSETS="$ICON_TMP/Assets.xcassets"
  APPICONSET="$XCASSETS/AppIcon.appiconset"
  mkdir -p "$APPICONSET"
  for sz in 16 32 64 128 256 512 1024; do
    sips -z "$sz" "$sz" "$ICON_LIGHT" --out "$APPICONSET/light_${sz}.png" >/dev/null
    sips -z "$sz" "$sz" "$ICON_DARK" --out "$APPICONSET/dark_${sz}.png" >/dev/null
  done
  printf '{ "info": { "author": "xcode", "version": 1 } }\n' > "$XCASSETS/Contents.json"
  cat > "$APPICONSET/Contents.json" <<'JSON'
{
  "images": [
    { "filename": "light_16.png",   "idiom": "mac", "scale": "1x", "size": "16x16" },
    { "filename": "light_32.png",   "idiom": "mac", "scale": "2x", "size": "16x16" },
    { "filename": "light_32.png",   "idiom": "mac", "scale": "1x", "size": "32x32" },
    { "filename": "light_64.png",   "idiom": "mac", "scale": "2x", "size": "32x32" },
    { "filename": "light_128.png",  "idiom": "mac", "scale": "1x", "size": "128x128" },
    { "filename": "light_256.png",  "idiom": "mac", "scale": "2x", "size": "128x128" },
    { "filename": "light_256.png",  "idiom": "mac", "scale": "1x", "size": "256x256" },
    { "filename": "light_512.png",  "idiom": "mac", "scale": "2x", "size": "256x256" },
    { "filename": "light_512.png",  "idiom": "mac", "scale": "1x", "size": "512x512" },
    { "filename": "light_1024.png", "idiom": "mac", "scale": "2x", "size": "512x512" },
    { "appearances": [{ "appearance": "luminosity", "value": "dark" }], "filename": "dark_16.png",   "idiom": "mac", "scale": "1x", "size": "16x16" },
    { "appearances": [{ "appearance": "luminosity", "value": "dark" }], "filename": "dark_32.png",   "idiom": "mac", "scale": "2x", "size": "16x16" },
    { "appearances": [{ "appearance": "luminosity", "value": "dark" }], "filename": "dark_32.png",   "idiom": "mac", "scale": "1x", "size": "32x32" },
    { "appearances": [{ "appearance": "luminosity", "value": "dark" }], "filename": "dark_64.png",   "idiom": "mac", "scale": "2x", "size": "32x32" },
    { "appearances": [{ "appearance": "luminosity", "value": "dark" }], "filename": "dark_128.png",  "idiom": "mac", "scale": "1x", "size": "128x128" },
    { "appearances": [{ "appearance": "luminosity", "value": "dark" }], "filename": "dark_256.png",  "idiom": "mac", "scale": "2x", "size": "128x128" },
    { "appearances": [{ "appearance": "luminosity", "value": "dark" }], "filename": "dark_256.png",  "idiom": "mac", "scale": "1x", "size": "256x256" },
    { "appearances": [{ "appearance": "luminosity", "value": "dark" }], "filename": "dark_512.png",  "idiom": "mac", "scale": "2x", "size": "256x256" },
    { "appearances": [{ "appearance": "luminosity", "value": "dark" }], "filename": "dark_512.png",  "idiom": "mac", "scale": "1x", "size": "512x512" },
    { "appearances": [{ "appearance": "luminosity", "value": "dark" }], "filename": "dark_1024.png", "idiom": "mac", "scale": "2x", "size": "512x512" }
  ],
  "info": { "author": "xcode", "version": 1 }
}
JSON
  xcrun actool "$XCASSETS" \
    --compile "$APP_BUNDLE/Contents/Resources" \
    --platform macosx \
    --minimum-deployment-target 14.0 \
    --app-icon AppIcon \
    --output-partial-info-plist "$ICON_TMP/partial.plist" >/dev/null
else
  echo "==> 生成 AppIcon.icns（未检测到 Xcode actool，使用 iconutil 回退）"
  ICONSET_DIR="$ICON_TMP/AppIcon.iconset"
  mkdir -p "$ICONSET_DIR"
  for spec in \
    "16 icon_16x16.png" \
    "32 icon_16x16@2x.png" \
    "32 icon_32x32.png" \
    "64 icon_32x32@2x.png" \
    "128 icon_128x128.png" \
    "256 icon_128x128@2x.png" \
    "256 icon_256x256.png" \
    "512 icon_256x256@2x.png" \
    "512 icon_512x512.png" \
    "1024 icon_512x512@2x.png"; do
    size="${spec%% *}"
    name="${spec##* }"
    sips -z "$size" "$size" "$ICON_LIGHT" --out "$ICONSET_DIR/$name" >/dev/null
  done
  iconutil -c icns "$ICONSET_DIR" -o "$APP_BUNDLE/Contents/Resources/AppIcon.icns"
fi

# 4. macOS 版本号与候选构建号分开写入，保留完整的语义版本。
echo "==> 写入 Info.plist / PkgInfo"
sed -e "s/__VERSION__/$VERSION/g" \
    -e "s/__SHORT_VERSION__/$SHORT_VERSION/g" \
    -e "s/__BUILD_VERSION__/$BUILD_VERSION/g" \
    scripts/Info.plist.in > "$APP_BUNDLE/Contents/Info.plist"
plutil -lint "$APP_BUNDLE/Contents/Info.plist"
printf 'APPL????' > "$APP_BUNDLE/Contents/PkgInfo"

# 5. 代码签名（默认 ad-hoc；正式发布用 CODESIGN_IDENTITY 走 Developer ID）
SIGN_IDENTITY="${CODESIGN_IDENTITY:--}"
NOTARY_PROFILE="${NOTARY_PROFILE:-}"
if [[ "$SIGN_IDENTITY" == "-" ]]; then
  echo "==> 代码签名（ad-hoc）"
  SIGN_ARGS=(--force --deep --sign -)
else
  echo "==> 代码签名（${SIGN_IDENTITY}）"
  SIGN_ARGS=(--force --deep --options runtime --timestamp --sign "$SIGN_IDENTITY")
fi
# 签名失败必须中止：否则会产出一个签名损坏的 zip，并打印一个能被贴进 Cask 的 sha256
if ! codesign "${SIGN_ARGS[@]}" "$APP_BUNDLE"; then
  echo "错误：代码签名失败，中止打包" >&2
  exit 1
fi

# 5.1 可选公证 + Staple（仅签名发布包时使用；ad-hoc 构建跳过）
if [[ -n "$NOTARY_PROFILE" ]]; then
  if [[ "$SIGN_IDENTITY" == "-" ]]; then
    echo "错误：NOTARY_PROFILE 需要同时设置 CODESIGN_IDENTITY" >&2
    exit 1
  fi
  echo "==> 公证（notarytool profile: ${NOTARY_PROFILE}）"
  NOTARY_DIR="$(mktemp -d)"
  NOTARY_ZIP="$NOTARY_DIR/notary.zip"
  ditto -c -k --keepParent "$APP_BUNDLE" "$NOTARY_ZIP"
  if ! xcrun notarytool submit "$NOTARY_ZIP" --keychain-profile "$NOTARY_PROFILE" --wait; then
    echo "错误：公证失败，中止打包" >&2
    rm -rf "$NOTARY_DIR"
    exit 1
  fi
  rm -rf "$NOTARY_DIR"
  if ! xcrun stapler staple "$APP_BUNDLE"; then
    echo "错误：Staple 失败，中止打包" >&2
    exit 1
  fi
fi

# 6. 打包 zip（ditto 保留权限与符号链接）
echo "==> 打包 zip"
rm -f "$ZIP_FILE"
mkdir -p "$DIST_DIR"
ditto -c -k --sequesterRsrc --keepParent "$APP_BUNDLE" "$ZIP_FILE"

# 7. 校验
echo "==> 校验签名与目录结构"
if codesign --verify --deep --strict "$APP_BUNDLE"; then
  echo "  签名校验 OK"
else
  echo "错误：签名校验未通过，中止（不输出 sha256，避免损坏产物被发布）" >&2
  rm -f "$ZIP_FILE"
  exit 1
fi
if [[ "$SIGN_IDENTITY" != "-" ]]; then
  if /usr/sbin/spctl --assess --type execute --ignore-cache --verbose=4 "$APP_BUNDLE"; then
    echo "  公证校验 OK"
  else
    echo "错误：spctl 未通过（需要 Developer ID 签名 + 公证 + Staple），中止打包" >&2
    rm -f "$ZIP_FILE"
    exit 1
  fi
fi
find "$APP_BUNDLE" -type f | sed 's/^/    /'

# 8. 正式更新清单与本地候选版的校验清单分开存放
SHA256="$(shasum -a 256 "$ZIP_FILE" | awk '{print $1}')"
SIZE="$(stat -f%z "$ZIP_FILE")"
MANIFEST_FILE="$DIST_DIR/$MANIFEST_NAME"
cat > "$MANIFEST_FILE" <<EOF
{
  "version": "$VERSION",
  "file": "$(basename "$ZIP_FILE")",
  "sha256": "$SHA256",
  "size": $SIZE,
  "minimum_system_version": "14.0"
}
EOF

echo
echo "==> 产物: $ZIP_FILE"
echo "==> 大小: $(du -h "$ZIP_FILE" | cut -f1)"
echo "==> sha256: $SHA256"
echo "==> 校验清单: $MANIFEST_FILE"
