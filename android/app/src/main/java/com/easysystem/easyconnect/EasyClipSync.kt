package com.easysystem.easyconnect

import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.view.ViewTreeObserver
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.platform.LocalView
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** Android only grants clipboard access to the focused app. Never poll from a background service. */
@Composable
internal fun EasyClipSync(peer: PeerItem?, stateDir: String, report: (String) -> Unit) {
    val view = LocalView.current
    val scope = rememberCoroutineScope()
    val result = rememberUpdatedState(report)
    DisposableEffect(view, peer?.deviceId, peer?.lastAddr) {
        val context = view.context
        val prefs = context.getSharedPreferences("easyconnect_ui", Context.MODE_PRIVATE)
        val manager = context.getSystemService(ClipboardManager::class.java)
        val observer = view.viewTreeObserver
        var sending: Job? = null
        fun changed() {
            val destination = peer ?: return
            val address = destination.lastAddr?.takeIf { it.isNotBlank() } ?: return
            if (!view.hasWindowFocus() || Build.VERSION.SDK_INT < 26) return
            val description = manager.primaryClipDescription ?: return
            if (description.label?.toString() == "EasyConnect received") return
            val timestamp = description.timestamp
            if (timestamp <= prefs.getLong("easyclipSince", Long.MAX_VALUE) ||
                timestamp < System.currentTimeMillis() - 300_000 ||
                description.extras?.getBoolean("android.content.extra.IS_SENSITIVE", false) == true ||
                !description.hasMimeType("text/plain")) return
            sending?.cancel()
            sending = scope.launch {
                delay(180)
                if (!view.hasWindowFocus() || prefs.getString("easyclipPeer", null) != destination.deviceId) return@launch
                val clip = manager.primaryClip ?: return@launch
                if (clip.description.timestamp != timestamp || clip.itemCount != 1) return@launch
                val text = clip.getItemAt(0).text?.toString() ?: return@launch
                if (text.isBlank() || text.length > 32768 || text.trim().matches(Regex("[0-9]{4,8}"))) return@launch
                prefs.edit().putLong("easyclipSince", timestamp).apply()
                val sent = withContext(Dispatchers.IO) {
                    runCatching { JSONObject(NativeBridge.nativeSendClipboard(
                        stateDir, address, destination.deviceId, text
                    )).optBoolean("ok") }.getOrDefault(false)
                }
                result.value(if (sent) "Sent to EasyClip on ${destination.name}"
                    else "Couldn’t sync. Check the PC connection and EasyClip permission.")
            }
        }
        val listener = ClipboardManager.OnPrimaryClipChangedListener { changed() }
        val focus = ViewTreeObserver.OnWindowFocusChangeListener { if (it) changed() }
        if (peer != null) {
            manager.addPrimaryClipChangedListener(listener)
            observer.addOnWindowFocusChangeListener(focus)
            changed()
        }
        onDispose {
            sending?.cancel()
            if (peer != null) {
                manager.removePrimaryClipChangedListener(listener)
                if (observer.isAlive) observer.removeOnWindowFocusChangeListener(focus)
            }
        }
    }
}
