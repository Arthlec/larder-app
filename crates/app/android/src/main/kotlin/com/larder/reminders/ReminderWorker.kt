package com.larder.reminders

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.work.Worker
import androidx.work.WorkerParameters
import org.json.JSONArray
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/** Runs daily: shows today's entry of the stored plan, if any. No Rust involved. */
class ReminderWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        val prefs = Reminders.prefs(applicationContext)
        val today = Reminders.today()
        val plan = prefs.getString(Reminders.KEY_PLAN, null) ?: return Result.success()
        val entry = Reminders.entryFor(plan, today) ?: return Result.success()
        Reminders.show(applicationContext, entry.first, entry.second)
        return Result.success()
    }
}

internal object Reminders {
    const val WORK_NAME = "larder-expiry-reminder"
    const val KEY_PLAN = "plan"
    const val KEY_LAST_SHOWN = "last_shown"
    const val HOUR_OF_DAY = 9
    private const val CHANNEL_ID = "expiry"
    private const val NOTIFICATION_ID = 1

    fun prefs(context: Context): SharedPreferences =
        context.getSharedPreferences("larder_reminders", Context.MODE_PRIVATE)

    fun today(): String = SimpleDateFormat("yyyy-MM-dd", Locale.US).format(Date())

    /** (title, body) planned for `day`, from `[{"on":"YYYY-MM-DD","title":...,"body":...}]`. */
    fun entryFor(plan: String, day: String): Pair<String, String>? {
        val entries = try {
            JSONArray(plan)
        } catch (e: org.json.JSONException) {
            return null
        }
        for (i in 0 until entries.length()) {
            val entry = entries.optJSONObject(i) ?: continue
            if (entry.optString("on") == day) {
                return entry.optString("title") to entry.optString("body")
            }
        }
        return null
    }

    /** At most one reminder a day, whether it comes from the app or the worker. */
    fun show(context: Context, title: String, body: String): Boolean {
        val prefs = prefs(context)
        val today = today()
        if (prefs.getString(KEY_LAST_SHOWN, null) == today) return true
        val manager = NotificationManagerCompat.from(context)
        if (!manager.areNotificationsEnabled()) return false
        if (Build.VERSION.SDK_INT >= 26) {
            val channel = NotificationChannel(
                CHANNEL_ID, "Food to use soon", NotificationManager.IMPORTANCE_DEFAULT,
            )
            channel.description = "Daily reminder of food that is expired or about to expire"
            context.getSystemService(NotificationManager::class.java)
                .createNotificationChannel(channel)
        }
        val launch = context.packageManager.getLaunchIntentForPackage(context.packageName)
        val tap = launch?.let {
            PendingIntent.getActivity(
                context, 0, it,
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
        }
        val notification = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_popup_reminder)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setContentIntent(tap)
            .setAutoCancel(true)
            .build()
        try {
            manager.notify(NOTIFICATION_ID, notification)
        } catch (e: SecurityException) {
            return false
        }
        prefs.edit().putString(KEY_LAST_SHOWN, today).apply()
        return true
    }
}
