package dev.termden.mobile

import android.app.Activity
import android.app.NotificationManager
import android.content.Intent
import androidx.core.app.NotificationCompat
import app.tauri.plugin.JSObject
import androidx.core.content.FileProvider
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import java.io.File

@InvokeArg
class InstallArgs {
  lateinit var path: String
}

@InvokeArg
class NotifyArgs {
  var id: Int = 0
  lateinit var title: String
  lateinit var text: String
  var harness: Int = 0
}

@TauriPlugin
class TermdenPlugin(private val activity: Activity) : Plugin(activity) {
  companion object {
    // Harness of the alert the user tapped, until the page takes it.
    @Volatile var opened: Int = 0
  }

  @Command
  fun notify(invoke: Invoke) {
    val args = invoke.parseArgs(NotifyArgs::class.java)
    val notification = NotificationCompat.Builder(activity, TermdenService.ALERTS)
      .setSmallIcon(R.drawable.ic_notify)
      .setContentTitle(args.title)
      .setContentText(args.text)
      .setStyle(NotificationCompat.BigTextStyle().bigText(args.text))
      .setContentIntent(TermdenService.openApp(activity, args.harness))
      .setAutoCancel(true)
      .build()
    activity.getSystemService(NotificationManager::class.java).notify(args.id, notification)
    invoke.resolve()
  }

  @Command
  fun takeOpened(invoke: Invoke) {
    invoke.resolve(JSObject().apply { put("harness", opened) })
    opened = 0
  }

  // Hands a downloaded APK to Android's package installer, which asks the
  // user to confirm and only accepts it if it is signed with the same key.
  @Command
  fun install(invoke: Invoke) {
    val args = invoke.parseArgs(InstallArgs::class.java)
    val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", File(args.path))
    val intent = Intent(Intent.ACTION_VIEW)
      .setDataAndType(uri, "application/vnd.android.package-archive")
      .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
    activity.startActivity(intent)
    invoke.resolve()
  }
}
