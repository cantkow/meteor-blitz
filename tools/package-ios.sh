#!/bin/bash
# Build a self-contained iOS / iPadOS .app bundle for Simulator or physical device.
#
#   tools/package-ios.sh --sim
#   tools/package-ios.sh --device --team <TEAM_ID> --sign <IDENTITY> --profile <MOBILEPROVISION>
#
# Output:
#   --sim    -> dist/ios-sim/Meteor Blitz.app
#   --device -> dist/ios-device/Meteor Blitz.app
set -euo pipefail
cd "$(dirname "$0")/.."

mode="sim"
bundle_id="org.cantkow.meteorblitz"
team_id="${IOS_TEAM_ID:-}"
sign_id="${IOS_SIGN_IDENTITY:--}"
profile="${IOS_PROVISIONING_PROFILE:-}"

while [ $# -gt 0 ]; do
  case "$1" in
    --sim) mode="sim"; shift ;;
    --device) mode="device"; shift ;;
    --bundle-id) bundle_id="$2"; shift 2 ;;
    --team) team_id="$2"; shift 2 ;;
    --sign) sign_id="$2"; shift 2 ;;
    --profile) profile="$2"; shift 2 ;;
    *) echo "Unknown arg: $1" >&2; exit 2 ;;
  esac
done

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)

if [ "$mode" = "device" ]; then
  target="aarch64-apple-ios"
  sdk="iphoneos"
  out_dir="dist/ios-device"
  platform_name="iPhoneOS"
else
  target="aarch64-apple-ios-sim"
  sdk="iphonesimulator"
  out_dir="dist/ios-sim"
  platform_name="iPhoneSimulator"
fi

export SDKROOT="$(xcrun --sdk "$sdk" --show-sdk-path)"
export IPHONEOS_DEPLOYMENT_TARGET="16.0"

echo "Building $target ($sdk)..."
cargo build --release --target "$target"

# Build a crisp 4x Real-ESRGAN asset cache from assets/8x (half-scale) once
# so iOS gets the v1.2 Real-ESRGAN art at ~460 MB VRAM instead of ~2.3 GB.
cache4x="target/ios-4x-esrgan"
if [ ! -f "$cache4x/.ready" ]; then
  echo "Generating 4x Real-ESRGAN sprite/UI cache from assets/8x..."
  rm -rf "$cache4x"
  mkdir -p "$cache4x/sprites" "$cache4x/ui"
  python3 - "$cache4x" <<'PY'
import os, sys
from concurrent.futures import ThreadPoolExecutor
from PIL import Image

out_root = sys.argv[1]
jobs = []
for sub in ("sprites", "ui"):
    src_dir = os.path.join("assets/8x", sub)
    dst_dir = os.path.join(out_root, sub)
    for name in os.listdir(src_dir):
        if name.endswith(".png"):
            jobs.append((os.path.join(src_dir, name), os.path.join(dst_dir, name)))
jobs.append(("assets/8x/ngage.png", os.path.join(out_root, "ngage.png")))

def downscale(pair):
    src, dst = pair
    im = Image.open(src)
    w, h = max(1, im.width // 2), max(1, im.height // 2)
    im = im.resize((w, h), Image.Resampling.LANCZOS)
    im.save(dst, "PNG", compress_level=6)

with ThreadPoolExecutor() as ex:
    list(ex.map(downscale, jobs))
print(f"Generated {len(jobs)} 4x Real-ESRGAN textures")
PY
  touch "$cache4x/.ready"
fi

app="$out_dir/Meteor Blitz.app"
rm -rf "$app"
mkdir -p "$app/original/app" "$app/assets/4x"

cp "target/$target/release/meteor-blitz" "$app/meteor-blitz"
chmod +x "$app/meteor-blitz"

# Copy runtime data: 4x Real-ESRGAN sprites/UI/font + 2x terrain/normals + audio.
cp -R assets/audio assets/fonts assets/normals assets/terrain assets/ui "$app/assets/"
cp -R assets/4x/textures assets/4x/normals "$app/assets/4x/"
cp assets/4x/ngage.dat "$app/assets/4x/"
cp -R "$cache4x/sprites" "$cache4x/ui" "$cache4x/ngage.png" "$app/assets/4x/"
cp original/app/ngage.dat original/app/systems.dat "$app/original/app/"
cp -R original/sprites original/textures "$app/original/"

# Generate iOS app icons from assets/icon/icon-1024.png.
python3 - "$app" <<'PY'
import os, sys
from PIL import Image
app = sys.argv[1]
icon = Image.open("assets/icon/icon-1024.png").convert("RGB")
for name, sz in [
    ("AppIcon60x60@2x.png", 120),
    ("AppIcon60x60@3x.png", 180),
    ("AppIcon76x76@2x.png", 152),
    ("AppIcon83.5x83.5@2x.png", 167),
]:
    icon.resize((sz, sz), Image.Resampling.LANCZOS).save(os.path.join(app, name), "PNG")
PY

cat > "$app/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>Meteor Blitz</string>
  <key>CFBundleExecutable</key><string>meteor-blitz</string>
  <key>CFBundleIdentifier</key><string>$bundle_id</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>Meteor Blitz</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleSupportedPlatforms</key><array><string>$platform_name</string></array>
  <key>CFBundleIcons</key>
  <dict>
    <key>CFBundlePrimaryIcon</key>
    <dict>
      <key>CFBundleIconFiles</key>
      <array>
        <string>AppIcon60x60</string>
      </array>
    </dict>
  </dict>
  <key>CFBundleIcons~ipad</key>
  <dict>
    <key>CFBundlePrimaryIcon</key>
    <dict>
      <key>CFBundleIconFiles</key>
      <array>
        <string>AppIcon60x60</string>
        <string>AppIcon76x76</string>
        <string>AppIcon83.5x83.5</string>
      </array>
    </dict>
  </dict>
  <key>LSRequiresIPhoneOS</key><true/>
  <key>MinimumOSVersion</key><string>16.0</string>
  <key>UIDeviceFamily</key>
  <array>
    <integer>1</integer>
    <integer>2</integer>
  </array>
  <key>UILaunchScreen</key><dict/>
  <key>UIApplicationSceneManifest</key>
  <dict>
    <key>UIApplicationSupportsMultipleScenes</key><false/>
    <key>UISceneConfigurations</key>
    <dict>
      <key>UIWindowSceneSessionRoleApplication</key>
      <array>
        <dict>
          <key>UISceneConfigurationName</key><string>Default Configuration</string>
          <key>UISceneDelegateClassName</key><string>QuadSceneDelegate</string>
        </dict>
      </array>
    </dict>
  </dict>
  <key>UIRequiresFullScreen</key><true/>
  <key>UIStatusBarHidden</key><true/>
  <key>UIViewControllerBasedStatusBarAppearance</key><true/>
  <key>UIInterfaceOrientation</key><string>UIInterfaceOrientationLandscapeRight</string>
  <key>UISupportedInterfaceOrientations</key>
  <array>
    <string>UIInterfaceOrientationLandscapeLeft</string>
    <string>UIInterfaceOrientationLandscapeRight</string>
  </array>
  <key>UISupportedInterfaceOrientations~ipad</key>
  <array>
    <string>UIInterfaceOrientationLandscapeLeft</string>
    <string>UIInterfaceOrientationLandscapeRight</string>
  </array>
  <key>GCSupportsControllerUserInteraction</key><true/>
  <key>GCSupportedGameControllers</key>
  <array><dict><key>ProfileName</key><string>ExtendedGamepad</string></dict></array>
</dict>
</plist>
PLIST
plutil -lint "$app/Info.plist"

if [ "$mode" = "device" ]; then
  if [ -z "$profile" ] || [ -z "$team_id" ] || [ "$sign_id" = "-" ]; then
    echo "Device builds require --team <TEAM_ID> --sign <IDENTITY> --profile <MOBILEPROVISION>" >&2
    exit 1
  fi
  cp "$profile" "$app/embedded.mobileprovision"
  ent="$out_dir/entitlements.plist"
  cat > "$ent" <<ENT
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>application-identifier</key><string>${team_id}.${bundle_id}</string>
  <key>com.apple.developer.team-identifier</key><string>${team_id}</string>
  <key>get-task-allow</key><true/>
</dict>
</plist>
ENT
  codesign --force --deep --sign "$sign_id" --entitlements "$ent" --timestamp=none "$app"
  codesign --verify --deep --strict "$app"
else
  codesign --force --deep --sign - --timestamp=none "$app"
fi

du -sh "$app"
echo "Built $app"
