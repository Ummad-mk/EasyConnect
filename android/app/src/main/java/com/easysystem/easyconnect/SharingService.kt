package com.easysystem.easyconnect

import android.Manifest
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.wifi.WifiManager
import android.os.Build
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import androidx.core.content.ContextCompat
import org.json.JSONObject

/** Owns the socket and incoming notifications independently of the activity. */
class SharingService : Service() {
    companion object {
        private val receiver = Executors.newSingleThreadScheduledExecutor()
        private var publishedGeneration = -1L
        @Volatile var outgoingBytes = 0L
        @Volatile var port = 0
            private set

        fun start(context: Context, sending: Boolean = false) {
            ContextCompat.startForegroundService(context,
                Intent(context, SharingService::class.java).putExtra("sending", sending))
        }
    }

    private val prefs by lazy { getSharedPreferences("easyconnect_ui", MODE_PRIVATE) }
    private var lock: WifiManager.MulticastLock? = null
    private var destination: String? = null
    private var offerId: String? = null
    private var textId: String? = null
    private var lastProgress: Int? = null
    private var lastSending = false
    @Volatile private var sending = false
    private var task: java.util.concurrent.ScheduledFuture<*>? = null

    override fun onBind(intent: Intent?) = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        sending = intent?.getBooleanExtra("sending", false) == true
        lastSending = sending
        Notifications.ensureChannels(this)
        startForeground(Notifications.SERVICE_ID, Notifications.sharing(this, port > 0, sending))
        if (intent == null && !(prefs.getBoolean("background", false) && prefs.getBoolean("receive", true))) {
            stopSelf(startId)
            return START_NOT_STICKY
        }
        if (task == null) {
            task = receiver.scheduleWithFixedDelay({
                runCatching { refresh() }.onFailure {
                    android.util.Log.w("EasyConnect", "Background sharing update failed", it)
                }
            }, 0, 850, TimeUnit.MILLISECONDS)
        }
        return if (prefs.getBoolean("background", false)) START_STICKY else START_NOT_STICKY
    }

    private fun refresh() {
        val receive = prefs.getBoolean("receive", true)
        NativeBridge.nativeEnableClipboard(receive && prefs.getBoolean("clipboard", true))
        val internal = prefs.getBoolean("internal", false)
        val nextDestination = if (internal) File(filesDir, "Received") else DownloadInbox.spool(this)
        val previousPort = port
        if (receive) {
            if (lock == null) {
                lock = getSystemService(WifiManager::class.java)?.createMulticastLock("EasyConnect:receiver")
                lock?.acquire()
            }
            if (destination != nextDestination.absolutePath || !NativeBridge.nativeListenerAlive()) {
                nextDestination.mkdirs()
                val state = File(filesDir, "easyconnect")
                port = NativeBridge.nativeStartListener(state.absolutePath, nextDestination.absolutePath, 44550)
                    .coerceAtLeast(0)
                if (port > 0) destination = nextDestination.absolutePath
            }
        } else if (destination != null) {
            stopReceiver()
        }
        val total = outgoingBytes
        val progress = if (sending && total > 0)
            (100.0 * NativeBridge.nativeSentBytes() / total).toInt().coerceIn(0, 100) else null
        if (port != previousPort || progress != lastProgress || lastSending != (total > 0 && sending)) {
            lastSending = total > 0 && sending
            Notifications.updateSharing(this, port > 0, sending && total > 0, progress)
            lastProgress = progress
        }

        val alerts = prefs.getBoolean("alerts", true)
        val nextText = if (alerts) NativeBridge.pendingText()?.first else null
        if (nextText != textId) {
            Notifications.clipboardRequest(this, nextText != null)
            textId = nextText
        }
        val offer = NativeBridge.nativePendingOffer().takeIf { it.isNotBlank() }
            ?.let { runCatching { JSONObject(it) }.getOrNull() }
        val nextOfferId = if (alerts) offer?.optString("transfer_id") else null
        if (nextOfferId != offerId) {
            if (offer != null && nextOfferId != null) {
                Notifications.notifyIncoming(this, offer.optString("peer_name"),
                    offer.optInt("item_count"), offer.optLong("total_bytes"))
            } else Notifications.cancelIncoming(this)
            offerId = nextOfferId
        }

        val generation = NativeBridge.nativeReceivedGeneration()
        val canPublish = Build.VERSION.SDK_INT >= 29 ||
            checkSelfPermission(Manifest.permission.WRITE_EXTERNAL_STORAGE) == PackageManager.PERMISSION_GRANTED
        if (generation != publishedGeneration) {
            val count = if (!internal && canPublish) DownloadInbox.publish(this) else 0
            if (alerts && (count > 0 || generation > 0 && (internal || !canPublish))) {
                Notifications.notifyComplete(this,
                    if (count > 0) "$count item(s) saved to Downloads" else "Files saved in EasyConnect",
                    received = true)
            }
            publishedGeneration = generation
        }
    }

    private fun stopReceiver() {
        NativeBridge.nativeStopListener()
        port = 0
        destination = null
        lock?.takeIf { it.isHeld }?.release()
        lock = null
        Notifications.cancelIncoming(this)
        Notifications.clipboardRequest(this, false)
    }

    override fun onDestroy() {
        task?.cancel(false)
        receiver.execute { stopReceiver() }
        super.onDestroy()
    }
}

/** Restore a previously enabled receiver after Android finishes booting. */
class SharingBootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED) return
        val prefs = context.getSharedPreferences("easyconnect_ui", Context.MODE_PRIVATE)
        if (prefs.getBoolean("background", false) && prefs.getBoolean("receive", true)) {
            runCatching { SharingService.start(context) }
                .onFailure { android.util.Log.w("EasyConnect", "Could not restore background sharing", it) }
        }
    }
}
