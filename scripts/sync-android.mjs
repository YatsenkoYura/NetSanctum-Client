import { access, copyFile, mkdir, readFile, writeFile } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const source = resolve(root, "src-tauri/android/NodeViewPlugin.kt");
const androidProject = resolve(root, "src-tauri/gen/android/app");
const target = resolve(
  androidProject,
  "src/main/java/dev/netsanctum/desktop/NodeViewPlugin.kt",
);
const activitySource = resolve(root, "src-tauri/android/MainActivity.kt");
const activityTarget = resolve(
  androidProject,
  "src/main/java/dev/netsanctum/desktop/MainActivity.kt",
);
const deviceFilesSource = resolve(root, "src-tauri/android/DeviceFiles.kt");
const deviceFilesTarget = resolve(
  androidProject,
  "src/main/java/dev/netsanctum/desktop/DeviceFiles.kt",
);
const backgroundSource = resolve(root, "src-tauri/android/BackgroundModules.kt");
const backgroundTarget = resolve(
  androidProject,
  "src/main/java/dev/netsanctum/desktop/BackgroundModules.kt",
);
const deviceControlSource = resolve(root, "src-tauri/android/DeviceControl.kt");
const deviceControlTarget = resolve(
  androidProject,
  "src/main/java/dev/netsanctum/desktop/DeviceControl.kt",
);
const deviceSensesSource = resolve(root, "src-tauri/android/DeviceSenses.kt");
const deviceSensesTarget = resolve(
  androidProject,
  "src/main/java/dev/netsanctum/desktop/DeviceSenses.kt",
);
const deviceVoiceSource = resolve(root, "src-tauri/android/DeviceVoice.kt");
const deviceVoiceTarget = resolve(
  androidProject,
  "src/main/java/dev/netsanctum/desktop/DeviceVoice.kt",
);
const webDownloadsSource = resolve(root, "src-tauri/android/WebDownloads.kt");
const webDownloadsTarget = resolve(
  androidProject,
  "src/main/java/dev/netsanctum/desktop/WebDownloads.kt",
);
const networkSecuritySource = resolve(root, "src-tauri/android/network_security_config.xml");
const networkSecurityTarget = resolve(androidProject, "src/main/res/xml/network_security_config.xml");
const manifestPath = resolve(androidProject, "src/main/AndroidManifest.xml");

try {
  await access(androidProject);
} catch {
  process.exit(0);
}
await mkdir(dirname(target), { recursive: true });
await copyFile(source, target);
await copyFile(activitySource, activityTarget);
await copyFile(deviceFilesSource, deviceFilesTarget);
await copyFile(backgroundSource, backgroundTarget);
await copyFile(deviceControlSource, deviceControlTarget);
await copyFile(deviceSensesSource, deviceSensesTarget);
await copyFile(deviceVoiceSource, deviceVoiceTarget);
await copyFile(webDownloadsSource, webDownloadsTarget);
await mkdir(dirname(networkSecurityTarget), { recursive: true });
await copyFile(networkSecuritySource, networkSecurityTarget);

let manifest = await readFile(manifestPath, "utf8");
if (!manifest.includes("android.permission.POST_NOTIFICATIONS")) {
  manifest = manifest.replace(
    "<uses-permission android:name=\"android.permission.INTERNET\" />",
    '<uses-permission android:name="android.permission.INTERNET" />\n    <uses-permission android:name="android.permission.POST_NOTIFICATIONS" />',
  );
}
if (!manifest.includes("android.permission.FOREGROUND_SERVICE_MEDIA_PLAYBACK")) {
  manifest = manifest.replace(
    '<uses-permission android:name="android.permission.POST_NOTIFICATIONS" />',
    '<uses-permission android:name="android.permission.POST_NOTIFICATIONS" />\n    <uses-permission android:name="android.permission.FOREGROUND_SERVICE" />\n    <uses-permission android:name="android.permission.FOREGROUND_SERVICE_MEDIA_PLAYBACK" />\n    <uses-permission android:name="android.permission.FOREGROUND_SERVICE_MICROPHONE" />\n    <uses-permission android:name="android.permission.WAKE_LOCK" />',
  );
}
if (!manifest.includes("android.permission.FOREGROUND_SERVICE_DATA_SYNC")) {
  manifest = manifest.replace(
    '<uses-permission android:name="android.permission.FOREGROUND_SERVICE" />',
    '<uses-permission android:name="android.permission.FOREGROUND_SERVICE" />\n    <uses-permission android:name="android.permission.FOREGROUND_SERVICE_DATA_SYNC" />',
  );
}
if (!manifest.includes("android.permission.RECORD_AUDIO")) {
  manifest = manifest.replace(
    '<uses-permission android:name="android.permission.WAKE_LOCK" />',
    '<uses-permission android:name="android.permission.WAKE_LOCK" />\n    <uses-permission android:name="android.permission.RECORD_AUDIO" />\n    <uses-permission android:name="android.permission.MODIFY_AUDIO_SETTINGS" />',
  );
}
// The camera and the location, for installed modules allowed to. Not required
// hardware: the app installs on devices without them.
if (!manifest.includes("android.permission.CAMERA")) {
  manifest = manifest.replace(
    '<uses-permission android:name="android.permission.RECORD_AUDIO" />',
    '<uses-permission android:name="android.permission.RECORD_AUDIO" />\n    <uses-permission android:name="android.permission.CAMERA" />\n    <uses-feature android:name="android.hardware.camera" android:required="false" />\n    <uses-permission android:name="android.permission.ACCESS_COARSE_LOCATION" />\n    <uses-permission android:name="android.permission.ACCESS_FINE_LOCATION" />\n    <uses-feature android:name="android.hardware.location" android:required="false" />',
  );
}
// LAN discovery: lets the app hear broadcasts over Wi-Fi.
if (!manifest.includes("android.permission.CHANGE_WIFI_MULTICAST_STATE")) {
  manifest = manifest.replace(
    '<uses-permission android:name="android.permission.INTERNET" />',
    '<uses-permission android:name="android.permission.INTERNET" />\n    <uses-permission android:name="android.permission.CHANGE_WIFI_MULTICAST_STATE" />',
  );
}
if (!manifest.includes('android:name=".MediaPlaybackService"')) {
  manifest = manifest.replace(
    "        <provider",
    '        <receiver\n            android:name=".MediaActionReceiver"\n            android:exported="false" />\n\n        <service\n            android:name=".MediaPlaybackService"\n            android:exported="false"\n            android:foregroundServiceType="mediaPlayback" />\n\n        <provider',
  );
}
// Installed modules with `background`: the service that keeps the process
// while one runs. `specialUse` has no daily limit; the client is not on Play.
if (!manifest.includes("android.permission.FOREGROUND_SERVICE_SPECIAL_USE")) {
  manifest = manifest.replace(
    '<uses-permission android:name="android.permission.FOREGROUND_SERVICE" />',
    '<uses-permission android:name="android.permission.FOREGROUND_SERVICE" />\n    <uses-permission android:name="android.permission.FOREGROUND_SERVICE_SPECIAL_USE" />',
  );
}
if (!manifest.includes('android:name=".ModuleBackgroundService"')) {
  manifest = manifest.replace(
    "        <provider",
    '        <service\n            android:name=".ModuleBackgroundService"\n            android:exported="false"\n            android:foregroundServiceType="specialUse">\n            <property\n                android:name="android.app.PROPERTY_SPECIAL_USE_FGS_SUBTYPE"\n                android:value="Runs client modules the user allowed to work in the background" />\n        </service>\n\n        <provider',
  );
}
// The module `devices`: titles of what other apps play. Off until the person
// allows it in the system settings; it reads no notification.
if (!manifest.includes('android:name=".MediaTitlesListener"')) {
  manifest = manifest.replace(
    "        <provider",
    '        <service\n            android:name=".MediaTitlesListener"\n            android:exported="false"\n            android:permission="android.permission.BIND_NOTIFICATION_LISTENER_SERVICE">\n            <intent-filter>\n                <action android:name="android.service.notification.NotificationListenerService" />\n            </intent-filter>\n        </service>\n\n        <provider',
  );
}
// The microphone and the camera for the person's own devices, `DeviceSenses.kt`.
for (const kind of ["MICROPHONE", "CAMERA"]) {
  if (manifest.includes(`android.permission.FOREGROUND_SERVICE_${kind}`)) continue;
  manifest = manifest.replace(
    '<uses-permission android:name="android.permission.FOREGROUND_SERVICE" />',
    `<uses-permission android:name="android.permission.FOREGROUND_SERVICE" />\n    <uses-permission android:name="android.permission.FOREGROUND_SERVICE_${kind}" />`,
  );
}
if (!manifest.includes('android:name=".DeviceSensesService"')) {
  manifest = manifest.replace(
    "        <provider",
    '        <service\n            android:name=".DeviceSensesService"\n            android:exported="false"\n            android:foregroundServiceType="microphone|camera" />\n\n        <provider',
  );
}
if (!manifest.includes('android:name=".DownloadService"')) {
  manifest = manifest.replace(
    "        <provider",
    '        <service\n            android:name=".DownloadService"\n            android:exported="false"\n            android:foregroundServiceType="dataSync" />\n\n        <provider',
  );
}
if (!manifest.includes("android:networkSecurityConfig")) {
  manifest = manifest.replace(
    'android:usesCleartextTraffic="${usesCleartextTraffic}">',
    'android:usesCleartextTraffic="${usesCleartextTraffic}"\n        android:networkSecurityConfig="@xml/network_security_config">',
  );
}
if (!manifest.includes("android:supportsPictureInPicture")) {
  manifest = manifest.replace(
    'android:name=".MainActivity"',
    'android:name=".MainActivity"\n            android:resizeableActivity="true"\n            android:supportsPictureInPicture="true"',
  );
}
// "Open with" / "Share to" for .nsp files. The format has no registered MIME
// type, so file managers and messengers hand it over as octet-stream; the
// path patterns catch the ones that keep the extension in a content:// path.
// No storage permission is needed: each intent grants access to its document.
if (!manifest.includes("netsanctum:open-nsp")) {
  const nspPath = [
    ".*\\\\.nsp",
    ".*\\\\..*\\\\.nsp",
    ".*\\\\..*\\\\..*\\\\.nsp",
    ".*\\\\..*\\\\..*\\\\..*\\\\.nsp",
  ]
    .map((pattern) => `                <data android:pathPattern="${pattern}" />`)
    .join("\n");
  const filters = `
            <!-- netsanctum:open-nsp -->
            <intent-filter>
                <action android:name="android.intent.action.VIEW" />
                <category android:name="android.intent.category.DEFAULT" />
                <data android:scheme="content" />
                <data android:mimeType="application/octet-stream" />
                <data android:mimeType="application/x-netsanctum-package" />
            </intent-filter>
            <intent-filter>
                <action android:name="android.intent.action.VIEW" />
                <category android:name="android.intent.category.DEFAULT" />
                <data android:scheme="content" />
                <data android:host="*" />
                <data android:mimeType="*/*" />
${nspPath}
            </intent-filter>
            <intent-filter>
                <action android:name="android.intent.action.SEND" />
                <category android:name="android.intent.category.DEFAULT" />
                <data android:mimeType="application/octet-stream" />
                <data android:mimeType="application/x-netsanctum-package" />
            </intent-filter>
        </activity>`;
  manifest = manifest.replace(/\n\s*<\/activity>/, filters);
}
await writeFile(manifestPath, manifest);
