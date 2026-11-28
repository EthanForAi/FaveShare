#!/bin/zsh
# Emulator ↔ Mac cross-device test with two real cores (design §7). Starts a fresh :androidpeer
# (temp data dir) per test, wires adb reverse/forward, runs CrossDeviceTest on the emulator.
# Needs a booted emulator (wavumi35). Never touches the user's FaveShare data.
set -u
ROOT=${0:A:h:h}
source $ROOT/scripts/env.sh >/dev/null 2>&1; source $ROOT/scripts/env-kotlin.sh >/dev/null 2>&1
export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"
# One device only: Gradle installs (and adb acts) on ANDROID_SERIAL, so another emulator that is
# running at the same time (another worktree's tests) is left alone. Default: wavumi35 on 5554.
export ANDROID_SERIAL=${ANDROID_SERIAL:-emulator-5554}
ADB=(~/Library/Android/sdk/platform-tools/adb -s $ANDROID_SERIAL)
cd $ROOT/kotlin
./gradlew -q :androidpeer:installDist :android:installDebug :android:installDebugAndroidTest || exit 1
"${ADB[@]}" reverse tcp:47611 tcp:47611; "${ADB[@]}" reverse tcp:47612 tcp:47612; "${ADB[@]}" forward tcp:47620 tcp:47620
rc=0
for t in myDeviceSyncsNotesFilesAndDeletes teammateSeesOnlyTeamCollections; do
  androidpeer/build/install/androidpeer/bin/androidpeer 47611 47612 > /tmp/androidpeer-$t.log 2>&1 &
  PEER=$!
  sleep 4
  "${ADB[@]}" shell am instrument -w -e lpPeerPort 47612 -e class com.localpocket.android.CrossDeviceTest#$t \
    com.localpocket.android.test/androidx.test.runner.AndroidJUnitRunner | tee /tmp/xd-$t.txt
  grep -q "^OK (1 test)" /tmp/xd-$t.txt || rc=1
  kill $PEER 2>/dev/null; wait $PEER 2>/dev/null
done
"${ADB[@]}" reverse --remove-all; "${ADB[@]}" forward --remove tcp:47620
exit $rc
