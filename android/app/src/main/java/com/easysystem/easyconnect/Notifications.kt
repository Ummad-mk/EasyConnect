package com.easysystem.easyconnect

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import java.util.concurrent.atomic.AtomicInteger

internal object Notifications {
    private const val TRANSFERS = "easyconnect_results"
    private const val INCOMING = "easyconnect_incoming"
    private const val SHARING = "easyconnect_background"
    private const val REQUEST_ID = 1001
    const val SERVICE_ID = 1003
    private val nextId = AtomicInteger(1100)

    private fun manager(context: Context) = context.getSystemService(NotificationManager::class.java)

    fun ensureChannels(context: Context) {
        manager(context).createNotificationChannels(listOf(
            NotificationChannel(TRANSFERS, "Transfer results", NotificationManager.IMPORTANCE_DEFAULT),
            NotificationChannel(INCOMING, "Incoming requests", NotificationManager.IMPORTANCE_HIGH),
            NotificationChannel(SHARING, "Background sharing", NotificationManager.IMPORTANCE_LOW),
        ))
    }

    private fun openApp(context: Context) = PendingIntent.getActivity(context, 0,
        Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)

    private fun base(context: Context, channel: String) = NotificationCompat.Builder(context, channel)
        .setSmallIcon(R.drawable.ic_transfer_status)
        .setColor(0xff008f91.toInt())
        .setContentIntent(openApp(context))
        .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)

    fun sharing(context: Context, ready: Boolean, sending: Boolean, progress: Int? = null): Notification =
        base(context, SHARING)
            .setContentTitle(if (sending) "Sending files" else "EasyConnect background sharing")
            .setContentText(when {
                progress == 100 -> "Waiting for delivery confirmation"
                progress != null -> "$progress% sent"
                sending && ready -> "Sending now · ready to receive"
                sending -> "Transfer in progress"
                ready -> "Ready to receive from paired devices"
                else -> "Starting the receiver"
            })
            .apply { if (progress != null) setProgress(100, progress, progress == 100) }
            .setShowWhen(false)
            .setSilent(true)
            .setOnlyAlertOnce(true)
            .setOngoing(true)
            .build()

    fun updateSharing(context: Context, ready: Boolean, sending: Boolean, progress: Int?) {
        manager(context).notify(SERVICE_ID, sharing(context, ready, sending, progress))
    }

    fun notifyIncoming(context: Context, peerName: String, count: Int, bytes: Long) {
        if (!manager(context).areNotificationsEnabled()) return
        val details = "$count item(s) · %.1f MB".format(bytes / 1_000_000.0)
        manager(context).notify(REQUEST_ID, base(context, INCOMING)
            .setContentTitle("Incoming files from $peerName")
            .setContentText(details)
            .setStyle(NotificationCompat.BigTextStyle().bigText("$details\nOpen EasyConnect to review this transfer."))
            .addAction(R.drawable.ic_transfer_status, "Review transfer", openApp(context))
            .setCategory(NotificationCompat.CATEGORY_STATUS)
            .setAutoCancel(true)
            .build())
    }

    fun cancelIncoming(context: Context) = manager(context).cancel(REQUEST_ID)

    fun clipboardRequest(context: Context, pending: Boolean) {
        if (!pending) return manager(context).cancel(1004)
        if (!manager(context).areNotificationsEnabled()) return
        manager(context).notify(1004, base(context, TRANSFERS)
            .setContentTitle("Clipboard text received")
            .setContentText("Open EasyConnect to copy or dismiss it.")
            .setTimeoutAfter(300_000)
            .setAutoCancel(true)
            .build())
    }

    fun notifyComplete(context: Context, summary: String, received: Boolean = false, failed: Boolean = false) {
        if (!manager(context).areNotificationsEnabled()) return
        manager(context).notify(nextId.incrementAndGet(), base(context, TRANSFERS)
            .setContentTitle(if (failed) "Transfer failed" else if (received) "Files received" else "Files sent")
            .setContentText(summary)
            .setStyle(NotificationCompat.BigTextStyle().bigText(summary))
            .setAutoCancel(true)
            .build())
    }
}
