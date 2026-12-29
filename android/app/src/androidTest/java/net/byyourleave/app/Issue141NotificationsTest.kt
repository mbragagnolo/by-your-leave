package net.byyourleave.app

import android.app.Notification
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import net.byyourleave.app.Device.FINISHED
import net.byyourleave.app.Device.NEEDS_YOU
import net.byyourleave.app.Device.await
import net.byyourleave.app.Device.hold
import net.byyourleave.app.Device.on
import net.byyourleave.app.Device.permanent
import net.byyourleave.app.Device.permanentReads
import net.byyourleave.app.Device.raised
import net.byyourleave.app.FakeDashboard.StreamMode
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/**
 * Functional tests for issue #141, part 2 of #139: the phone app's
 * notifications over its own connection. Written from the brief alone,
 * before the build.
 *
 * They drive the real app on an Android emulator, in the app's own
 * process: a pairing is stored as the app stores one, the app is opened
 * from the launcher, and a stand-in for the network dashboard
 * ([FakeDashboard], on the device's loopback address) is the computer it
 * connects to. What they read is what the system shows for the app: its
 * notifications, their channels, and the alarms the system holds for it.
 * Not in CI (the brief's build notes: an instrumented test is not in CI).
 * They need an emulator of API 33 or later (AOSP image, no Google apps):
 *
 * ```
 * cd android && ./gradlew assembleDebug assembleDebugAndroidTest
 * adb -s emulator-5554 install -r -t app/build/outputs/apk/debug/app-debug.apk
 * adb -s emulator-5554 install -r -t app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk
 * adb -s emulator-5554 shell am instrument -w -e class net.byyourleave.app.Issue141NotificationsTest \
 *     net.byyourleave.app.test/androidx.test.runner.AndroidJUnitRunner
 * ```
 *
 * The run takes about half an hour: the reconnect, backoff and reminder
 * tests wait on the real clock (the brief's 60 s, its backoff, and
 * reminders up to two minutes away).
 *
 * `[default]`s settled for these tests, on the issue: the service starts
 * when the app is opened paired with "Notifications" on (on by default),
 * whatever was answered to the two permission questions; "half its
 * deadline" is halfway from the escalation's raising, as the log dates it,
 * to its deadline.
 *
 * The dashboard's keepalives are tested in Rust:
 * `crates/by-your-leave-dashboard/tests/issue141_keepalives.rs`.
 */
class Issue141NotificationsTest {
    private lateinit var dash: FakeDashboard

    @Before
    fun setUp() {
        Device.reset()
        Device.grantPermissions()
        dash = FakeDashboard(SESSION)
        Pairings(Device.context).pair(dash.origin, SESSION)
    }

    @After
    fun tearDown() {
        Device.reset()
        dash.close()
        setAirplane(false)
    }

    /** Open the app paired, and wait for its stream to the dashboard. */
    private fun connect() {
        Device.openApp()
        await(CONNECT_MS, {
            "#141: the app, opened paired with notifications on, opened no stream to the dashboard " +
                "within ${CONNECT_MS / 1000} s (requests: ${dash.requests()})"
        }) { dash.openStreams() > 0 }
    }

    private fun needsYou() = on(NEEDS_YOU)
    private fun finished() = on(FINISHED)
    private fun now() = System.currentTimeMillis()

    /** The fixed words of a notification raised for an event, as a person reads them. */
    private fun assertFixed(n: Device.Shown, text: String) {
        assertEquals("the title is the distribution's name", FakeDashboard.DESIGN_NAME, n.title)
        assertEquals("the text is only the fixed words", text, n.text)
    }

    // -- Done when: "Needs you" ------------------------------------------------

    /**
     * Done when: "Needs you: with the service running, an
     * `escalation.raised` or an `action.escalated` in the log raises one
     * notification on channel "Needs you". Its text is only "Something
     * needs you", with the distribution's name as the title." The channel
     * is of high importance (the parent's Channels). An `escalation.raised`.
     */
    @Test
    fun needs_you_an_escalation_raised_raises_one_notification_titled_with_the_distributions_name() {
        connect()
        dash.raise(dash.rootGoal())
        await(10_000, { "#141: no notification on \"Needs you\" for an escalation raised: ${Device.shown()}" }) {
            needsYou().isNotEmpty()
        }
        hold(3_000, { "#141: more than one notification for one escalation: ${needsYou()}" }) { needsYou().size > 1 }
        val n = needsYou().single()
        assertFixed(n, "Something needs you")
        assertEquals("\"Needs you\" is of high importance", NotificationManager.IMPORTANCE_HIGH, n.importance)
    }

    /**
     * Done when: "Needs you: ... an `action.escalated` in the log raises one
     * notification on channel "Needs you"." Behavior: "Frames that notify:
     * ... `action.escalated` (an action waiting for approval) → "Needs
     * you"". An action over the approval threshold: one "Needs you", the
     * fixed words only, none of the action's tool or arguments.
     */
    @Test
    fun needs_you_an_action_escalated_raises_one_notification_titled_with_the_distributions_name() {
        connect()
        dash.escalateAction(dash.rootGoal())
        await(10_000, { "#141: no notification on \"Needs you\" for an action escalated: ${Device.shown()}" }) {
            needsYou().isNotEmpty()
        }
        hold(3_000, { "#141: more than one notification for one action escalated: ${raised()}" }) { raised().size > 1 }
        val n = needsYou().single()
        assertFixed(n, "Something needs you")
        assertEquals("\"Needs you\" is of high importance", NotificationManager.IMPORTANCE_HIGH, n.importance)
        for (w in n.words) {
            assertFalse(
                "#141 (FR-NTF-3): the action's notification carries the dashboard's words: \"$w\"",
                w.lowercase().contains(FakeDashboard.CANARY.lowercase()),
            )
        }
    }

    /**
     * Behavior: "Holds: a budget, limit or repeat hold is an
     * `escalation.raised`, so it is "Needs you" (FR-NTF-1)."
     */
    @Test
    fun holds_a_budget_hold_and_a_repeat_hold_are_needs_you() {
        connect()
        dash.raise(dash.rootGoal(), kind = "budget")
        dash.raise(dash.rootGoal(), kind = "repeat")
        await(10_000, { "#141: a budget and a repeat hold did not raise two \"Needs you\": ${Device.shown()}" }) {
            needsYou().size == 2
        }
        needsYou().forEach { assertFixed(it, "Something needs you") }
    }

    // -- Done when: "Finished" ---------------------------------------------------

    /**
     * Done when: "Finished: a root goal's `goal.completed` or `goal.failed`
     * raises one on channel "Finished", "Work finished"." Completed. Low
     * importance (the parent's Channels).
     */
    @Test
    fun finished_a_root_goals_completion_raises_work_finished() {
        connect()
        dash.complete(dash.rootGoal())
        await(10_000, { "#141: no \"Finished\" for a root goal completed: ${Device.shown()}" }) { finished().isNotEmpty() }
        hold(3_000, { "#141: more than one \"Finished\" for one goal: ${finished()}" }) { finished().size > 1 }
        val n = finished().single()
        assertFixed(n, "Work finished")
        assertEquals("\"Finished\" is of low importance", NotificationManager.IMPORTANCE_LOW, n.importance)
    }

    /** Done when: "Finished: a root goal's ... `goal.failed` raises one on channel "Finished", "Work finished"." */
    @Test
    fun finished_a_root_goals_failure_raises_work_finished() {
        connect()
        dash.fail(dash.rootGoal())
        await(10_000, { "#141: no \"Finished\" for a root goal failed: ${Device.shown()}" }) { finished().isNotEmpty() }
        hold(3_000, { "#141: more than one \"Finished\" for one goal: ${finished()}" }) { finished().size > 1 }
        assertFixed(finished().single(), "Work finished")
    }

    /**
     * Done when: "Finished: ... A sub-goal's raises none." Behavior: "Root
     * goals: whether a goal is a root is read with the existing reads." A
     * sub-goal completes and another fails: nothing; then the root
     * completes, which shows the app was listening.
     */
    @Test
    fun finished_a_sub_goals_completion_or_failure_raises_none() {
        connect()
        val root = dash.rootGoal()
        val done = dash.subGoal(root)
        val failed = dash.subGoal(root)
        dash.complete(done)
        dash.fail(failed)
        hold(8_000, { "#141: a sub-goal's end raised a notification: ${raised()}" }) { raised().isNotEmpty() }
        dash.complete(root)
        await(10_000, { "#141: no \"Finished\" for the root after its sub-goals: ${Device.shown()}" }) {
            finished().isNotEmpty()
        }
        hold(3_000, { "#141: the sub-goals' ends were notified after all: ${raised()}" }) { raised().size > 1 }
    }

    /**
     * Behavior: "Root goals: ... A failed read → it is treated as a root and
     * notified, so nothing is missed [default]." A sub-goal completes while
     * the dashboard's reads fail: the app cannot tell, so it notifies.
     */
    @Test
    fun root_goals_when_the_read_fails_the_goal_is_treated_as_a_root() {
        connect()
        val sub = dash.subGoal(dash.rootGoal())
        dash.readsFail = true
        dash.complete(sub)
        await(15_000, { "#141: a goal's end went unnotified when its tree could not be read: ${Device.shown()}" }) {
            finished().isNotEmpty()
        }
        assertFixed(finished().single(), "Work finished")
    }

    // -- Behavior: "Frames that notify" ---------------------------------------------

    /**
     * Behavior: "Frames that notify: only `log` frames (`event: log`, data
     * `{seq,id,type,goal}`, `lib.rs` `log_frame`) with type
     * `escalation.raised` or `action.escalated` (an action waiting for
     * approval: `EscalationView.id` is either one) → "Needs you";
     * `goal.completed` or `goal.failed` → "Finished". All others are
     * ignored." Log frames of other types (the other `action.*` among
     * them), and frames of other events whose data names a notifying type,
     * raise nothing; an `escalation.raised` after them raises one.
     */
    @Test
    fun frames_only_log_frames_of_the_four_types_notify() {
        connect()
        val g = dash.rootGoal()
        dash.append("task.completed", g)
        dash.append("action.proposed", g)
        dash.append("action.approved", g)
        dash.append("action.rejected", g)
        dash.append("action.executed", g)
        dash.append("observation.recorded", g)
        dash.append("killswitch.engaged", null)
        dash.sendFrame("event: disconnected\ndata: {\"reason\":\"escalation.raised goal.completed\"}\n\n")
        dash.sendFrame("event: escalation.raised\ndata: {\"seq\":9001,\"id\":\"e9001\",\"type\":\"escalation.raised\",\"goal\":\"$g\"}\n\n")
        dash.sendFrame("event: action.escalated\ndata: {\"seq\":9002,\"id\":\"e9002\",\"type\":\"action.escalated\",\"goal\":\"$g\"}\n\n")
        dash.sendFrame("event: connected\ndata: {}\n\n")
        dash.sendFrame(": escalation.raised\n\n")
        hold(8_000, { "#141: a frame that does not notify raised a notification: ${raised()}" }) { raised().isNotEmpty() }
        dash.raise(g)
        await(10_000, { "#141: the escalation after the other frames raised nothing: ${Device.shown()}" }) {
            needsYou().isNotEmpty()
        }
        hold(3_000, { "#141: more than the one escalation was notified: ${raised()}" }) { raised().size > 1 }
    }

    // -- Done when: "Content-free" ----------------------------------------------

    /**
     * Done when: "Content-free: no notification text, title or extra holds
     * a goal's, action's or result's words (FR-NTF-3)." The parent: "No
     * goal, action or result text, nor on the lock screen" (the public
     * version too), and the Non-goals: "not even a pack's name". Every word
     * the dashboard serves about goals, escalations and results holds
     * [FakeDashboard.CANARY].
     */
    @Test
    fun content_free_no_notification_holds_a_goals_actions_or_results_words() {
        connect()
        dash.raise(dash.rootGoal(), failsAtMs = now() + 3 * HOUR)
        dash.complete(dash.rootGoal())
        dash.fail(dash.rootGoal())
        await(15_000, { "#141: the three events were not all notified: ${Device.shown()}" }) { raised().size == 3 }
        for (n in Device.shown()) {
            for (w in n.words) {
                assertFalse(
                    "#141 (FR-NTF-3): a notification on \"${n.channelName}\" carries the dashboard's words: \"$w\"",
                    w.lowercase().contains(FakeDashboard.CANARY.lowercase()),
                )
            }
        }
    }

    // -- Done when: "Answered" -------------------------------------------------

    /**
     * Done when: "Answered: an `escalation.answered` cancels that
     * escalation's notification and its reminders, for an action's
     * escalation as for any other." The notification of an
     * `escalation.raised`; the other one waiting stays.
     */
    @Test
    fun answered_an_answer_cancels_that_escalations_notification() {
        connect()
        val g = dash.rootGoal()
        val answered = dash.raise(g)
        dash.raise(g)
        await(10_000, { "#141: the two escalations were not notified: ${Device.shown()}" }) { needsYou().size == 2 }
        dash.answer(answered)
        await(10_000, { "#141: the answered escalation's notification stayed: ${needsYou()}" }) { needsYou().size == 1 }
        hold(3_000, { "#141: the answer cancelled the other escalation's notification too" }) { needsYou().isEmpty() }
    }

    /**
     * Done when: "Answered: ... for an action's escalation as for any
     * other." An action escalated is answered: its notification goes, and
     * the other escalation waiting keeps its own.
     */
    @Test
    fun answered_an_answer_cancels_an_action_escalations_notification() {
        connect()
        val g = dash.rootGoal()
        val action = dash.escalateAction(g)
        dash.raise(g)
        await(10_000, { "#141: the action and the escalation were not both notified: ${Device.shown()}" }) {
            needsYou().size == 2
        }
        dash.answer(action)
        await(10_000, { "#141: the answered action's notification stayed: ${needsYou()}" }) { needsYou().size == 1 }
        hold(3_000, { "#141: the action's answer cancelled the other escalation's notification too" }) { needsYou().isEmpty() }
    }

    /**
     * An escalation raised by [escalate] with a deadline two minutes away
     * gets its reminders scheduled (an alarm the system holds for the app,
     * Behavior: "Reminders: scheduled with `AlarmManager`"), and is answered
     * at once: its notification goes, and no reminder comes at half its
     * deadline, nor before the deadline.
     */
    private fun assertAnswerCancelsReminders(escalate: (failsAtMs: Long) -> String) {
        connect()
        val before = Device.alarms()
        val t0 = now()
        val e = escalate(t0 + 120_000)
        await(10_000, { "#141: the escalation was not notified: ${Device.shown()}" }) { needsYou().isNotEmpty() }
        await(10_000, { "#141: no reminder was scheduled (AlarmManager) for an escalation with a deadline: ${Device.alarms()}" }) {
            (Device.alarms() - before.toSet()).isNotEmpty()
        }
        dash.answer(e)
        await(10_000, { "#141: the answered escalation's notification stayed: ${needsYou()}" }) { needsYou().isEmpty() }
        hold(t0 + 130_000 - now(), { "#141: a reminder came for an answered escalation: ${raised()}" }) {
            raised().isNotEmpty()
        }
    }

    /**
     * Done when: "Answered: an `escalation.answered` cancels that
     * escalation's notification and its reminders". An `escalation.raised`.
     */
    @Test
    fun answered_an_answer_cancels_that_escalations_reminders() {
        assertAnswerCancelsReminders { failsAt -> dash.raise(dash.rootGoal(), failsAtMs = failsAt) }
    }

    /** Done when: "Answered: ... and its reminders, for an action's escalation as for any other." */
    @Test
    fun answered_an_answer_cancels_an_action_escalations_reminders() {
        assertAnswerCancelsReminders { failsAt -> dash.escalateAction(dash.rootGoal(), failsAtMs = failsAt) }
    }

    /**
     * Behavior: "Which escalation was answered: the log frame carries no
     * `caused_by`, so on an `escalation.answered` the app re-reads the
     * waiting escalations and cancels the notifications and reminders of
     * those no longer waiting [default]." Three escalations are notified.
     * One stops waiting with no answer (the escalations read drops it, and
     * no frame that notifies says so); then another is answered. On that
     * answer, both are cancelled, and the third, still waiting, stays.
     */
    @Test
    fun which_escalation_was_answered_an_answer_cancels_every_one_no_longer_waiting() {
        connect()
        val g = dash.rootGoal()
        val dropped = dash.raise(g)
        val answered = dash.escalateAction(g)
        dash.raise(g)
        await(10_000, { "#141: the three escalations were not notified: ${Device.shown()}" }) { needsYou().size == 3 }
        dash.stopWaiting(dropped)
        Thread.sleep(2_000)
        dash.answer(answered)
        await(10_000, { "#141: on an answer, the notifications of those no longer waiting stayed: ${needsYou()}" }) {
            needsYou().size == 1
        }
        hold(3_000, { "#141: the answer cancelled the notification of one still waiting" }) { needsYou().isEmpty() }
    }

    // -- Done when: "Reminders" ------------------------------------------------

    /** Nothing raised was posted from [from] on: the escalation's notification is not raised again. */
    private fun quiet(from: Long) = raised().none { it.postTime >= from }

    /** A notification raised (posted again, or a new one) at or after [at]: a reminder. */
    private fun remindedAt(at: Long) = raised().any { it.postTime >= at }

    /**
     * Done when: "Reminders: an escalation unanswered at half its deadline
     * raises a reminder ..." Behavior: "Reminders: scheduled with
     * `AlarmManager` (inexact allowed)". Raised now, failing in two
     * minutes: nothing more before the first minute is out, a reminder
     * after it and before the deadline. The reminder is content-free too.
     */
    @Test
    fun reminders_an_unanswered_escalation_is_reminded_at_half_its_deadline() {
        connect()
        val t0 = now()
        dash.raise(dash.rootGoal(), failsAtMs = t0 + 120_000)
        await(10_000, { "#141: the escalation was not notified: ${Device.shown()}" }) { needsYou().isNotEmpty() }
        hold(t0 + 55_000 - now(), { "#141: a reminder came before half the deadline: ${raised()}" }) {
            !quiet(t0 + 12_000)
        }
        await(t0 + 120_000 - now(), { "#141: no reminder by the deadline, half of it was a minute: ${raised()}" }) {
            remindedAt(t0 + 60_000)
        }
        for (n in raised()) {
            assertTrue("#141: a reminder carries the dashboard's words: ${n.words}", n.words.none { it.lowercase().contains(FakeDashboard.CANARY.lowercase()) })
        }
    }

    /**
     * Done when: "Reminders: ... and another one hour before its deadline
     * when that is later than the half." An escalation raised (in the log)
     * two hours ago, failing an hour and a half minute from now: its half
     * is past, and one hour before its deadline is 90 s away. The phone
     * hears of it when it connects, as after a night off.
     */
    @Test
    fun reminders_one_hour_before_the_deadline_when_that_is_later_than_the_half() {
        val t0 = now()
        dash.raise(dash.rootGoal(), failsAtMs = t0 + HOUR + 90_000, raisedAtMs = t0 - 2 * HOUR)
        connect()
        await(15_000, { "#141: the escalation waiting at connect was not notified: ${Device.shown()}" }) {
            needsYou().isNotEmpty()
        }
        val settled = now() + 15_000
        hold(t0 + 85_000 - now(), { "#141: a reminder came before one hour before the deadline: ${raised()}" }) {
            now() >= settled && !quiet(settled)
        }
        await(t0 + 180_000 - now(), { "#141: no reminder one hour before the deadline: ${raised()}" }) {
            remindedAt(t0 + 89_000)
        }
    }

    /**
     * Done when: "Reminders: ... another one hour before its deadline when
     * that is later than the half." When it is earlier, there is none: an
     * escalation whose one-hour-before falls 30 s from now and its half 90 s
     * from now is reminded at the half only.
     */
    @Test
    fun reminders_no_reminder_one_hour_before_the_deadline_when_that_is_earlier_than_the_half() {
        val t0 = now()
        // Raised 57.5 min ago, failing in 60.5 min: the half is t0 + 90 s,
        // one hour before the deadline t0 + 30 s.
        dash.raise(dash.rootGoal(), failsAtMs = t0 + HOUR + 30_000, raisedAtMs = t0 - HOUR + 150_000)
        connect()
        await(15_000, { "#141: the escalation waiting at connect was not notified: ${Device.shown()}" }) {
            needsYou().isNotEmpty()
        }
        val settled = now() + 15_000
        hold(t0 + 85_000 - now(), { "#141: a reminder came one hour before the deadline, earlier than the half: ${raised()}" }) {
            now() >= settled && !quiet(settled)
        }
        await(t0 + 180_000 - now(), { "#141: no reminder at half the deadline: ${raised()}" }) { remindedAt(t0 + 89_000) }
    }

    /**
     * Behavior: "Deadlines: the reminders' deadline is the escalation's
     * `fails_at_ms` from the escalations read (`EscalationView`, D-109).
     * None → no reminders." An escalation with no deadline leaves the
     * system holding no alarm for the app; one with a deadline does. (The
     * reminder tests above time the reminders from `fails_at_ms`.)
     */
    @Test
    fun deadlines_an_escalation_without_one_gets_no_reminders() {
        connect()
        val before = Device.alarms()
        dash.raise(dash.rootGoal())
        await(10_000, { "#141: the escalation was not notified: ${Device.shown()}" }) { needsYou().isNotEmpty() }
        hold(10_000, { "#141: an escalation with no deadline got an alarm: ${Device.alarms()} (before: $before)" }) {
            (Device.alarms() - before.toSet()).isNotEmpty()
        }
        dash.raise(dash.rootGoal(), failsAtMs = now() + 3 * HOUR)
        await(10_000, { "#141: an escalation with a deadline got no alarm (AlarmManager): ${Device.alarms()}" }) {
            (Device.alarms() - before.toSet()).isNotEmpty()
        }
    }

    /**
     * Behavior: "Reminders: at fire time the app checks over the connection
     * when it can, and skips an answered one." The stream is down when the
     * owner answers elsewhere, so no frame tells the app; the dashboard's
     * reads still answer. At half the deadline no reminder comes.
     */
    @Test
    fun reminders_at_fire_time_one_answered_meanwhile_is_skipped() {
        connect()
        val t0 = now()
        val e = dash.raise(dash.rootGoal(), failsAtMs = t0 + 120_000)
        await(10_000, { "#141: the escalation was not notified: ${Device.shown()}" }) { needsYou().isNotEmpty() }
        dash.streamMode = StreamMode.DROP
        dash.cut()
        dash.answer(e)
        hold(t0 + 130_000 - now(), { "#141: a reminder came for an escalation answered meanwhile: ${raised()}" }) {
            !quiet(t0 + 12_000)
        }
    }

    /**
     * Behavior: "Reminders: ... When it can't check, it reminds anyway
     * [default]." The computer cannot be reached at all at half the
     * deadline: the reminder still comes.
     */
    @Test
    fun reminders_when_it_cannot_check_it_reminds_anyway() {
        connect()
        val t0 = now()
        dash.raise(dash.rootGoal(), failsAtMs = t0 + 120_000)
        await(10_000, { "#141: the escalation was not notified: ${Device.shown()}" }) { needsYou().isNotEmpty() }
        dash.unreachable()
        await(t0 + 125_000 - now(), { "#141: no reminder while the computer could not be reached: ${raised()}" }) {
            remindedAt(t0 + 59_000)
        }
    }

    // -- Done when: "Reconnect" ------------------------------------------------

    /**
     * Done when: "Reconnect: after the stream is cut, the app reconnects and
     * raises what it missed exactly once. It reads the waiting escalations
     * and the goals finished since its last frame." While the stream is
     * down an escalation is raised, a root goal finishes and a sub-goal
     * does: after the reconnect the escalation and the root are notified
     * once each, the sub-goal not, and the escalation notified before the
     * cut is not raised again. A second cut and reconnect change nothing.
     */
    @Test
    fun reconnect_what_was_missed_is_raised_exactly_once() {
        connect()
        val root = dash.rootGoal()
        dash.raise(root)
        await(10_000, { "#141: the first escalation was not notified: ${Device.shown()}" }) { needsYou().size == 1 }
        val first = needsYou().single()

        dash.streamMode = StreamMode.DROP
        dash.cut()
        val missedRoot = dash.rootGoal()
        dash.raise(missedRoot)
        dash.complete(dash.rootGoal())
        dash.complete(dash.subGoal(root))
        dash.streamMode = StreamMode.ACCEPT
        await(20_000, { "#141: the app did not reconnect after the stream was cut: ${dash.attempts()}" }) {
            dash.accepted().size >= 2
        }
        await(15_000, { "#141: what was missed was not raised after the reconnect: ${Device.shown()}" }) {
            needsYou().size == 2 && finished().size == 1
        }
        hold(5_000, { "#141: more was raised than was missed: ${raised()}" }) { raised().size > 3 }
        val again = needsYou().first { it.key == first.key }
        assertEquals("#141: the escalation notified before the cut was raised again", first.postTime, again.postTime)

        val shown = raised().associate { it.key to it.postTime }
        dash.cut()
        await(20_000, { "#141: the app did not reconnect after the second cut: ${dash.attempts()}" }) {
            dash.accepted().size >= 3
        }
        hold(10_000, { "#141: a second reconnect raised something again: ${raised()} (before: $shown)" }) {
            raised().associate { it.key to it.postTime } != shown
        }
    }

    /**
     * Done when: "Reconnect: ... raises what it missed exactly once. It
     * reads the waiting escalations". The parent: "On reconnect, the app
     * reads the escalations read to raise or cancel what it missed." An
     * escalation answered while the stream was down: its notification goes.
     */
    @Test
    fun reconnect_an_answer_missed_while_cut_cancels_the_notification() {
        connect()
        val e = dash.raise(dash.rootGoal())
        await(10_000, { "#141: the escalation was not notified: ${Device.shown()}" }) { needsYou().isNotEmpty() }
        dash.streamMode = StreamMode.DROP
        dash.cut()
        dash.answer(e)
        dash.streamMode = StreamMode.ACCEPT
        await(20_000, { "#141: the app did not reconnect: ${dash.attempts()}" }) { dash.accepted().size >= 2 }
        await(15_000, { "#141: an escalation answered while cut kept its notification: ${needsYou()}" }) {
            needsYou().isEmpty()
        }
    }

    /**
     * Behavior: "No repeats: each notification is keyed by the event's `id`.
     * One already raised is not raised again". The same frame twice.
     */
    @Test
    fun no_repeats_the_same_event_twice_is_raised_once() {
        connect()
        val e = dash.raise(dash.rootGoal())
        await(10_000, { "#141: the escalation was not notified: ${Device.shown()}" }) { needsYou().isNotEmpty() }
        val first = needsYou().single()
        dash.sendFrame(dash.logFrame(dash.event(e)))
        hold(5_000, { "#141: the same event was raised again: ${needsYou()}" }) {
            needsYou().size != 1 || needsYou().single().postTime != first.postTime
        }
    }

    // -- Behavior: the connection ----------------------------------------------

    /**
     * Behavior: "No byte for 60 s → reconnect". A stream that sends nothing
     * after its opening frame, not even keepalives: the app opens a new one
     * after about a minute (the screen stays on, so the app is awake).
     */
    @Test
    fun connection_no_byte_for_60_s_reconnects() {
        dash.keepaliveMs = null
        connect()
        val opened = dash.accepted().first().atMs
        await(95_000, { "#141: a silent stream was kept past 60 s: ${dash.attempts()}" }) { dash.attempts().size >= 2 }
        val gap = dash.attempts()[1].atMs - opened
        assertTrue("#141: the app reconnected after ${gap / 1000.0} s of silence, not about 60 s", gap in 55_000..90_000)
    }

    /**
     * Behavior: "No byte for 60 s → reconnect". The pair of the one above:
     * keepalives every 20 s are bytes, and the stream is kept.
     */
    @Test
    fun connection_a_stream_with_keepalives_is_kept() {
        dash.keepaliveMs = 20_000
        connect()
        hold(95_000, { "#141: the app dropped a stream that had keepalives: ${dash.attempts()}" }) {
            dash.attempts().size > 1
        }
    }

    /** The gaps between the app's connects to the stream, in ms. */
    private fun gaps(): List<Long> = dash.attempts().map { it.atMs }.zipWithNext { a, b -> b - a }

    /**
     * Behavior: "... reconnect, with backoff 1 s, 2 s, 4 s … up to 60 s; a
     * successful connect resets it." Connects that fail come 1, 2, 4 and
     * 8 s apart; after one succeeds and its stream is cut, the next comes
     * within about a second again.
     */
    @Test
    fun connection_the_backoff_doubles_from_1_s_and_a_connect_resets_it() {
        dash.streamMode = StreamMode.DROP
        Device.openApp()
        await(CONNECT_MS + 20_000, { "#141: the app did not keep trying to connect: ${dash.attempts()}" }) {
            dash.attempts().size >= 5
        }
        gaps().take(4).zip(listOf(1_000L, 2_000L, 4_000L, 8_000L)).forEach { (gap, want) ->
            assertTrue(
                "#141: the backoff ${gaps()} is not 1 s, 2 s, 4 s, 8 s",
                gap >= want * 3 / 4 && gap <= want + 2_000,
            )
        }
        dash.streamMode = StreamMode.ACCEPT
        await(40_000, { "#141: the app did not connect once the dashboard took it: ${dash.attempts()}" }) {
            dash.openStreams() > 0
        }
        val cutAt = now()
        dash.cut()
        await(10_000, { "#141: no reconnect after the cut: ${dash.attempts()}" }) {
            dash.attempts().any { it.atMs > cutAt }
        }
        val next = dash.attempts().first { it.atMs > cutAt }.atMs - cutAt
        assertTrue("#141: after a successful connect the backoff was not reset: ${next} ms", next <= 3_000)
    }

    /** Behavior: "... with backoff 1 s, 2 s, 4 s … up to 60 s". It stops growing at 60 s. */
    @Test
    fun connection_the_backoff_stops_at_60_s() {
        dash.streamMode = StreamMode.DROP
        Device.openApp()
        // 1 + 2 + 4 + 8 + 16 + 32 + 60 s, and some.
        await(CONNECT_MS + 150_000, { "#141: the app did not keep trying to connect: ${dash.attempts()}" }) {
            dash.attempts().size >= 8
        }
        val g = gaps()
        assertTrue("#141: the backoff ${g} did not reach 32 s", g[5] in 24_000..36_000)
        assertTrue("#141: the backoff ${g} did not stop at 60 s", g[6] in 45_000..62_000)
    }

    /**
     * Whether the device has a default network, as the system says it
     * (`dumpsys connectivity`): asked through the shell, so the test needs
     * none of the app's permissions.
     */
    private fun online(): Boolean {
        val line = Device.shell("dumpsys connectivity").lineSequence()
            .firstOrNull { it.startsWith("Active default network:") } ?: return false
        return !line.contains("none")
    }

    private fun setAirplane(on: Boolean) {
        Device.shell("cmd connectivity airplane-mode ${if (on) "enable" else "disable"}")
    }

    /**
     * Behavior: "Network-change callbacks reconnect at once." The phone
     * loses its network and gets it back: the app connects again within a
     * few seconds of the network's return, not after a backoff or the 60 s.
     */
    @Test
    fun connection_a_network_change_reconnects_at_once() {
        connect()
        setAirplane(true)
        await(20_000, { "the emulator did not go offline" }) { !online() }
        Thread.sleep(3_000)
        val off = now()
        setAirplane(false)
        await(60_000, { "the emulator did not come back online" }) { online() }
        val back = now()
        await(back - now() + 5_000, { "#141: the app did not reconnect at once when the network came back: ${dash.attempts()} (back at $back)" }) {
            dash.attempts().any { it.atMs > off }
        }
    }

    // -- What the user sees: the permanent notification ----------------------

    /**
     * What the user sees: "The permanent notification: "Connected to
     * *name*" ... on its own silent channel, "Connection"." Behavior: "The
     * service: a foreground service". It is the foreground service's.
     */
    @Test
    fun permanent_notification_reads_connected_on_its_own_silent_channel() {
        connect()
        await(10_000, { "#141: no permanent notification reading \"Connected to …\": ${Device.shown()}" }) {
            permanentReads()?.contains("Connected to ") == true
        }
        val n = permanent()!!
        assertTrue("#141: the channel \"Connection\" is not silent: importance ${n.importance}", n.importance in 1..NotificationManager.IMPORTANCE_LOW)
        assertTrue("#141: the permanent notification is not a foreground service's", n.flags and Notification.FLAG_FOREGROUND_SERVICE != 0)
        assertTrue("#141: the permanent notification is on the channel of a notification raised", needsYou().isEmpty() && finished().isEmpty())
    }

    /** What the user sees: "The permanent notification: ... or "Reconnecting…"". While a connect is under way after a cut. */
    @Test
    fun permanent_notification_reads_reconnecting_while_the_stream_is_down() {
        connect()
        dash.streamMode = StreamMode.HANG
        dash.cut()
        await(10_000, { "#141: the permanent notification does not read \"Reconnecting…\": ${permanentReads()}" }) {
            permanentReads()?.contains("Reconnecting…") == true
        }
        dash.streamMode = StreamMode.ACCEPT
        dash.cut()
        await(30_000, { "#141: the permanent notification does not read \"Connected to …\" again: ${permanentReads()}" }) {
            permanentReads()?.contains("Connected to ") == true
        }
    }

    /**
     * What the user sees: "Can't reach the computer: after 3 failed connects
     * in a row while the phone has a network, the permanent notification
     * reads "Can't reach *name*. Is Tailscale on, in this phone user?" until
     * a connect succeeds [default]." Not after two; after the third; gone
     * once a connect succeeds.
     */
    @Test
    fun cant_reach_after_three_failed_connects_the_permanent_notification_asks_about_tailscale() {
        connect()
        val hint = Regex("""Can't reach .+\. Is Tailscale on, in this phone user\?""")
        fun asks() = permanentReads()?.let { hint.containsMatchIn(it) } == true
        dash.streamMode = StreamMode.DROP
        val cutAt = now()
        dash.cut()
        fun failed() = dash.attempts().count { it.atMs > cutAt && it.mode == StreamMode.DROP }
        await(20_000, { "#141: the app did not try to reconnect: ${dash.attempts()}" }) { failed() >= 2 }
        if (failed() == 2) {
            assertFalse("#141: the hint showed after two failed connects: ${permanentReads()}", asks())
        }
        await(20_000, { "#141: no third failed connect: ${dash.attempts()}" }) { failed() >= 3 }
        await(3_000, { "#141: after three failed connects the permanent notification reads: ${permanentReads()}" }) { asks() }
        dash.streamMode = StreamMode.ACCEPT
        await(40_000, { "#141: the app did not connect again: ${dash.attempts()}" }) { dash.openStreams() > 0 }
        await(5_000, { "#141: the hint stayed after a connect succeeded: ${permanentReads()}" }) { !asks() }
    }

    // -- Done when: "Unpaired" ---------------------------------------------------

    private fun forgotten(): Boolean {
        val p = Pairings(Device.context)
        return p.origin == null && p.session == null
    }

    /**
     * Done when: "Unpaired: the stream's clean end after the phone is
     * removed stops the service and returns the app to pairing." Behavior:
     * "Removal: a clean end of the chunked stream (`0\r\n\r\n`) ... →
     * unpaired: clear the session, stop the service." The clean end alone
     * tells it: the dashboard still answers, and the app does not come
     * back for it.
     */
    @Test
    fun unpaired_the_streams_clean_end_stops_the_service_and_clears_the_session() {
        connect()
        await(10_000, { "#141: no permanent notification while connected: ${Device.shown()}" }) { permanent() != null }
        val endedAt = now()
        dash.removePhone(refuseAfter = false)
        await(15_000, { "#141: the service still runs after the stream ended cleanly: ${Device.shown()}" }) {
            permanent() == null
        }
        assertTrue("#141: the session is still kept after the stream ended cleanly", forgotten())
        hold(10_000, { "#141: the app came back for a stream that ended cleanly: ${dash.attempts()}" }) {
            dash.attempts().any { it.atMs > endedAt }
        }
    }

    /**
     * Behavior: "Removal: ... or a 401 on reconnecting → unpaired: clear the
     * session, stop the service." The stream drops, and the reconnect is
     * refused 401.
     */
    @Test
    fun unpaired_a_401_on_reconnecting_stops_the_service_and_clears_the_session() {
        connect()
        await(10_000, { "#141: no permanent notification while connected: ${Device.shown()}" }) { permanent() != null }
        dash.streamMode = StreamMode.UNAUTHORIZED
        dash.cut()
        await(20_000, { "#141: the app did not reconnect: ${dash.attempts()}" }) {
            dash.attempts().any { it.mode == StreamMode.UNAUTHORIZED }
        }
        await(15_000, { "#141: the service still runs after a 401: ${Device.shown()}" }) { permanent() == null }
        assertTrue("#141: the session is still kept after a 401", forgotten())
        val refused = dash.attempts().size
        hold(10_000, { "#141: the app kept trying after a 401: ${dash.attempts()}" }) { dash.attempts().size > refused }
    }

    // -- Behavior: "The service" ------------------------------------------------

    /**
     * Behavior: "The service: a foreground service of type `specialUse`,
     * with the `PROPERTY_SPECIAL_USE_FGS_SUBTYPE` property giving its
     * reason ... Not `dataSync`".
     */
    @Test
    fun the_service_is_a_special_use_foreground_service_with_its_reason() {
        val pm = Device.context.packageManager
        val services = pm.getPackageInfo(Device.pkg, PackageManager.GET_SERVICES).services.orEmpty()
        val special = services.filter { it.foregroundServiceType and ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE != 0 }
        assertTrue("#141: no foreground service of type specialUse in ${services.map { it.name }}", special.isNotEmpty())
        for (s in special) {
            val reason = runCatching {
                pm.getProperty(PackageManager.PROPERTY_SPECIAL_USE_FGS_SUBTYPE, ComponentName(Device.pkg, s.name)).string
            }.getOrNull()
            assertNotNull("#141: ${s.name} gives no reason (PROPERTY_SPECIAL_USE_FGS_SUBTYPE)", reason?.takeIf { it.isNotBlank() })
        }
        assertTrue(
            "#141: a service is of type dataSync, which Android 15+ stops after 6 h in 24",
            services.none { it.foregroundServiceType and ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC != 0 },
        )
    }

    /** Behavior: "No wake lock." While the stream is open, the app holds no wake lock (`dumpsys power`). */
    @Test
    fun connection_no_wake_lock_is_held_while_connected() {
        connect()
        val uid = Device.context.applicationInfo.uid
        hold(10_000, { "#141: the app holds a wake lock while connected:\n${wakeLocks(uid)}" }) { wakeLocks(uid).isNotEmpty() }
    }

    /** The wake locks `dumpsys power` lists for [uid]. */
    private fun wakeLocks(uid: Int): List<String> {
        val text = Device.shell("dumpsys power")
        val section = text.substringAfter("Wake Locks:", "").substringBefore("\n\n")
        return section.lines().filter { it.contains("uid=$uid") || it.contains("uid=$uid ") }
    }

    /**
     * Behavior: "With "Start at boot" on, it starts on `BOOT_COMPLETED`."
     * Here, only that the app is told of the boot: a receiver for
     * `BOOT_COMPLETED`, and the permission it needs. That the service runs
     * after a real reboot is verify-feature's.
     */
    @Test
    fun start_at_boot_the_app_receives_boot_completed() {
        val pm = Device.context.packageManager
        val receivers = pm.queryBroadcastReceivers(Intent(Intent.ACTION_BOOT_COMPLETED).setPackage(Device.pkg), 0)
        assertTrue("#141: no receiver for BOOT_COMPLETED", receivers.isNotEmpty())
        val asked = pm.getPackageInfo(Device.pkg, PackageManager.GET_PERMISSIONS).requestedPermissions.orEmpty()
        assertTrue("#141: the app does not ask for RECEIVE_BOOT_COMPLETED", "android.permission.RECEIVE_BOOT_COMPLETED" in asked)
    }

    private companion object {
        /** A session token as the dashboard gives one: hex. */
        const val SESSION = "5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee5e5510a0c0ffee14100141"
        const val CONNECT_MS = 20_000L
        const val HOUR = 60 * 60 * 1000L
    }
}
