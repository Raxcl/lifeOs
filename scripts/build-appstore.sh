#!/usr/bin/env bash
# Mac App Store 打包脚本
#
# 完整流程：
#   1. 以 MAS 配置（App Sandbox entitlements + Apple Distribution 证书）构建 .app
#      —— 通过临时 config overlay 注入，不污染 tauri.conf.json，普通 DMG 构建不受影响
#   2. 把 syncthing sidecar 从 Contents/MacOS 移到 Contents/Helpers
#      （App Store 校验不允许 Contents/MacOS 出现主程序之外的可执行文件）
#   3. 用 inherit entitlements 重签 sidecar，嵌入 provisioning profile，整包重签
#   4. productbuild 生成 .pkg 并用 Mac Installer Distribution 证书签名
#
# 用法：
#   APPLE_DIST_IDENTITY="Apple Distribution: 张三 (TEAMID123)" \
#   MAC_INSTALLER_IDENTITY="Mac Installer Distribution: 张三 (TEAMID123)" \
#   PROVISIONING_PROFILE="$HOME/Downloads/LifeOS_MAS.provisionprofile" \
#   bash scripts/build-appstore.sh
#
# 可选参数：
#   --skip-build    跳过 tauri build，只对已有 .app 重签并打 pkg
#
# 证书准备（一次性）：
#   - 加入 Apple Developer Program（$99/年）
#   - Xcode → Settings → Accounts → Manage Certificates 创建：
#     "Apple Distribution" 和 "Mac Installer Distribution"
#   - developer.apple.com → Profiles 创建 "Mac App Store" 类型的 profile
#     （App ID 需与 tauri.conf.json 的 identifier 一致：com.lifeos.morning-journal）
#
# 架构说明：
#   当前 binaries/ 只有 arm64 syncthing，产出 Apple Silicon 专版（MAS 允许）。
#   如需支持 Intel：下载 syncthing-macos-amd64 放入 binaries/，
#   并在下方 tauri build 命令追加 --target universal-apple-darwin。
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT_DIR="$SCRIPT_DIR/.."
DESKTOP_DIR="$ROOT_DIR/desktop"
SRC_TAURI_DIR="$DESKTOP_DIR/src-tauri"

SKIP_BUILD=false
[[ "${1:-}" == "--skip-build" ]] && SKIP_BUILD=true

: "${APPLE_DIST_IDENTITY:?请设置 APPLE_DIST_IDENTITY，例如 \"Apple Distribution: 张三 (TEAMID123)\"}"
: "${MAC_INSTALLER_IDENTITY:?请设置 MAC_INSTALLER_IDENTITY，例如 \"Mac Installer Distribution: 张三 (TEAMID123)\"}"
: "${PROVISIONING_PROFILE:?请设置 PROVISIONING_PROFILE 为 Mac App Store 类型描述文件的路径}"

ENTITLEMENTS="$SRC_TAURI_DIR/entitlements.plist"
SIDECAR_ENTITLEMENTS="$SRC_TAURI_DIR/entitlements.sidecar.plist"

for f in "$ENTITLEMENTS" "$SIDECAR_ENTITLEMENTS" "$PROVISIONING_PROFILE"; do
  [[ -f "$f" ]] || { echo "❌ 缺少文件：$f"; exit 1; }
done

# ---------- 0. 前置检查 ----------
echo "==> 检查签名身份..."
CODE_SIGNING_IDENTITIES=$(security find-identity -v -p codesigning)
if ! grep -qF "$APPLE_DIST_IDENTITY" <<< "$CODE_SIGNING_IDENTITIES"; then
  echo "❌ 钥匙串中找不到签名身份：$APPLE_DIST_IDENTITY"
  echo "可用身份："
  echo "$CODE_SIGNING_IDENTITIES"
  exit 1
fi
INSTALLER_IDENTITIES=$(security find-identity -v)
if ! grep -qF "$MAC_INSTALLER_IDENTITY" <<< "$INSTALLER_IDENTITIES"; then
  echo "❌ 钥匙串中找不到签名身份：$MAC_INSTALLER_IDENTITY"
  echo "可用身份："
  echo "$INSTALLER_IDENTITIES"
  exit 1
fi

echo "==> 检查描述文件..."
PROFILE_PLIST=$(security cms -D -i "$PROVISIONING_PROFILE")
PROFILE_NAME=$(plutil -extract Name raw -o - - <<< "$PROFILE_PLIST" 2>/dev/null || echo "未知")
PROFILE_APP_ID=$(plutil -extract Entitlements json -o - - <<< "$PROFILE_PLIST" 2>/dev/null | node -e 'console.log(JSON.parse(require("fs").readFileSync(0, "utf8"))["com.apple.application-identifier"])' || echo "未知")
echo "    名称: $PROFILE_NAME"
echo "    App ID: $PROFILE_APP_ID"
if [[ "$PROFILE_APP_ID" != *"com.lifeos.morning-journal"* ]]; then
  echo "❌ 描述文件的 App ID 与项目 identifier (com.lifeos.morning-journal) 不匹配"
  exit 1
fi

# ---------- 1. 构建 ----------
if ! $SKIP_BUILD; then
  # 生成 MAS 专用 config overlay（构建后自动删除）
  OVERLAY="$SRC_TAURI_DIR/tauri.appstore.local.json"
  node -e '
    const fs = require("fs");
    const [out, identity, entitlements] = process.argv.slice(1);
    fs.writeFileSync(out, JSON.stringify({
      bundle: {
        targets: ["app"],
        macOS: { signingIdentity: identity, entitlements }
      }
    }, null, 2) + "\n");
  ' "$OVERLAY" "$APPLE_DIST_IDENTITY" "$ENTITLEMENTS"
  trap 'rm -f "$OVERLAY"' EXIT

  echo "==> 开始 MAS 构建（tauri:build:mac，含自动递增版本号）..."
  (cd "$DESKTOP_DIR" && npm run tauri:build:mac -- --config "$OVERLAY")
fi

# ---------- 2. 定位构建产物 ----------
APP_PATH=$(ls -dt "$SRC_TAURI_DIR"/target/release/bundle/macos/*.app 2>/dev/null | head -1)
[[ -n "$APP_PATH" ]] || { echo "❌ 未找到 .app 构建产物"; exit 1; }
echo "==> 构建产物：$APP_PATH"
/usr/libexec/PlistBuddy -c "Set :LSMinimumSystemVersion 12.0" "$APP_PATH/Contents/Info.plist"

# ---------- 3. sidecar 移至 Contents/Helpers ----------
HELPERS_DIR="$APP_PATH/Contents/Helpers"
SIDECAR_SRC="$APP_PATH/Contents/MacOS/syncthing"
SIDECAR_PATH="$HELPERS_DIR/syncthing"
if [[ -f "$SIDECAR_SRC" ]]; then
  mkdir -p "$HELPERS_DIR"
  mv "$SIDECAR_SRC" "$SIDECAR_PATH"
  echo "==> syncthing 已移至 Contents/Helpers/"
fi
[[ -f "$SIDECAR_PATH" ]] || { echo "❌ Contents/Helpers/syncthing 不存在"; exit 1; }

# ---------- 4. 重签 sidecar（继承主应用沙盒） ----------
echo "==> 重签 syncthing（inherit entitlements）..."
codesign --force --sign "$APPLE_DIST_IDENTITY" \
  --entitlements "$SIDECAR_ENTITLEMENTS" \
  --timestamp=none \
  "$SIDECAR_PATH"

# ---------- 5. 嵌入描述文件 ----------
cp "$PROVISIONING_PROFILE" "$APP_PATH/Contents/embedded.provisionprofile"
chmod 0644 "$APP_PATH/Contents/embedded.provisionprofile"
xattr -d com.apple.quarantine "$APP_PATH/Contents/embedded.provisionprofile" 2>/dev/null || true

# ---------- 6. 整包重签（bundle 内容变更后必须重签） ----------
echo "==> 重签整个 .app（App Sandbox entitlements）..."
codesign --force --sign "$APPLE_DIST_IDENTITY" \
  --entitlements "$ENTITLEMENTS" \
  --timestamp=none \
  "$APP_PATH"

# ---------- 7. 校验 ----------
echo "==> 校验签名与 entitlements..."
codesign --verify --strict --verbose=2 "$APP_PATH"
APP_ENTITLEMENTS=$(codesign -d --entitlements :- "$APP_PATH" 2>/dev/null)
grep -q "com.apple.security.app-sandbox" <<< "$APP_ENTITLEMENTS" \
  || { echo "❌ 主应用 entitlements 缺少 app-sandbox"; exit 1; }
codesign -d --entitlements :- "$SIDECAR_PATH" 2>/dev/null | grep -q "com.apple.security.inherit" \
  || { echo "❌ sidecar entitlements 缺少 inherit"; exit 1; }
[[ -f "$APP_PATH/Contents/embedded.provisionprofile" ]] \
  || { echo "❌ 缺少 embedded.provisionprofile"; exit 1; }

# ---------- 8. 生成 pkg ----------
APP_NAME=$(basename "$APP_PATH" .app)
VERSION=$(node -e "console.log(require('$DESKTOP_DIR/package.json').version)")
PKG_PATH="$SRC_TAURI_DIR/target/release/bundle/macos/${APP_NAME}_${VERSION}_MAS.pkg"
echo "==> productbuild 生成安装包..."
productbuild --component "$APP_PATH" /Applications \
  --sign "$MAC_INSTALLER_IDENTITY" \
  "$PKG_PATH"
echo "==> 校验 pkg 签名..."
pkgutil --check-signature "$PKG_PATH"

echo ""
echo "✅ MAS 安装包已生成：$PKG_PATH"
echo ""
echo "下一步上传（二选一）："
echo "  1. 打开 Transporter（Mac App Store 免费下载），登录开发者账号，拖入 pkg 上传"
echo "  2. 命令行：xcrun iTMSTransporter -m upload -assetFile \"$PKG_PATH\" \\"
echo "       -u <AppleID邮箱> -p <App专用密码>"
echo ""
echo "上传后到 App Store Connect 选择该构建版本，填写元数据并提交审核。"
