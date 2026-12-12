#!/usr/bin/env bash
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
. "$root/android/scripts/env.sh"
cd "$root"
if [ ! -d src-tauri/gen/android ]; then
	CI=true npx tauri android init --ci
fi
res="src-tauri/gen/android/app/src/main/res"
cp -R android/res/. "$res/"
rm -f "$res"/mipmap-*/ic_launcher_foreground.png "$res/values/lumen_launcher.xml"
manifest="src-tauri/gen/android/app/src/main/AndroidManifest.xml"
sed -i.bak '/<category android:name="android.intent.category.LAUNCHER" \/>/d' "$manifest"
rm -f "$manifest.bak"
app="src-tauri/gen/android/app/build.gradle.kts"
hook='apply(from = file("../../../../android/gradle/app.gradle.kts"))'
grep -qF "$hook" "$app" || printf '\n%s\n' "$hook" >> "$app"
echo "Android project ready: src-tauri/gen/android"
