package com.larder.reminders

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.os.Build
import androidx.annotation.Keep
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import java.util.Calendar
import java.util.concurrent.TimeUnit

/**
 * Called from Rust (`crates/app/src/android.rs`). Rust decides what to say on
 * each day; this class stores that plan and makes sure [ReminderWorker] runs
 * once a day, even when the app is closed.
 *
 * `@Keep`: only Rust uses this class, through JNI, so without it the release
 * build's code shrinker (R8) removes it (see [LarderKeys]).
 */
@Keep
class LarderReminders(private val activity: Activity) {
    private val context = activity.applicationContext

    /** Replaces the stored plan (JSON, see `plan_json` in the infrastructure crate). */
    fun schedule(json: String) {
        Reminders.prefs(context).edit().putString(Reminders.KEY_PLAN, json).apply()
        val request = PeriodicWorkRequestBuilder<ReminderWorker>(1, TimeUnit.DAYS)
            .setInitialDelay(millisUntilNext(Reminders.HOUR_OF_DAY), TimeUnit.MILLISECONDS)
            .build()
        // KEEP: once the daily job exists, a new plan does not move its time.
        WorkManager.getInstance(context).enqueueUniquePeriodicWork(
            Reminders.WORK_NAME,
            ExistingPeriodicWorkPolicy.KEEP,
            request,
        )
    }

    /** Shows a reminder now: 1 if shown (or already shown today), 0 if notifications are off. */
    fun notifyNow(title: String, body: String): Int =
        if (Reminders.show(context, title, body)) 1 else 0

    /**
     * Asks for the notification permission (Android 13 and later) if it is
     * not granted. Called at each launch; Android itself stops showing the
     * question after it was refused twice.
     */
    fun requestPermission() {
        if (Build.VERSION.SDK_INT < 33) return
        val granted = ContextCompat.checkSelfPermission(
            context, Manifest.permission.POST_NOTIFICATIONS,
        ) == PackageManager.PERMISSION_GRANTED
        if (granted) return
        activity.runOnUiThread {
            ActivityCompat.requestPermissions(
                activity, arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1,
            )
        }
    }

    private fun millisUntilNext(hour: Int): Long {
        val now = Calendar.getInstance()
        val next = (now.clone() as Calendar).apply {
            set(Calendar.HOUR_OF_DAY, hour)
            set(Calendar.MINUTE, 0)
            set(Calendar.SECOND, 0)
            set(Calendar.MILLISECOND, 0)
            if (!after(now)) add(Calendar.DAY_OF_MONTH, 1)
        }
        return next.timeInMillis - now.timeInMillis
    }
}
