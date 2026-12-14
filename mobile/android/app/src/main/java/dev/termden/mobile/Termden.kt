package dev.termden.mobile

import android.app.Application
import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import androidx.core.content.FileProvider
import dev.termden.phone.Alerts
import dev.termden.phone.Phone
import java.io.File

/** Holds the Rust core and the app's model for the process's lifetime, so the
 *  alert watch and an open link outlive the activity. */
class Termden : Application() {
    lateinit var phone: Phone
    lateinit var model: AppModel

    override fun onCreate() {
        super.onCreate()
        // The Tauri app kept its files in dataDir; keep reading them there.
        phone = Phone(dataDir.absolutePath, cacheDir.absolutePath)
        TermdenService.channels(this)
        phone.watch(Notifier(this))
        model = AppModel(this)
    }
}

/** Agent alerts from the Rust watch, as notifications that open the agent. */
private class Notifier(private val context: Context) : Alerts {
    override fun notify(id: Int, title: String, text: String, harness: ULong) {
        val notification = NotificationCompat.Builder(context, TermdenService.ALERTS)
            .setSmallIcon(R.drawable.ic_notify)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setContentIntent(TermdenService.openApp(context, harness.toLong()))
            .setAutoCancel(true)
            .build()
        context.getSystemService(NotificationManager::class.java).notify(id, notification)
    }
}

/** Hands a downloaded APK to Android's package installer, which asks the user
 *  to confirm and only accepts it if it is signed with the same key. */
fun install(context: Context, path: String) {
    val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", File(path))
    val intent = Intent(Intent.ACTION_VIEW)
        .setDataAndType(uri, "application/vnd.android.package-archive")
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
    context.startActivity(intent)
}
