#!/usr/bin/env bash
# Builds lexkeys.apk with only the Android SDK and the JDK: no Gradle, no libraries.
set -euo pipefail
cd "$(dirname "$0")"
SDK="${ANDROID_HOME:-$LOCALAPPDATA/Android/Sdk}"; BT="$SDK/build-tools/36.1.0"; JAR="$SDK/platforms/android-36/android.jar"; KEY="$HOME/.android/debug.keystore"
rm -rf out; mkdir -p out/classes out/dex
"$BT/aapt2" link -o out/base.apk --manifest AndroidManifest.xml -I "$JAR"
javac -Xlint:-options -source 11 -target 11 -classpath "$JAR" -d out/classes src/local/lexkeys/*.java
java -cp out/classes local.lexkeys.BleMidi
java -cp "$BT/lib/d8.jar" com.android.tools.r8.D8 --release --min-api 26 --lib "$JAR" --output out/dex out/classes/local/lexkeys/*.class
(cd out/dex && jar uf ../base.apk classes.dex)
"$BT/zipalign" -f 4 out/base.apk out/aligned.apk
[ -f "$KEY" ] || { mkdir -p "$(dirname "$KEY")"; keytool -genkeypair -keystore "$KEY" -storepass android -keypass android -alias androiddebugkey -keyalg RSA -validity 10000 -dname "CN=Android Debug"; }
java -jar "$BT/lib/apksigner.jar" sign --ks "$KEY" --ks-pass pass:android --out lexkeys.apk out/aligned.apk
java -jar "$BT/lib/apksigner.jar" verify lexkeys.apk && echo "built lexkeys.apk"
