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
