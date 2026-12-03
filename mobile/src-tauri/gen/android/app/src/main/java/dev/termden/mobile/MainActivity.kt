package dev.termden.mobile

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat

class MainActivity : TauriActivity() {
  override fun onCreate(savedInstanceState: Bundle?) {
    // The page is always dark, whatever the system theme: light bar icons.
    enableEdgeToEdge(SystemBarStyle.dark(Color.TRANSPARENT), SystemBarStyle.dark(Color.TRANSPARENT))
    super.onCreate(savedInstanceState)
    // The WebView reports no safe-area insets and does not shrink for the
    // keyboard on its own: pad the page clear of the system bars and the
    // keyboard, so the key bar and input stay visible while typing.
    ViewCompat.setOnApplyWindowInsetsListener(findViewById(android.R.id.content)) { v, insets ->
      val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
      val ime = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom
      v.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, ime))
      WindowInsetsCompat.CONSUMED
    }
    if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
      requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
    }
    TermdenService.channels(this)
    androidx.core.content.ContextCompat.startForegroundService(this, Intent(this, TermdenService::class.java))
    remember(intent)
  }

  // A tapped alert names the harness to open.
  override fun onNewIntent(intent: Intent) {
    super.onNewIntent(intent)
    remember(intent)
  }

  private fun remember(intent: Intent?) {
    val harness = intent?.getIntExtra("harness", 0) ?: 0
    if (harness != 0) TermdenPlugin.opened = harness
  }

  override fun onDestroy() {
    if (isFinishing) stopService(Intent(this, TermdenService::class.java))
    super.onDestroy()
  }
}
