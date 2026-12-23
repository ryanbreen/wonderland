#!/usr/bin/env bash
# Fetches the licences that the Android app ships besides its own code, each pinned by SHA-256 and
# checked before anything is written, into android/app/src/main/assets/licences, from where its
# Licences page shows them:
# - The Apache License 2.0, under which come Kotlin's standard library and coroutines, AndroidX,
#   Jetpack Compose, OkHttp, Okio, Gson and Timber, with the libraries they depend on, all but the
#   Public Suffix List that OkHttp holds.
# - MapLibre Native Android's licence, of the release that build.gradle.kts names, with the notices
#   of the code it is built from. App/Licences/MapLibreLicense.txt is the iOS release's, which names
#   other code, and the AAR carries none.
# - The licence of MapLibre Android Gestures 0.0.4, which MapLibre Native brings in.
# - The licence of maplibre-java at its commit of version 6.0.1, which has no tag, the code of the
#   GeoJSON and Turf libraries that MapLibre Native brings in.
# - ICU's licence, of version 61, parts of which MapLibre Native's library holds for text that runs
#   from right to left and for Arabic letters, as the functions it exports name them, such as
#   ubidi_getClass_61 and u_shapeArabic_61. Its own licence does not name ICU, so this is the copy in
#   MapLibre's source of the same release, which is ICU 61.1's own LICENSE byte for byte.
# - The Mozilla Public License 2.0, under which comes the Public Suffix List that OkHttp, which
#   MapLibre Native brings in, holds as okhttp3/internal/publicsuffix/publicsuffixes.gz, compiled
#   from publicsuffix.org's list. Its text is the list's LICENSE at the last commit that changed it.
# Noto Sans's licence comes with its glyphs, from App/MapGlyphs, which the build copies.
# LicencesTest pins the same hashes. Run it by hand on the box, never in CI.
set -euo pipefail
cd "$(dirname "$0")/.."

download="$(mktemp -d)"
trap 'rm -rf "$download"' EXIT

# Fetches $2 as $1 into the download folder and checks it against the SHA-256 $3.
fetch() {
  curl -fsS --proto '=https' -o "$download/$1" "$2"
  echo "$3  $download/$1" | sha256sum --check --quiet
}

fetch Apache-2.0.txt https://www.apache.org/licenses/LICENSE-2.0.txt \
  cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30
fetch MapLibre-Android.txt \
  https://raw.githubusercontent.com/maplibre/maplibre-native/android-v13.8.0/platform/android/LICENSE.md \
  db3cc41e2c79f394a1dddd890c55c263426175029a898d5167820498ddebf152
fetch MapLibre-Gestures.txt https://raw.githubusercontent.com/maplibre/maplibre-gestures-android/0.0.4/LICENSE.md \
  e82169bcba4d61ddb2d838aa154d153517e227efb07a60668efbcc472b18773f
fetch MapLibre-Java.txt \
  https://raw.githubusercontent.com/maplibre/maplibre-java/db35dfd06f9d671bfda1fd5771b478772c872631/LICENSE \
  16a8402927b346cd8718517374aacf5ab9ac7e9ef02ffe8c41f2bef697e013a3
fetch ICU.txt \
  https://raw.githubusercontent.com/maplibre/maplibre-native/android-v13.8.0/vendor/icu/LICENSE \
  4eac19453ddf356478db3be6b101a6d872d0046cdc8222df1ff5c997dd4b9fbe
fetch MPL-2.0.txt \
  https://raw.githubusercontent.com/publicsuffix/list/815dac29e09cf76936fe5e3a94ad835ac008b942/LICENSE \
  66a3107d5ad6a058aab753eaac2047ccb2ed0e39465dd0fe5844da3e300d5172

mkdir -p android/app/src/main/assets/licences
cp "$download"/*.txt android/app/src/main/assets/licences/
