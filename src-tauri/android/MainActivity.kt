package dev.netsanctum.desktop

import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.os.Bundle
import androidx.activity.OnBackPressedCallback
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    // Every theme is dark, whatever the system's mode: keep the bar icons light.
    enableEdgeToEdge(SystemBarStyle.dark(Color.TRANSPARENT), SystemBarStyle.dark(Color.TRANSPARENT))
    super.onCreate(savedInstanceState)
    onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
      override fun handleOnBackPressed() {
        if (NodeViewPlugin.handleBackPressed()) return
        isEnabled = false
        onBackPressedDispatcher.onBackPressed()
        isEnabled = true
      }
    })
  }

  override fun onUserLeaveHint() {
    NodeViewPlugin.enterPictureInPicture()
    super.onUserLeaveHint()
  }

  override fun onPause() {
    DeviceSenses.paused(this)
    NodeViewPlugin.activityPaused()
    super.onPause()
  }

  override fun onResume() {
    super.onResume()
    NodeViewPlugin.activityResumed()
    DeviceSenses.resumed(this)
  }

  override fun onPictureInPictureModeChanged(
    isInPictureInPictureMode: Boolean,
    newConfig: Configuration,
  ) {
    super.onPictureInPictureModeChanged(isInPictureInPictureMode, newConfig)
    NodeViewPlugin.pictureInPictureModeChanged(isInPictureInPictureMode)
  }

  @Deprecated("Routed for the WebView microphone request; the activity result API cannot answer a WebView PermissionRequest")
  override fun onRequestPermissionsResult(
    requestCode: Int,
    permissions: Array<out String>,
    grantResults: IntArray,
  ) {
    super.onRequestPermissionsResult(requestCode, permissions, grantResults)
    if (requestCode == NodeViewPlugin.AUDIO_PERMISSION_REQUEST) {
      // The microphone, the camera, or both: every one asked for.
      NodeViewPlugin.audioPermissionResult(
        grantResults.isNotEmpty() && grantResults.all { it == PackageManager.PERMISSION_GRANTED },
      )
    }
    if (requestCode == DeviceSenses.PERMISSION_REQUEST) DeviceSenses.permissionResult(this)
    if (requestCode == NodeViewPlugin.LOCATION_PERMISSION_REQUEST) {
      // Coarse alone is enough.
      NodeViewPlugin.locationPermissionResult(
        grantResults.any { it == PackageManager.PERMISSION_GRANTED },
      )
    }
  }

  override fun onDestroy() {
    NodeViewPlugin.activityDestroyed(this)
    super.onDestroy()
  }
}
