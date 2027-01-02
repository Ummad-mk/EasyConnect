package com.easysystem.easyconnect

import android.content.Context
import android.net.wifi.WifiManager
import android.os.Build
import android.os.PowerManager

/** Best-effort protection against sleep during bulk uploads. Never hold locks while idle. */
@Suppress("DEPRECATION")
internal inline fun <T> withUploadPower(context: Context, enabled: Boolean, send: () -> T): T {
    if (!enabled) return send()
    val app = context.applicationContext
    val cpu = runCatching {
        app.getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "EasyConnect:Upload")
            .apply { acquire(10 * 60 * 1000L) }
    }.getOrNull()
    val wifi = runCatching {
        // A client Wi-Fi lock cannot accelerate a hotspot's own access point.
        val network = app.getSystemService(android.net.ConnectivityManager::class.java)
        val caps = network.getNetworkCapabilities(network.activeNetwork)
        if (caps?.hasTransport(android.net.NetworkCapabilities.TRANSPORT_WIFI) != true) return@runCatching null
        val mode = if (Build.VERSION.SDK_INT >= 29) WifiManager.WIFI_MODE_FULL_LOW_LATENCY
            else WifiManager.WIFI_MODE_FULL_HIGH_PERF
        app.getSystemService(WifiManager::class.java)
            .createWifiLock(mode, "EasyConnect:Upload").apply { acquire() }
    }.getOrNull()
    try {
        return send()
    } finally {
        runCatching { if (wifi?.isHeld == true) wifi.release() }
        runCatching { if (cpu?.isHeld == true) cpu.release() }
    }
}
