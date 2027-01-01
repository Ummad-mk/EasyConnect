package com.easysystem.easyconnect

import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat

/**
 * Coordinates EasyConnect notification channels & calm, non-duplicate alerts.
 * Respects POST_NOTIFICATIONS (Android 13+) and OS Do Not Disturb; never auto-opens files.
 */
object Notifications {
    const val CHANNEL_TRANSFERS = "easyconnect_transfers"
    const val CHANNEL_INCOMING = "easyconnect_incoming"
    private const val ID_INCOMING = 1001
    private const val ID_COMPLETE = 1002

    fun ensureChannels(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        val transfers = NotificationChannel(
            CHANNEL_TRANSFERS,
            "Transfers",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Active and completed file transfers"
        }
        val incoming = NotificationChannel(
            CHANNEL_INCOMING,
            "Incoming Requests",
            NotificationManager.IMPORTANCE_HIGH,
        ).apply {
            description = "Approval prompts for incoming EasyConnect transfers"
        }
        nm.createNotificationChannel(transfers)
        nm.createNotificationChannel(incoming)
    }

    private fun canPost(context: Context): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return true
        return ContextCompat.checkSelfPermission(
            context,
            android.Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
    }

    fun notifyIncoming(context: Context, peerName: String, count: Int, bytes: Long) {
        if (!canPost(context)) return
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        val mb = String.format("%.1f MB", bytes / 1_000_000.0)
        val n = NotificationCompat.Builder(context, CHANNEL_INCOMING)
            .setSmallIcon(android.R.drawable.stat_sys_download)
            .setContentTitle("Incoming from $peerName")
            .setContentText("$count item(s) · $mb — open EasyConnect to accept or decline.")
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setAutoCancel(true)
            .build()
        nm.notify(ID_INCOMING, n)
    }

    fun cancelIncoming(context: Context) {
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        nm.cancel(ID_INCOMING)
    }

    fun notifyComplete(context: Context, summary: String) {
        if (!canPost(context)) return
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        val n = NotificationCompat.Builder(context, CHANNEL_TRANSFERS)
            .setSmallIcon(android.R.drawable.stat_sys_upload_done)
            .setContentTitle("EasyConnect transfer complete")
            .setContentText(summary)
            .setAutoCancel(true)
            .build()
        nm.notify(ID_COMPLETE, n)
    }
}
