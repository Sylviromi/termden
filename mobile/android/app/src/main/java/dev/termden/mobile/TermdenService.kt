package dev.termden.mobile

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat

/** Keeps termden running while it is open but not on screen (another app in
 *  front), so the link stays up and agent alerts arrive. Android would freeze
 *  the app otherwise. Swiping it away from recents stops the service. */
class TermdenService : Service() {
    companion object {
        const val ONGOING = "connection"
        const val ALERTS = "alerts"

        fun channels(context: Context) {
            val manager = context.getSystemService(NotificationManager::class.java)
            manager.createNotificationChannel(
                NotificationChannel(ONGOING, "Connection", NotificationManager.IMPORTANCE_MIN).apply {
                    description = "Shown while termden is open in the background"
                })
            manager.createNotificationChannel(
                NotificationChannel(ALERTS, "Agent alerts", NotificationManager.IMPORTANCE_HIGH).apply {
                    description = "An agent needs input, finished, failed, or sent you a message"
                })
        }

        fun openApp(context: Context, harness: Long): PendingIntent {
            val intent = Intent(context, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
                .putExtra("harness", harness)
            return PendingIntent.getActivity(
                context, harness.toInt(), intent,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val notification = NotificationCompat.Builder(this, ONGOING)
            .setSmallIcon(R.drawable.ic_notify)
            .setContentTitle("termden is open")
            .setContentText("Agent alerts keep coming while the app is in the background")
            .setContentIntent(openApp(this, 0))
            .setOngoing(true)
            .build()
        val type = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING else 0
        ServiceCompat.startForeground(this, 1, notification, type)
        return START_NOT_STICKY
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        stopSelf()
    }
}
