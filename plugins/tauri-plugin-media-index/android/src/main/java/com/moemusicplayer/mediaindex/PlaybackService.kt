package com.moemusicplayer.mediaindex

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioManager
import android.os.Build
import android.os.SystemClock
import android.util.Log
import android.view.KeyEvent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DefaultDataSource
import androidx.media3.extractor.ExtractorsFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.analytics.AnalyticsListener
import androidx.media3.exoplayer.audio.AudioSink
import androidx.media3.exoplayer.audio.AudioTrackAudioOutputProvider
import androidx.media3.exoplayer.source.DefaultMediaSourceFactory
import androidx.media3.extractor.DefaultExtractorsFactory
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicLong
import java.util.concurrent.atomic.AtomicBoolean
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

/**
 * The Android-owned single-track playback endpoint. Queue traversal remains in Rust; this
 * service only executes Rust commands and reports MediaSession transport requests.
 */
@UnstableApi
class PlaybackService : MediaSessionService() {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val artworkExecutor = ThreadPoolExecutor(
        1,
        1,
        0L,
        TimeUnit.MILLISECONDS,
        ArrayBlockingQueue(1),
        { runnable -> Thread(runnable, "moe-playback-artwork").apply { isDaemon = true } },
    )
    // The covers of remote tracks wait on a server, so they have a worker of their own: a local track chosen next must
    // not queue its artwork behind a server that does not answer.
    private val remoteCoverExecutor = ThreadPoolExecutor(
        1,
        1,
        0L,
        TimeUnit.MILLISECONDS,
        ArrayBlockingQueue(1),
        { runnable -> Thread(runnable, "moe-playback-remote-cover").apply { isDaemon = true } },
    )
    private lateinit var pollThread: HandlerThread
    private lateinit var pollHandler: Handler
    private var exoPlayer: ExoPlayer? = null
    /** The output sink's own position, the source of the reported position ([PlaybackPositionRules]). */
    private val sinkPositionRecord = SinkPositionRecord()
    private val outputPositionReading = OutputPositionReading()
    /** Diagnostics only (`setprop log.tag.MoePosProbe DEBUG`, read at service start). */
    private var positionProbe: PositionProbe? = null
    /** The chosen output device and what the AudioTrack really uses (ADR 0044). */
    @Volatile private var outputRouter: AudioOutputRouter? = null
    private var noisyReceiver: BroadcastReceiver? = null
    /** The Bluetooth sample-rate follow (ADR 0051). */
    @Volatile private var bluetoothRate: BluetoothRateFollow? = null
    @Volatile private var bluetoothCodec: BluetoothCodecChoiceFollow? = null
    /** Media3's output provider with the USB exclusive output in front (ADR 0047). */
    @Volatile private var usbOutputProvider: UsbAudioOutputProvider? = null
    private var session: MediaSession? = null
    private var sessionPlayer: Player? = null
    private val commandInFlight = AtomicBoolean(false)
    private var queueCapabilities = QueueCapabilities(canNext = false, canPrevious = false)
    private var stopped = false
    private var endedEventLoadInstance: Long? = null
    @Volatile private var pendingLoadAck: JSONObject? = null
    private var expectedLoadCommandId: String? = null
    private var loadInstance = 0L
    private var lastSnapshotSentAt = 0L
    @Volatile private var serviceDestroyed = false
    private var serviceGeneration = 0L
    private val loadFence = PlaybackLoadFence()
    @Volatile private var artworkPreparationCommandId: String? = null
    private var artworkPreparationFuture: java.util.concurrent.Future<*>? = null
    // A new track is switched to only after its file has been opened and recognised (ADR 0036). The check runs on a
    // worker of its own (a file on a server can take seconds, and one that never answers must not block the next
    // check), while the track that plays goes on playing.
    private val preflightExecutor = ThreadPoolExecutor(
        0,
        8,
        20L,
        TimeUnit.SECONDS,
        java.util.concurrent.SynchronousQueue(),
        { runnable -> Thread(runnable, "moe-playback-preflight").apply { isDaemon = true } },
    )
    private val loadGate = LoadPreflightGate()
    private var mediaPreflight: MediaPreflight? = null
    @Volatile private var preflightCommandId: String? = null
    private var preflightRequestId = ""
    private var preflightRemote = false
    @Volatile private var playbackActive = false
    private val loadAckTimeout = Runnable {
        val ack = pendingLoadAck ?: return@Runnable
        if (!loadFence.cancel(expectedLoadCommandId)) return@Runnable
        pendingLoadAck = null
        expectedLoadCommandId = null
        val player = exoPlayer
        player?.stop()
        player?.clearMediaItems()
        stopped = true
        ack.put("error", "Android media source did not become ready within ${LOAD_ACK_TIMEOUT_MS}ms")
        sendAck(ack)
    }
    private val preflightTimeout = Runnable {
        val commandId = preflightCommandId ?: return@Runnable
        preflightCommandId = null
        // Whatever the check answers later is dropped; the choice is refused now.
        loadGate.cancel(commandId)
        rejectLoad(
            commandId,
            preflightRequestId,
            if (preflightRemote) REMOTE_LINK_LOST_MESSAGE else "Opening the file took too long",
        )
    }
    private val artworkPreparationTimeout = Runnable {
        val commandId = artworkPreparationCommandId ?: return@Runnable
        artworkPreparationCommandId = null
        artworkPreparationFuture?.cancel(true)
        artworkPreparationFuture = null
        reportEvent(JSONObject().apply {
            put("kind", "ack")
            put("commandId", commandId)
            put("requestId", artworkPreparationRequestId)
            put("serviceGeneration", serviceGeneration)
            put("error", "Timed out preparing Android artwork before media load")
            put("snapshot", snapshot(exoPlayer))
        })
        commandInFlight.set(false)
    }
    private var artworkPreparationRequestId = ""

    override fun onCreate() {
        super.onCreate()
        activeInstance = this
        System.loadLibrary("moemusicplayer_lib")
        serviceGeneration = SERVICE_GENERATIONS.incrementAndGet()

        val extractors = DefaultExtractorsFactory().setConstantBitrateSeekingEnabled(true)
        // DSD (.dsf), WavPack (.wv) and FLAC (.flac) tracks arrive as moedsd://, moewv:// and moeflac:// URIs (remote
        // ones as moeremote://); they are served as 32-bit float WAV by the Rust converters (ADR 0016, ADR 0025,
        // ADR 0043), so float PCM output is enabled for them.
        val dataSources = DsdAwareDataSourceFactory(DefaultDataSource.Factory(this))
        mediaPreflight = MediaPreflight(dataSources, extractors)
        // Media3 keeps its existing native float path for 24/32-bit integer and float PCM. The chain converter
        // covers the remaining PCM encodings without bypassing the normal 16-bit playback processing.
        val renderers = object : DefaultRenderersFactory(this) {
            override fun buildAudioSink(
                context: android.content.Context,
                enableFloatOutput: Boolean,
                enableAudioTrackPlaybackParams: Boolean,
            ): androidx.media3.exoplayer.audio.AudioSink =
                // Every audio effect (the DSD gain, then the visual effect's tap) wraps the whole sink: every played
                // buffer passes its input, whatever the encoding and the output; Media3 skips the processor chain for
                // 24/32-bit and float PCM (ADR 0016, ADR 0056). Innermost, at the same output stage, the rate
                // conversion for an output that does not take the track's rate (ADR 0065).
                OutputEffectsAudioSink(OutputRateConversionSink(androidx.media3.exoplayer.audio.DefaultAudioSink.Builder(context)
                    .setEnableFloatOutput(enableFloatOutput)
                    .setEnableAudioTrackPlaybackParams(enableAudioTrackPlaybackParams)
                    // Native DSD (ADR 0049): the raw slots of a DSD track must not meet the float converter.
                    .setAudioProcessorChain(FloatAwareAudioProcessorChain { UsbExclusiveEngine.source.nativeDsd })
                    // The default AudioTrack provider, watched so the settings page can show where the track is
                    // really routed (ADR 0044), behind the USB exclusive output, which takes a track only when the
                    // switch is on and the chosen USB device can play it (ADR 0047).
                    .setAudioOutputProvider(
                        UsbAudioOutputProvider(
                            context,
                            RouteObservingOutputProvider(
                                AudioTrackAudioOutputProvider.Builder(context).build(),
                                outputPositionReading,
                            ) { track ->
                                outputRouter?.observeTrack(track)
                            },
                        ) { outputRouter?.currentPreference() }.also { usbOutputProvider = it },
                    )
                    .build(), ::outputConversionRate),
                    positionRecord = sinkPositionRecord,
                    positionReading = outputPositionReading,
                )
        }.setEnableAudioFloatOutput(true)
            // For the formats Media3 still decodes with MediaCodec (MP3, AAC, Vorbis, Opus…), a decoder that fails to
            // initialise falls back to the next one the device offers.
            .setEnableDecoderFallback(true)
        val player = ExoPlayer.Builder(this, renderers)
            .setMediaSourceFactory(DefaultMediaSourceFactory(dataSources, extractors))
            .setAudioAttributes(
                AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MUSIC).build(),
                true,
            )
            .build()
        // Headphones or a DAC unplugged pause the player, as Media3's own handling would, except for the noisy that
        // Android sends when our USB exclusive claim or hand-back detaches or rebinds the kernel driver (ADR 0047).
        noisyReceiver = object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                if (intent.action != AudioManager.ACTION_AUDIO_BECOMING_NOISY) return
                if (UsbExclusiveEngine.noisyFromOwnHandOver()) {
                    Log.i("MoeMediaIndex", "becoming noisy ignored: it follows our own USB exclusive claim or hand-back")
                    return
                }
                exoPlayer?.takeIf { it.playWhenReady }?.pause()
            }
        }.also { receiver ->
            val filter = IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY)
            if (Build.VERSION.SDK_INT >= 33) registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED)
            else registerReceiver(receiver, filter)
        }
        // First of the listeners: a snapshot another listener reports for the same event already sees the new segment.
        player.addListener(sinkSegmentListener(player))
        player.addListener(object : Player.Listener {
            override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) {
                // The player stopped wanting to play (a pause of the user, also while buffering): the USB exclusive
                // claim ends now. A pause for buffering keeps playWhenReady and never comes here; the next track of the
                // queue does not either. The Bluetooth pre-play hold only delays a start and keeps the claim (ADR 0047).
                if (!playWhenReady && prePlayHold == null) UsbExclusiveEngine.idle("已暫停")
                // Pause → play: the `resume` trigger of the shared retry rule (a transient USB fallback tries again).
                if (playWhenReady) usbRetryTrigger(OutputRetryRules.Trigger.RESUME)
            }

            override fun onPlaybackStateChanged(playbackState: Int) {
                playbackActive = player.isPlaying
                if (playbackState == Player.STATE_READY) {
                    pendingLoadAck?.let { ack ->
                    val currentItem = player.currentMediaItem
                        if (!loadFence.matchesReady(
                                currentItem?.mediaId,
                                currentItem?.localConfiguration?.tag as? String,
                            )
                        ) return@let
                        loadFence.finish(expectedLoadCommandId)
                        pendingLoadAck = null
                        expectedLoadCommandId = null
                        sendAck(ack)
                    }
                }
                if (playbackState == Player.STATE_ENDED) {
                    // The claim goes on here: Rust decides what follows (the next entry, the same one again for
                    // Repeat One) and sends queue_ended when nothing does (ADR 0047).
                    reportEndedOnce()
                }
                reportSnapshot()
            }

            override fun onIsPlayingChanged(isPlaying: Boolean) {
                playbackActive = isPlaying
                reportSnapshot()
            }

            override fun onPlayerError(error: androidx.media3.common.PlaybackException) {
                // A track loaded as native DSD whose USB output cannot be used goes on through the PCM converter.
                if (retryDsdThroughPcm(player)) return
                pendingLoadAck?.let { ack ->
                    pendingLoadAck = null
                    loadFence.finish(expectedLoadCommandId)
                    expectedLoadCommandId = null
                    mainHandler.removeCallbacks(loadAckTimeout)
                    ack.put("error", remoteLinkLostMessage(error) ?: error.message ?: "Android audio decoder failed")
                    sendAck(ack)
                }
                reportSnapshot()
            }
        })
        player.addListener(clockListener)
        exoPlayer = player
        val router = AudioOutputRouter(this, mainHandler, { device -> player.setPreferredAudioDevice(device) }, ::readRealMixerRate)
        outputRouter = router
        router.mixerLookup.onFlingerRate = { portId, hz -> mainHandler.post { onFlingerMixerRate(portId, hz) } }
        player.addAnalyticsListener(object : AnalyticsListener {
            override fun onAudioTrackInitialized(
                eventTime: AnalyticsListener.EventTime,
                audioTrackConfig: AudioSink.AudioTrackConfig,
            ) {
                router.onTrackInitialized(audioTrackConfig)
                onHeldTrackInitialized(audioTrackConfig.sampleRate)
            }

            override fun onAudioTrackReleased(
                eventTime: AnalyticsListener.EventTime,
                audioTrackConfig: AudioSink.AudioTrackConfig,
            ) = router.onTrackReleased()
        })
        // Bluetooth sample-rate follow (ADR 0051): saved original rates of an earlier run go back when the setting is off.
        bluetoothRate = BluetoothRateFollow.create(this).also { follow ->
            follow.setEnabled(readBluetoothRateFollow())
            follow.restorePendingIfOff()
            follow.serviceStarted(router.attachedA2dpAddresses())
        }
        // The choice lives in settings.json (read by Rust); it applies with no Activity or WebView around.
        router.setPreference(readOutputPreference())
        readUsbExclusive()?.let(UsbExclusiveEngine::setEnabled)
        lastUsbDevices = readUsbDevices()
        router.onDevicesChanged = ::onDevicesChanged
        // The AudioTrack's route changed: the `routeChanged` trigger of the shared retry rule.
        router.onRouteChanged = { usbRetryTrigger(OutputRetryRules.Trigger.ROUTE_CHANGED) }
        router.start()
        // A USB audio device already attached and not permitted is asked for as soon as the service is up (foreground only).
        autoAskUsbPermission("service-start")
        // Listen for the Bluetooth codec from the start, so a headset that connects while the app runs is known.
        BluetoothCodecWatch.ensure(this)
        // Bluetooth codec priority list (ADR 0052): the stored order applies when a headset connects.
        bluetoothCodec = BluetoothCodecChoiceFollow.create(this).also { follow ->
            val codecPrefs = readBluetoothCodecPrefs()
            appliedCodecPrefs = codecPrefs
            follow.start(codecPrefs, router.attachedA2dpAddresses())
        }
        val forwarding = QueueAwarePlayer(player)
        sessionPlayer = forwarding
        val launchIntent = packageManager.getLaunchIntentForPackage(packageName)
        val sessionActivity = launchIntent?.let {
            PendingIntent.getActivity(
                this,
                0,
                it,
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
        }
        val builtSession = MediaSession.Builder(this, forwarding)
            .apply { if (sessionActivity != null) setSessionActivity(sessionActivity) }
            .setCallback(object : MediaSession.Callback {
                override fun onMediaButtonEvent(
                    session: MediaSession,
                    controllerInfo: MediaSession.ControllerInfo,
                    intent: Intent,
                ): Boolean = ignoreBluetoothPauseKey(controllerInfo, intent)
            })
            .build()
        session = builtSession
        // The service is started with startService and no in-app MediaController ever connects, so
        // Media3 would never learn about the session and never post its media notification. Adding it
        // explicitly lets DefaultMediaNotificationProvider show the MediaStyle notification (cover,
        // title, artist, previous / play-pause / next from the queue-aware commands), promote the
        // service to a mediaPlayback foreground service while playing, and remove it on stop.
        addSession(builtSession)

        pollThread = HandlerThread("moe-playback-command-poll").apply { start() }
        pollHandler = Handler(pollThread.looper)
        scheduleCommandPoll(0L)
        scheduleSnapshotSample()
        positionProbe = PositionProbe.create(
            mainHandler,
            sinkPositionRecord,
            outputPositionReading,
            reported = { player -> reportedPosition(player) },
        ) { exoPlayer }
        reportServiceReady()
        // Whatever Rust holds now is applied (a push may have come before this service existed).
        reconcileOutput("service start")
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaSession? = session

    /** Swiping the app away while paused/stopped clears the notification and ends the service. */
    override fun onTaskRemoved(rootIntent: Intent?) {
        val player = exoPlayer
        if (player == null || !player.playWhenReady || player.mediaItemCount == 0) {
            stopSelf()
        }
    }

    /**
     * The playback clock for the GL lyrics overlay (ADR 0032): every event that changes the position's course publishes a
     * [ClockSnapshot] (and wakes the render thread, which samples it at once); while the overlay wants it, a poll
     * publishes the newest reported position every [CLOCK_POLL_MS]. Main thread (the player's thread) only.
     */
    private val clockListener = object : Player.Listener {
        override fun onIsPlayingChanged(isPlaying: Boolean) {
            publishClock(true)
            ensureClockPolling()
        }

        override fun onPlaybackStateChanged(playbackState: Int) = publishClock(true)

        // A pause while buffering changes no `isPlaying`: 「暫停時隱藏」 needs it too.
        override fun onPlayWhenReadyChanged(playWhenReady: Boolean, reason: Int) = publishClock(true)

        override fun onMediaItemTransition(mediaItem: androidx.media3.common.MediaItem?, reason: Int) = publishClock(true)

        // A seek (from the app, the notification or a headset) is a manual jump: the lyrics clock jumps with it.
        override fun onPositionDiscontinuity(
            oldPosition: Player.PositionInfo,
            newPosition: Player.PositionInfo,
            reason: Int,
        ) = publishClock(
            true,
            manualJump = reason == Player.DISCONTINUITY_REASON_SEEK || reason == Player.DISCONTINUITY_REASON_SEEK_ADJUSTMENT,
        )

        override fun onPlaybackParametersChanged(playbackParameters: androidx.media3.common.PlaybackParameters) = publishClock(true)
    }
    /**
     * Opens a new segment of [sinkPositionRecord] at every change of the position's course that the sink may not see
     * at once (ADR 0028): a seek or other discontinuity, another media item, and the start of playing (the sink is not
     * asked while paused, so its last position is of the time before). The player message runs on the playback thread
     * after the command that caused the event, so the positions written after it are of the new course.
     */
    private fun sinkSegmentListener(player: ExoPlayer) = object : Player.Listener {
        private fun newSegment() {
            val number = sinkPositionRecord.requestNewSegment()
            player.createMessage { _, _ -> sinkPositionRecord.startSegment(number) }.send()
        }

        override fun onPositionDiscontinuity(
            oldPosition: Player.PositionInfo,
            newPosition: Player.PositionInfo,
            reason: Int,
        ) = newSegment()

        override fun onMediaItemTransition(mediaItem: androidx.media3.common.MediaItem?, reason: Int) = newSegment()

        override fun onIsPlayingChanged(isPlaying: Boolean) {
            if (isPlaying) newSegment()
        }
    }
    private val sinkPositionScratch = LongArray(SinkPositionRecord.FIELDS)

    /** Main thread. The position reported to Rust and its time, from the sink when it can be trusted. */
    private fun reportedPosition(player: Player): PlaybackPositionRules.Reported {
        val nowNanos = System.nanoTime()
        sinkPositionRecord.read(sinkPositionScratch)
        return PlaybackPositionRules.choose(
            sinkUs = sinkPositionScratch[0],
            sinkAtNanos = sinkPositionScratch[1],
            offsetUs = sinkPositionScratch[2],
            recordSegment = sinkPositionScratch[3],
            currentSegment = sinkPositionRecord.requestedSegment,
            currentPositionMs = player.currentPosition,
            playing = player.isPlaying,
            speed = player.playbackParameters.speed,
            durationMs = player.duration.takeIf { it >= 0L },
            nowNanos = nowNanos,
            recordSounding = sinkPositionScratch[4] != 0L,
            recordIntervalNanos = sinkPositionScratch[5],
        )
    }

    private var clockPolling = false
    private val clockPoll = object : Runnable {
        override fun run() {
            if (serviceDestroyed || LyricsClock.demand.get() <= 0 || !playbackActive) {
                clockPolling = false
                return
            }
            publishClock(false)
            mainHandler.postDelayed(this, CLOCK_POLL_MS)
        }
    }

    internal fun ensureClockPolling() {
        if (clockPolling || serviceDestroyed || LyricsClock.demand.get() <= 0 || !playbackActive) return
        clockPolling = true
        mainHandler.postDelayed(clockPoll, CLOCK_POLL_MS)
    }

    /**
     * Publishes the clock for the GL overlay from the position reported to Rust ([reportedPosition]: the sink's own
     * record with its time, "not sounding yet" held at the start of the course, the pause position, the drain after the
     * end of a track), with the interval the render thread caps its advance by (the sink's update interval plus this
     * poll's, `PlaybackClockRules.readingIntervalMs`).
     */
    internal fun publishClock(wake: Boolean, manualJump: Boolean = false) {
        val player = exoPlayer
        val item = player?.currentMediaItem
        if (player == null || item == null) {
            if (wake) LyricsClock.clear()
            return
        }
        val state = player.playbackState
        val active = state == Player.STATE_READY || state == Player.STATE_BUFFERING
        val reported = reportedPosition(player)
        LyricsClock.publish(
            trackId = item.mediaId,
            positionMs = reported.positionMs,
            playing = player.isPlaying,
            speed = player.playbackParameters.speed,
            active = active,
            durationMs = player.duration.takeIf { it > 0 } ?: FloatingLyricsRules.NO_TIME,
            nowNanos = System.nanoTime(),
            wake = wake,
            readAtNanos = reported.atNanos,
            intervalMs = PlaybackClockRules.readingIntervalMs(reported.measureIntervalMs, CLOCK_POLL_MS),
            manualJump = manualJump,
            wantsPlay = player.playWhenReady || heldWantsPlay(),
            buffering = state == Player.STATE_BUFFERING || heldWantsPlay(),
        )
    }

    override fun onDestroy() {
        if (activeInstance === this) activeInstance = null
        outputRouter?.shutdown()
        bluetoothRate?.shutdown()
        bluetoothRate = null
        bluetoothCodec?.shutdown()
        bluetoothCodec = null
        mainHandler.removeCallbacks(clockPoll)
        positionProbe?.stop()
        positionProbe = null
        clockPolling = false
        LyricsClock.clear()
        serviceDestroyed = true
        playbackActive = false
        mainHandler.removeCallbacks(loadAckTimeout)
        mainHandler.removeCallbacks(artworkPreparationTimeout)
        artworkPreparationFuture?.cancel(true)
        artworkExecutor.shutdownNow()
        remoteCoverExecutor.shutdownNow()
        preflightExecutor.shutdownNow()
        mainHandler.removeCallbacks(preflightTimeout)
        artworkPreparationCommandId?.let { commandId ->
            reportEvent(JSONObject().apply {
                put("kind", "ack")
                put("commandId", commandId)
                put("requestId", artworkPreparationRequestId)
                put("error", "Android playback service stopped during artwork preparation")
                put("snapshot", snapshot(exoPlayer))
            })
        }
        artworkPreparationCommandId = null
        preparedArtworkBytes.clear()
        pendingLoadAck?.let { ack ->
            pendingLoadAck = null
            loadFence.cancel(expectedLoadCommandId)
            expectedLoadCommandId = null
            ack.put("error", "Android playback service stopped while loading")
            sendAck(ack)
        }
        outputRouter?.stop()
        outputRouter = null
        noisyReceiver?.let { receiver -> runCatching { unregisterReceiver(receiver) } }
        noisyReceiver = null
        UsbExclusiveEngine.release("播放服務結束")
        pollHandler.removeCallbacksAndMessages(null)
        pollThread.quitSafely()
        session?.let { removeSession(it) }
        session?.release()
        session = null
        sessionPlayer = null
        exoPlayer?.release()
        exoPlayer = null
        super.onDestroy()
    }

    private fun scheduleCommandPoll(delayMs: Long) {
        pollHandler.postDelayed({
            if (serviceDestroyed) return@postDelayed
            val acquired = commandInFlight.compareAndSet(false, true)
            // A load that is still being awaited (a slow server) does not hold the next command back: a newer choice of
            // track takes over from it (Rust gave up waiting for the old one).
            if (acquired || PlaybackCommandGate.mayPreempt(
                    pendingLoadAck != null,
                    artworkPreparationCommandId != null,
                    preflightCommandId != null,
                )
            ) {
                val command = try {
                    nativePollPlaybackCommand()
                } catch (_: UnsatisfiedLinkError) {
                    null
                } catch (_: RuntimeException) {
                    null
                }
                if (command != null) {
                    mainHandler.post {
                        if (serviceDestroyed) commandInFlight.set(false) else dispatchCommand(command)
                    }
                } else if (acquired) {
                    commandInFlight.set(false)
                }
            }
            pollOutputSettings()
            pollUsbRetry()
            scheduleCommandPoll(if (playbackActive) ACTIVE_POLL_INTERVAL_MS else IDLE_POLL_INTERVAL_MS)
        }, delayMs)
    }

    /** The output settings generation this service reconciled last (-1: none yet); read on the poll thread. */
    @Volatile private var reconciledGeneration = -1L
    @Volatile private var reconcilePosted = false
    @Volatile private var usbRetryPosted = false

    /**
     * Poll thread, every round. Rust moved the output settings generation (a setter ran): the main thread compares and
     * re-applies only the differences ([reconcileOutput]), so a push that failed or found no service still applies
     * within one poll. Memory only (one JNI read).
     */
    private fun pollOutputSettings() {
        val generation = readOutputSettingsGeneration() ?: return
        if (generation == reconciledGeneration || reconcilePosted) return
        reconcilePosted = true
        mainHandler.post {
            reconcilePosted = false
            if (!serviceDestroyed) reconcileOutput("settings generation $generation")
        }
    }

    /**
     * Poll thread, every round. The shared retry rule's waits (SETTLE 500 ms after an automatic trigger, MIN_GAP
     * 1000 ms between attempts) are polled here: the command poll runs every 50 ms while playing and every 250 ms
     * otherwise, fine enough for those waits, so no timer of its own is needed. Memory only.
     */
    private fun pollUsbRetry() {
        if (usbRetryPosted || !UsbExclusiveEngine.retryDue(SystemClock.elapsedRealtime())) return
        usbRetryPosted = true
        mainHandler.post {
            usbRetryPosted = false
            if (!serviceDestroyed) runUsbRetry("shared retry rule")
        }
    }

    /** The DSD passthrough switch as last applied (the load's decision or [reconsiderDsd]); null: never in this service. */
    private var appliedDsdPassthrough: Boolean? = null
    private var appliedDsdNoNative256: Boolean? = null

    /** The Bluetooth codec priority list prefs as last applied; null: none read yet. */
    private var appliedCodecPrefs: String? = null

    /**
     * Main thread. The service's self-reconcile: what Rust holds is compared with what this service applied, and only
     * the differences go through the same idempotent `apply*` paths a push uses ([OutputReconcileRules.diff]). The
     * generation is read before the values, so a change that lands in between is seen again at the next poll.
     */
    private fun reconcileOutput(why: String) {
        val generation = readOutputSettingsGeneration()
        val desired = OutputReconcileRules.Desired(
            preference = readOutputPreference(),
            usbExclusive = readUsbExclusive(),
            dsdPassthrough = readDsdPassthrough(),
            bluetoothRateFollow = readBluetoothRateFollowState(),
            bluetoothCodecPrefs = readBluetoothCodecPrefs(),
            dsdNoNative256 = readDsdNoNative256(),
        )
        val applied = OutputReconcileRules.Applied(
            preference = outputRouter?.currentPreference(),
            usbExclusive = UsbExclusiveEngine.enabled,
            dsdPassthrough = appliedDsdPassthrough,
            bluetoothRateFollow = bluetoothRate?.settingEnabled,
            bluetoothCodecPrefs = appliedCodecPrefs,
            dsdNoNative256 = appliedDsdNoNative256,
        )
        if (generation != null) reconciledGeneration = generation
        val changes = OutputReconcileRules.diff(desired, applied)
        if (changes.isEmpty()) return
        Log.i("MoeMediaIndex", "output reconcile ($why): applying again $changes")
        for (change in changes) {
            when (change) {
                OutputReconcileRules.Change.OUTPUT_PREFERENCE ->
                    (desired.preference as? PreferenceReading.Known)?.let { applyOutputPreference(it.preference) }
                OutputReconcileRules.Change.USB_EXCLUSIVE -> desired.usbExclusive?.let { applyUsbExclusive(it) }
                OutputReconcileRules.Change.DSD_PASSTHROUGH -> applyDsdPassthrough()
                OutputReconcileRules.Change.BLUETOOTH_RATE_FOLLOW ->
                    desired.bluetoothRateFollow?.let { applyBluetoothRateFollow(this, it) }
                OutputReconcileRules.Change.BLUETOOTH_CODEC_PREFS ->
                    applyBluetoothCodecPrefs(this, OutputReconcileRules.codecPrefsEnabled(desired.bluetoothCodecPrefs))
            }
        }
    }

    private fun scheduleSnapshotSample() {
        mainHandler.postDelayed({
            if (serviceDestroyed) return@postDelayed
            if (playbackActive) reportSnapshot()
            scheduleSnapshotSample()
        }, SNAPSHOT_SAMPLE_INTERVAL_MS)
    }

    private fun executeCommand(raw: String) {
        val player = exoPlayer ?: run {
            commandInFlight.set(false)
            return
        }
        val command = try {
            JSONObject(raw)
        } catch (error: Exception) {
            commandInFlight.set(false)
            reportEvent(JSONObject().put("kind", "bridgeError").put("message", "Invalid playback command: ${error.message}"))
            return
        }
        val commandId = command.optString("commandId")
        val requestId = command.optString("requestId")
        val ack = JSONObject().apply {
            put("v", 1)
            put("kind", "ack")
            put("commandId", commandId)
            put("requestId", requestId)
            put("serviceGeneration", serviceGeneration)
        }
        try {
            when (command.optString("op")) {
                "load" -> {
                    val uri = command.optString("contentUri")
                    val trackId = command.optString("trackId")
                    // Library tracks are real paths under All files access (file://, ADR 0014);
                    // remaining legacy tracks may still be content:// URIs.
                    require(
                        uri.startsWith("file:///") || uri.startsWith("content://") ||
                            LOCAL_CONVERTED_SCHEMES.any { uri.startsWith("$it:///") } ||
                            uri.startsWith("$REMOTE_URI_SCHEME://"),
                    ) {
                        "Android playback requires a file://, content://, " +
                            LOCAL_CONVERTED_SCHEMES.joinToString { "$it://" } + " or $REMOTE_URI_SCHEME:// URI"
                    }
                    require(trackId.isNotBlank()) { "trackId is required" }
                    val metadata = command.optJSONObject("metadata") ?: JSONObject()
                    val artworkBytes = preparedArtworkBytes.remove(commandId)
                    val mediaMetadataBuilder = MediaMetadata.Builder()
                        .setTitle(metadata.optStringOrNull("title"))
                        .setArtist(metadata.optStringOrNull("artist"))
                        .setAlbumTitle(metadata.optStringOrNull("album"))
                    if (artworkBytes != null) {
                        mediaMetadataBuilder.setArtworkData(artworkBytes, MediaMetadata.PICTURE_TYPE_FRONT_COVER)
                    } else {
                        metadata.optStringOrNull("artworkUri")?.let { mediaMetadataBuilder.setArtworkUri(Uri.parse(it)) }
                    }
                    val mediaMetadata = mediaMetadataBuilder.build()
                    // A service that started before the settings were read picks the choice up here, before any sound.
                    outputRouter?.setPreference(readOutputPreference())
                    readUsbExclusive()?.let(UsbExclusiveEngine::setEnabled)
                    // A DSD track is played natively (raw slots to the USB device, ADR 0049) or converted to PCM; the
                    // decision is made here, where the route, the permission and the device's descriptors are known.
                    val isDsd = metadata.optBoolean("dsd", false)
                    val rawPlanJson = precomputedRawPlans.remove(commandId)
                    val dsdPassthrough = readDsdPassthrough()
                    appliedDsdPassthrough = dsdPassthrough
                    appliedDsdNoNative256 = readDsdNoNative256()
                    val dsdDecision = DsdPassthrough.decide(
                        this,
                        dsdPassthrough ?: false,
                        uri,
                        isDsd,
                        outputRouter?.currentPreference(),
                        rawPlanJson,
                    )
                    val loadUri = (dsdDecision as? DsdPassthroughRules.Decision.Raw)
                        ?.let { DsdPassthroughRules.rawUriOf(uri) } ?: uri
                    val nativeDsd = loadUri != uri
                    val mediaItemBuilder = MediaItem.Builder()
                        .setMediaId(trackId)
                        .setTag(commandId)
                        .setUri(Uri.parse(loadUri))
                        .setMediaMetadata(mediaMetadata)
                    // A converted track is served as a WAV stream, so the extractor is chosen by MIME type, not by the
                    // extension. Rust says which loads are converted (`player_formats::android_converter`).
                    if (command.optBoolean("converted", false)) {
                        mediaItemBuilder.setMimeType("audio/wav")
                    }
                    val mediaItem = mediaItemBuilder.build()
                    // The same track through the PCM converter, for when the native output cannot be used.
                    dsdPcmFallbackItem = if (nativeDsd) mediaItemBuilder.setUri(Uri.parse(uri)).build() else null
                    // Both forms of a DSD track, so an output change during it can switch between them (ADR 0049).
                    playingDsd = if (isDsd) {
                        PlayingDsd(
                            commandId = commandId,
                            uri = uri,
                            bits = metadata.optInt("bitsPerSample", 0),
                            pcmItem = mediaItemBuilder.setUri(Uri.parse(uri)).build(),
                            rawItem = DsdPassthroughRules.rawUriOf(uri)?.let { mediaItemBuilder.setUri(Uri.parse(it)).build() },
                            rawPlan = rawPlanJson,
                            nativeForm = nativeDsd,
                        )
                    } else {
                        null
                    }
                    // Each track gets its own chance on the USB exclusive output, with its own bit depth (ADR 0047).
                    UsbExclusiveEngine.newTrack(
                        UsbExclusiveRules.sourceOf(
                            metadata.optInt("bitsPerSample", 0),
                            isDsd,
                            nativeDsd,
                        ),
                        (dsdDecision as? DsdPassthroughRules.Decision.Pcm)?.reason,
                    )
                    // The rate follow waits for the system mixer rate of the new track (ADR 0051); the codec status is read now.
                    bluetoothTrackLoaded()
                    // The rest of the output settings (the codec list) as Rust holds them; the above are already applied.
                    reconcileOutput("load")
                    endedEventLoadInstance = null
                    stopped = false
                    loadInstance = loadFence.begin(commandId, trackId)
                    expectedLoadCommandId = commandId
                    player.setMediaItem(mediaItem)
                    player.playWhenReady = holdBeforeStart(command.optBoolean("playWhenReady", false))
                    player.prepare()
                    val requestedPosition = command.optLong("positionMs", 0L).coerceAtLeast(0L)
                    if (requestedPosition > 0L) player.seekTo(requestedPosition)
                    pendingLoadAck = ack
                    mainHandler.removeCallbacks(loadAckTimeout)
                    mainHandler.postDelayed(loadAckTimeout, LOAD_ACK_TIMEOUT_MS)
                    if (player.playbackState == Player.STATE_READY) {
                        pendingLoadAck = null
                        loadFence.finish(expectedLoadCommandId)
                        expectedLoadCommandId = null
                        mainHandler.removeCallbacks(loadAckTimeout)
                        sendAck(ack)
                    }
                }
                "cancel_load" -> {
                    // Rust stopped waiting for a load: if its file is still being checked, it is not switched to.
                    loadGate.cancel(command.optString("targetCommandId"))
                    ack.put("snapshot", snapshot(player))
                    sendAck(ack)
                }
                "play" -> {
                    positionProbe?.event("play", "rust")
                    if (prePlayHold != null) prePlayHold?.wantsPlay = true else player.play()
                    stopped = false
                    ack.put("snapshot", snapshot(player))
                    sendAck(ack)
                }
                "pause" -> {
                    positionProbe?.event("pause", "rust")
                    prePlayHold?.wantsPlay = false
                    player.pause()
                    ack.put("snapshot", snapshot(player))
                    sendAck(ack)
                }
                "seek" -> {
                    // Rust already clamps and turns a seek to the end into the natural end (ADR 0036); keep it in range here too.
                    val duration = player.duration
                    val target = command.optLong("positionMs", 0L).coerceAtLeast(0L)
                    positionProbe?.event("seek", "rust", target)
                    player.seekTo(if (duration != C.TIME_UNSET && duration > 0L) target.coerceAtMost(duration) else target)
                    ack.put("snapshot", snapshot(player))
                    sendAck(ack)
                }
                "stop" -> {
                    player.stop()
                    player.clearMediaItems()
                    UsbExclusiveEngine.release("已停止播放")
                    playingDsd = null
                    stopped = true
                    ack.put("snapshot", snapshot(player))
                    sendAck(ack)
                }
                "queue_ended" -> {
                    // Rust found nothing to play after the track that ended: the USB exclusive output goes back to
                    // Android now (ADR 0047). A load or play since then claims it again.
                    UsbExclusiveEngine.idle("佇列已播完")
                    ack.put("snapshot", snapshot(player))
                    sendAck(ack)
                }
                "queue_order_changed" -> {
                    // Rust changed the order of the queue (ADR 0060): the Activity, when there is one, tells the WebView.
                    QueueOrderBridge.publish(
                        command.optLong("orderGeneration", 0L),
                        command.optLong("queueTotal", 0L),
                    )
                    ack.put("snapshot", snapshot(player))
                    sendAck(ack)
                }
                "set_volume" -> {
                    val volume = command.optDouble("volume", 1.0).toFloat().coerceIn(0f, 1f)
                    player.volume = volume
                    ack.put("snapshot", snapshot(player))
                    sendAck(ack)
                }
                "set_capabilities" -> {
                    queueCapabilities = QueueCapabilities(
                        canNext = command.optBoolean("canNext", false),
                        canPrevious = command.optBoolean("canPrevious", false),
                    )
                    (sessionPlayer as? QueueAwarePlayer)?.notifyCapabilitiesChanged()
                    ack.put("snapshot", snapshot(player))
                    sendAck(ack)
                }
                else -> error("Unsupported Android playback operation '${command.optString("op")}'")
            }
        } catch (error: Exception) {
            ack.put("error", error.message ?: "Android playback command failed")
            ack.put("snapshot", snapshot(player))
            sendAck(ack)
        }
    }

    /** The PCM-converter form of the DSD track loaded natively, while that is the one playing (ADR 0049). */
    private var dsdPcmFallbackItem: MediaItem? = null

    /**
     * The native DSD output failed (no USB output could be made for the raw slots: the device went away, the mode was
     * switched, the rate was refused): the same track goes on through the DSD-to-PCM converter from where it was. True
     * when it did, so the error is not reported.
     */
    private fun retryDsdThroughPcm(player: ExoPlayer): Boolean {
        val item = dsdPcmFallbackItem ?: return false
        if (!UsbExclusiveEngine.source.nativeDsd) return false
        val reason = UsbExclusiveEngine.trackFallback?.reason ?: "USB 獨佔輸出無法使用"
        dsdPcmFallbackItem = null
        UsbExclusiveEngine.dsdPassthroughFailed(reason)
        playingDsd = playingDsd?.copy(nativeForm = false)
        android.util.Log.w("MoeMediaIndex", "DSD passthrough: reloading the track through the PCM converter: $reason")
        player.setMediaItem(item, player.currentPosition.coerceAtLeast(0L))
        player.prepare()
        return true
    }

    /** The DSD track that is loaded, in both forms (PCM converter and raw slots), with its file plan once read. */
    private data class PlayingDsd(
        val commandId: String,
        val uri: String,
        val bits: Int,
        val pcmItem: MediaItem,
        val rawItem: MediaItem?,
        val rawPlan: String?,
        /** The form the player was last given (main thread); the engine's source follows on the playback thread. */
        val nativeForm: Boolean,
    )

    private var playingDsd: PlayingDsd? = null

    /**
     * The output or the passthrough setting changed under the track that plays (ADR 0049): a DSD track is decided
     * again as at its load. When the way it plays changes (the USB exclusive output became usable, or went away while
     * it played natively, or the user flipped `dsd.nativePassthrough`) it is reloaded in the other form at its
     * position, play or pause kept; otherwise only the card's reason is updated. The file plan (a round trip for a
     * remote file) is read on the preflight thread when the load did not read it; a plan that cannot be read (the
     * server is unreachable) keeps the track as it plays.
     */
    private fun reconsiderDsd() {
        val reading = readDsdPassthrough()
        appliedDsdPassthrough = reading
        appliedDsdNoNative256 = readDsdNoNative256()
        val dsd = playingDsd ?: return
        val featureOn = reading ?: false
        val needsPlan = dsd.rawPlan == null && DsdPassthroughRules.wantsFilePlan(
            featureOn, true, Uri.parse(dsd.uri).scheme, UsbExclusiveEngine.enabled,
        )
        if (!needsPlan) {
            applyDsdDecision(dsd, featureOn)
            return
        }
        try {
            preflightExecutor.execute {
                val plan = try {
                    DsdPassthrough.readFilePlan(Uri.parse(dsd.uri))
                } catch (_: Throwable) {
                    null
                }
                mainHandler.post {
                    val now = playingDsd
                    if (serviceDestroyed || now == null || now.commandId != dsd.commandId) return@post
                    val withPlan = now.copy(rawPlan = plan)
                    playingDsd = withPlan
                    applyDsdDecision(withPlan, readDsdPassthrough() ?: false)
                }
            }
        } catch (_: java.util.concurrent.RejectedExecutionException) {
            applyDsdDecision(dsd, featureOn)
        }
    }

    private fun applyDsdDecision(dsd: PlayingDsd, featureOn: Boolean) {
        val player = exoPlayer ?: return
        // A load on its way decides for itself; a track that is over or stopped has nothing to switch.
        if (pendingLoadAck != null || stopped) return
        if (player.playbackState == Player.STATE_ENDED || player.playbackState == Player.STATE_IDLE) return
        val decision = DsdPassthrough.decide(
            this, featureOn, dsd.uri, true, outputRouter?.currentPreference(), dsd.rawPlan,
        )
        val nativeNow = dsd.nativeForm
        val position = player.currentPosition.coerceAtLeast(0L)
        when (val action = DsdPassthroughRules.reconsider(nativeNow, decision)) {
            DsdPassthroughRules.Reconsider.ToRaw -> {
                val raw = dsd.rawItem ?: return
                android.util.Log.i("MoeMediaIndex", "DSD passthrough: possible now, reloading the track natively at $position ms")
                // A raw load that fails (the server, the device) goes on through the converter (onPlayerError).
                dsdPcmFallbackItem = dsd.pcmItem
                switchDsdForm(player, raw, position, UsbExclusiveRules.sourceOf(dsd.bits, true, true), null)
            }
            is DsdPassthroughRules.Reconsider.ToPcm -> {
                android.util.Log.i(
                    "MoeMediaIndex",
                    "DSD passthrough: ${action.reason?.let { "no longer possible ($it)" } ?: "turned off"}, " +
                        "reloading through the PCM converter at $position ms",
                )
                dsdPcmFallbackItem = null
                switchDsdForm(player, dsd.pcmItem, position, UsbExclusiveRules.sourceOf(dsd.bits, true, false), action.reason)
            }
            is DsdPassthroughRules.Reconsider.Keep -> UsbExclusiveEngine.dsdReason = action.reason
        }
        reportSnapshot()
    }

    /**
     * Main thread. Reload the playing DSD track in its other form at [position], play or pause as it is. The output
     * provider decides by [UsbExclusiveEngine.source] whether a carrier output must be the USB one (raw slots never go to
     * an AudioTrack, [DsdPassthroughRules.mustFail]); so the new [source] is set on the playback thread by a player
     * message sent after [ExoPlayer.setMediaItem]: it runs after the playback thread replaced the item (the renderers of
     * the old form are disabled first), never while the old form may still open an output (a stalled or retired output
     * re-created with the new source could hand the raw slots to an AudioTrack).
     */
    private fun switchDsdForm(
        player: ExoPlayer,
        item: MediaItem,
        position: Long,
        source: UsbExclusiveRules.Source,
        pcmReason: String?,
    ) {
        playingDsd = playingDsd?.copy(nativeForm = source.nativeDsd)
        player.setMediaItem(item, position)
        player.createMessage { _, _ -> UsbExclusiveEngine.newTrack(source, pcmReason) }.send()
        player.prepare()
    }

    private val preparedArtworkBytes = HashMap<String, ByteArray>()

    /**
     * The file plan of a DSD load (`nativeRawPlan`, ADR 0049), by command id: read on the preflight thread, where a
     * remote header may take a round trip, and used by the decision on the main thread.
     */
    private val precomputedRawPlans = HashMap<String, String>()

    private fun dispatchCommand(raw: String) {
        val command = try {
            JSONObject(raw)
        } catch (_: Exception) {
            executeCommand(raw)
            return
        }
        if (command.optString("op") != "load") {
            executeCommand(raw)
            return
        }
        val commandId = command.optString("commandId")
        val requestId = command.optString("requestId")
        val contentUri = command.optString("contentUri")
        val metadata = command.optJSONObject("metadata") ?: JSONObject()
        if (commandId.isBlank() || contentUri.isBlank()) {
            executeCommand(raw)
            return
        }
        loadGate.begin(commandId)
        // A DSD load that may play natively has its file header read on the preflight thread (the setting and the
        // exclusive switch are read the way the load will read them).
        val planUri = Uri.parse(contentUri)
        val wantsPlan = DsdPassthroughRules.wantsFilePlan(
            readDsdPassthrough() ?: false,
            metadata.optBoolean("dsd", false),
            planUri.scheme,
            readUsbExclusive() ?: UsbExclusiveEngine.enabled,
        )
        preflightLoad(commandId, requestId, contentUri, wantsPlan) { rawPlan ->
            precomputedRawPlans.clear()
            if (rawPlan != null) precomputedRawPlans[commandId] = rawPlan
            continueLoad(raw, commandId, requestId, contentUri, command, metadata)
        }
    }

    /**
     * Check that [contentUri] opens (and its container is recognised) before anything of the player is touched; then
     * [onPassed] goes on to switch tracks. A refused load is answered with an error that says the track that plays was
     * left alone ([rejectLoad]); a load that a newer one replaced, or Rust gave up on, is dropped without an answer.
     */
    private fun preflightLoad(
        commandId: String,
        requestId: String,
        contentUri: String,
        wantsPlan: Boolean,
        onPassed: (rawPlan: String?) -> Unit,
    ) {
        val preflight = mediaPreflight
        if (preflight == null) {
            onPassed(null)
            return
        }
        preflightCommandId = commandId
        preflightRequestId = requestId
        preflightRemote = contentUri.startsWith("$REMOTE_URI_SCHEME:")
        mainHandler.removeCallbacks(preflightTimeout)
        mainHandler.postDelayed(preflightTimeout, PREFLIGHT_TIMEOUT_MS)
        try {
            preflightExecutor.execute {
                val result = try {
                    preflight.check(Uri.parse(contentUri))
                } catch (error: Throwable) {
                    PreflightResult.Failed(error.message ?: "Cannot open the file", serverUnreachable = false)
                }
                // The file is known to open: its header decides whether it can be carried natively. A failure here is
                // not a failed load; the track then plays through the PCM converter, as the decision's reason says.
                val rawPlan = if (wantsPlan && result is PreflightResult.Passed) {
                    try {
                        DsdPassthrough.readFilePlan(Uri.parse(contentUri))
                    } catch (error: Throwable) {
                        android.util.Log.w("MoeMediaIndex", "DSD passthrough: reading the file header failed: $error")
                        null
                    }
                } else {
                    null
                }
                mainHandler.post {
                    if (serviceDestroyed) return@post
                    if (preflightCommandId == commandId) {
                        preflightCommandId = null
                        mainHandler.removeCallbacks(preflightTimeout)
                    }
                    val wanted = loadGate.mayCommit(commandId)
                    loadGate.finish(commandId)
                    if (!wanted) return@post
                    when (result) {
                        is PreflightResult.Passed -> onPassed(rawPlan)
                        is PreflightResult.Failed -> rejectLoad(
                            commandId,
                            requestId,
                            if (result.serverUnreachable) REMOTE_LINK_LOST_MESSAGE else result.message,
                        )
                    }
                }
            }
        } catch (_: java.util.concurrent.RejectedExecutionException) {
            preflightCommandId = null
            mainHandler.removeCallbacks(preflightTimeout)
            rejectLoad(commandId, requestId, "Android file check is busy")
        }
    }

    /** Answer a load that was refused before the player was touched: `retained` says the track that plays is untouched. */
    private fun rejectLoad(commandId: String, requestId: String, message: String) {
        reportEvent(JSONObject().apply {
            put("v", 1)
            put("kind", "ack")
            put("commandId", commandId)
            put("requestId", requestId)
            put("serviceGeneration", serviceGeneration)
            put("error", message)
            put("retained", true)
            put("snapshot", snapshot(exoPlayer))
        })
        commandInFlight.set(false)
    }

    private fun continueLoad(
        raw: String,
        commandId: String,
        requestId: String,
        contentUri: String,
        command: JSONObject,
        metadata: JSONObject,
    ) {
        if (contentUri.startsWith("$REMOTE_URI_SCHEME:")) {
            // A track on a server starts at once; its cover is fetched afterwards (a round trip or several) and put on the
            // item when it arrives, so a slow server never delays the load.
            executeCommand(raw)
            fetchRemoteArtwork(contentUri, command.optString("trackId"))
            return
        }
        // A load whose artwork is still being prepared is replaced by this one.
        artworkPreparationFuture?.cancel(true)
        artworkPreparationCommandId = commandId
        artworkPreparationRequestId = requestId
        mainHandler.removeCallbacks(artworkPreparationTimeout)
        mainHandler.postDelayed(artworkPreparationTimeout, ARTWORK_PREPARATION_TIMEOUT_MS)
        try {
            artworkPreparationFuture = artworkExecutor.submit {
                val coverFromRust = metadata.optStringOrNull("artworkDataBase64")?.let {
                    try { android.util.Base64.decode(it, android.util.Base64.DEFAULT) } catch (_: IllegalArgumentException) { null }
                }
                val bytes = loadArtwork(contentUri, metadata.optStringOrNull("artworkUri"), coverFromRust)
                mainHandler.post {
                    if (serviceDestroyed || artworkPreparationCommandId != commandId) return@post
                    mainHandler.removeCallbacks(artworkPreparationTimeout)
                    artworkPreparationCommandId = null
                    artworkPreparationFuture = null
                    if (bytes != null) preparedArtworkBytes[commandId] = bytes
                    executeCommand(raw)
                }
            }
        } catch (_: java.util.concurrent.RejectedExecutionException) {
            mainHandler.removeCallbacks(artworkPreparationTimeout)
            artworkPreparationCommandId = null
            reportEvent(JSONObject().apply {
                put("kind", "ack")
                put("commandId", commandId)
                put("requestId", requestId)
                put("error", "Android artwork worker is busy")
                put("snapshot", snapshot(exoPlayer))
            })
            commandInFlight.set(false)
        }
    }

    /** Put the cover of the remote track [trackId] on the playing item once Rust has read it (see [dispatchCommand]). */
    private fun fetchRemoteArtwork(contentUri: String, trackId: String) {
        try {
            remoteCoverExecutor.submit {
                val bytes = try {
                    DsdBridge.nativeRemoteCover(contentUri)?.takeIf { it.size <= MAX_NOTIFICATION_SOURCE_BYTES }
                        ?.let { createNotificationArtwork(it) }
                } catch (_: Throwable) {
                    null
                }
                if (bytes == null) return@submit
                mainHandler.post {
                    if (serviceDestroyed) return@post
                    val player = exoPlayer ?: return@post
                    val item = player.currentMediaItem ?: return@post
                    if (item.mediaId != trackId) return@post
                    val updated = item.buildUpon()
                        .setMediaMetadata(
                            item.mediaMetadata.buildUpon()
                                .setArtworkData(bytes, MediaMetadata.PICTURE_TYPE_FRONT_COVER)
                                .build(),
                        )
                        .build()
                    player.replaceMediaItem(player.currentMediaItemIndex, updated)
                }
            }
        } catch (_: java.util.concurrent.RejectedExecutionException) {
            // The next track's cover will be tried again; this one stays without a picture.
        }
    }

    private fun sendAck(ack: JSONObject) {
        mainHandler.removeCallbacks(loadAckTimeout)
        ack.put("snapshot", snapshot(exoPlayer))
        reportEvent(ack)
        commandInFlight.set(false)
    }

    private fun reportServiceReady() {
        reportEvent(JSONObject().apply {
            put("v", 1)
            put("kind", "service_ready")
            put("serviceGeneration", serviceGeneration)
            put("snapshot", snapshot(exoPlayer))
        })
    }

    /**
     * The cover for the notification: [coverFromRust] (read by the one embedded-cover reader, every container, local or
     * remote), else the picture the platform retriever finds in the file, else the image at [artworkUri].
     */
    private fun loadArtwork(loadUri: String, artworkUri: String?, coverFromRust: ByteArray? = null): ByteArray? {
        // A DSD, WavPack or FLAC track is loaded as moedsd://, moewv:// or moeflac://; the file (and embedded picture)
        // is the same path as file://.
        // The cover Rust read with the one embedded-cover reader (every container, local or remote) comes first; the
        // platform retriever is only the fallback for a file that reader could not give a picture.
        if (coverFromRust != null && coverFromRust.size <= MAX_NOTIFICATION_SOURCE_BYTES) {
            createNotificationArtwork(coverFromRust)?.let { return it }
        }
        val contentUri = fileUriOfConverted(loadUri)
        val embedded = try {
            val retriever = android.media.MediaMetadataRetriever()
            try {
                retriever.setDataSource(this, Uri.parse(contentUri))
                retriever.embeddedPicture
            } finally {
                retriever.release()
            }
        } catch (_: Exception) {
            null
        }
        if (embedded != null && embedded.size <= MAX_NOTIFICATION_SOURCE_BYTES) {
            createNotificationArtwork(embedded)?.let { return it }
        }
        if (artworkUri.isNullOrBlank()) return null
        return try {
            contentResolver.openInputStream(Uri.parse(artworkUri))?.use { input ->
                val output = ByteArrayOutputStream()
                val buffer = ByteArray(ARTWORK_COPY_BUFFER_SIZE)
                var total = 0
                while (true) {
                    val count = input.read(buffer)
                    if (count < 0) break
                    total += count
                    if (total > MAX_NOTIFICATION_SOURCE_BYTES) return null
                    output.write(buffer, 0, count)
                }
                createNotificationArtwork(output.toByteArray())
            }
        } catch (_: Exception) {
            null
        }
    }

    private fun createNotificationArtwork(original: ByteArray): ByteArray? {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(original, 0, original.size, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0 ||
            bounds.outWidth.toLong() * bounds.outHeight.toLong() > MAX_ARTWORK_PIXELS
        ) return null
        var sampleSize = 1
        while (maxOf(bounds.outWidth / sampleSize, bounds.outHeight / sampleSize) > MAX_NOTIFICATION_ARTWORK_SIDE) {
            sampleSize *= 2
        }
        while (sampleSize <= 256) {
            val options = BitmapFactory.Options().apply {
                inSampleSize = sampleSize
                inPreferredConfig = Bitmap.Config.ARGB_8888
            }
            val bitmap = BitmapFactory.decodeStream(ByteArrayInputStream(original), null, options) ?: return null
            val output = ByteArrayOutputStream()
            val format = if (bitmap.hasAlpha()) Bitmap.CompressFormat.PNG else Bitmap.CompressFormat.JPEG
            bitmap.compress(format, NOTIFICATION_JPEG_QUALITY, output)
            bitmap.recycle()
            val bytes = output.toByteArray()
            if (bytes.size <= MAX_NOTIFICATION_ARTWORK_BYTES) return bytes
            sampleSize *= 2
        }
        return null
    }

    private fun reportEndedOnce() {
        val trackId = exoPlayer?.currentMediaItem?.mediaId ?: return
        if (loadInstance == 0L || loadInstance == endedEventLoadInstance) return
        endedEventLoadInstance = loadInstance
        reportEvent(JSONObject().apply {
            put("v", 1)
            put("kind", "ended")
            put("eventId", nextEventId())
            put("trackId", trackId)
            put("mediaKey", exoPlayer?.currentMediaItem?.localConfiguration?.tag?.toString())
            put("loadInstance", loadInstance)
        })
    }

    private fun reportSnapshot() {
        val player = exoPlayer ?: return
        val now = android.os.SystemClock.elapsedRealtime()
        if (now - lastSnapshotSentAt < SNAPSHOT_MIN_INTERVAL_MS && player.playWhenReady) return
        lastSnapshotSentAt = now
        reportEvent(JSONObject().apply {
            put("v", 1)
            put("kind", "snapshot")
            put("eventId", nextEventId())
            put("snapshot", snapshot(player))
        })
    }

    private fun snapshot(player: Player?): JSONObject {
        val current = player ?: return snapshotEmpty()
        val state = playbackStateName(
            hasError = current.playerError != null,
            ended = current.playbackState == Player.STATE_ENDED,
            isPlaying = current.isPlaying,
            playWhenReady = current.playWhenReady || heldWantsPlay(),
            buffering = current.playbackState == Player.STATE_BUFFERING || heldWantsPlay(),
            stopped = stopped,
            ready = current.playbackState == Player.STATE_READY,
            hasItem = current.currentMediaItem != null,
        )
        // The time goes with the position where it was measured (the sink's record, or the reading of
        // `currentPosition`), not when the event is sent; none while the output is started but not sounding yet, so
        // Rust does not carry the start position forward.
        val position = reportedPosition(current)
        val positionMs = position.positionMs
        val positionAtNanos = position.atNanos
        return PlaybackEventEnvelope.snapshot(
            serviceGeneration = serviceGeneration,
            loadInstance = loadInstance,
            trackId = current.currentMediaItem?.mediaId,
            mediaKey = current.currentMediaItem?.localConfiguration?.tag?.toString(),
            state = state,
            positionMs = positionMs,
            durationMs = current.duration.takeIf { it >= 0L },
            volume = current.volume.toDouble(),
            error = current.playerError?.let { remoteLinkLostMessage(it) ?: it.message },
            positionAtNanos = positionAtNanos,
            speed = current.playbackParameters.speed.toDouble(),
            // How often the sink measures plus how often this service reports it: Rust advances it by at most two.
            positionIntervalMs = PlaybackClockRules.readingIntervalMs(position.measureIntervalMs, SNAPSHOT_SAMPLE_INTERVAL_MS),
        )
    }

    private fun snapshotEmpty(): JSONObject = PlaybackEventEnvelope.snapshot(
        serviceGeneration = serviceGeneration,
        loadInstance = loadInstance,
        trackId = null,
        mediaKey = null,
        state = "empty",
        positionMs = 0L,
        durationMs = null,
        volume = 1.0,
        error = null,
    )

    private fun reportEvent(event: JSONObject) {
        val suppliedEventId = event.optString("eventId").takeIf { event.has("eventId") && it.isNotBlank() }
        PlaybackEventEnvelope.sequence(event, serviceGeneration, suppliedEventId ?: nextEventId())
        try {
            nativeOnPlaybackEvent(event.toString())
        } catch (_: UnsatisfiedLinkError) {
            // A missing Rust bridge is surfaced by command timeout on the Rust side.
        } catch (_: RuntimeException) {
            // Keep the playback service alive if the bridge is being torn down.
        }
    }

    private fun nextEventId(): String = EVENT_IDS.incrementAndGet().toString()

    private inner class QueueAwarePlayer(delegate: Player) : ForwardingPlayer(delegate) {
        private val listeners = LinkedHashSet<Player.Listener>()

        override fun addListener(listener: Player.Listener) {
            listeners.add(listener)
            super.addListener(listener)
        }

        override fun removeListener(listener: Player.Listener) {
            listeners.remove(listener)
            super.removeListener(listener)
        }

        fun notifyCapabilitiesChanged() {
            val availableCommands = getAvailableCommands()
            listeners.toList().forEach { it.onAvailableCommandsChanged(availableCommands) }
        }

        override fun getAvailableCommands(): Player.Commands {
            val commands = Player.Commands.Builder().addAll(super.getAvailableCommands())
                .remove(Player.COMMAND_CHANGE_MEDIA_ITEMS)
                .remove(Player.COMMAND_SET_MEDIA_ITEM)
                .remove(Player.COMMAND_SET_REPEAT_MODE)
                .remove(Player.COMMAND_SET_SHUFFLE_MODE)
                .remove(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM)
                .remove(Player.COMMAND_SEEK_TO_NEXT)
                .remove(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM)
                .remove(Player.COMMAND_SEEK_TO_PREVIOUS)
            if (queueCapabilities.allowsNext()) commands.add(Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM)
            if (queueCapabilities.allowsNext()) commands.add(Player.COMMAND_SEEK_TO_NEXT)
            if (queueCapabilities.allowsPrevious()) commands.add(Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM)
            if (queueCapabilities.allowsPrevious()) commands.add(Player.COMMAND_SEEK_TO_PREVIOUS)
            return commands.build()
        }

        override fun isCommandAvailable(command: Int): Boolean = when (command) {
            Player.COMMAND_SEEK_TO_NEXT -> queueCapabilities.allowsNext()
            Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM -> queueCapabilities.allowsNext()
            Player.COMMAND_SEEK_TO_PREVIOUS -> queueCapabilities.allowsPrevious()
            Player.COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM -> queueCapabilities.allowsPrevious()
            else -> super.isCommandAvailable(command)
        }

        override fun seekToNextMediaItem() {
            if (queueCapabilities.allowsNext()) reportTransport("next")
        }

        override fun seekToPreviousMediaItem() {
            if (queueCapabilities.allowsPrevious()) reportTransport("previous")
        }

        override fun seekToNext() {
            if (queueCapabilities.allowsNext()) reportTransport("next")
        }

        override fun seekToPrevious() {
            if (queueCapabilities.allowsPrevious()) reportTransport("previous")
        }

        override fun play() {
            positionProbe?.event("play", "session")
            val hold = prePlayHold
            if (hold != null) hold.wantsPlay = true else super.play()
            stopped = false
            reportTransport("play")
        }

        override fun pause() {
            positionProbe?.event("pause", "session")
            prePlayHold?.wantsPlay = false
            super.pause()
            reportTransport("pause")
        }

        override fun stop() {
            super.stop()
            stopped = true
            reportTransport("stop")
        }

        override fun seekTo(positionMs: Long) {
            positionProbe?.event("seek", "session", positionMs)
            super.seekTo(positionMs)
            reportTransport("seek", positionMs)
        }
    }

    private fun reportTransport(action: String, positionMs: Long? = null) {
        reportEvent(JSONObject().apply {
            put("v", 1)
            put("kind", "transport")
            put("eventId", nextEventId())
            put("action", action)
            if (positionMs != null) {
                put("positionMs", positionMs.coerceAtLeast(0L))
                // The seek target is the player's position from this moment on.
                put("positionAtNanos", System.nanoTime())
                put("positionIntervalMs", PlaybackClockRules.readingIntervalMs(0L, SNAPSHOT_SAMPLE_INTERVAL_MS))
            }
            put("trackId", exoPlayer?.currentMediaItem?.mediaId ?: JSONObject.NULL)
            put("mediaKey", exoPlayer?.currentMediaItem?.localConfiguration?.tag?.toString() ?: JSONObject.NULL)
            put("loadInstance", loadInstance)
        })
    }

    /** The output device choice the Rust side keeps (ADR 0044). */
    private fun readOutputPreference(): PreferenceReading = try {
        AudioOutputRules.parsePreference(nativeOutputDevicePreference())
    } catch (_: UnsatisfiedLinkError) {
        PreferenceReading.Unknown
    } catch (_: RuntimeException) {
        PreferenceReading.Unknown
    }

    /**
     * Main thread. The USB exclusive switch or the chosen output device changes to [after] ([apply] stores it); the
     * change reaches the track that is playing at once (ADR 0047): the output Media3 plays through is retired, so
     * Media3 re-creates it through the provider (position and play/pause state kept), and a device the app holds that
     * is no longer wanted is handed back first.
     */
    private fun changeOutput(after: UsbExclusiveRules.Wish, what: String, apply: () -> Unit) {
        val before = UsbExclusiveRules.Wish(UsbExclusiveEngine.enabled, outputRouter?.currentPreference())
        // The choice is made again for this track: an earlier fallback reason no longer holds (`settingChanged`).
        if (before != after) UsbExclusiveEngine.clearFallback(OutputRetryRules.Trigger.SETTING_CHANGED)
        // Stored first, so the output Media3 opens next is already chosen by the new state.
        apply()
        if (before != after) applyRoute(after, "$what changed (${describeWish(before)} → ${describeWish(after)})")
    }

    /** The attached USB audio devices as last seen, to tell an attach or an unplug from other device changes. */
    private var lastUsbDevices: List<UsbExclusiveRules.UsbDeviceFacts> = emptyList()

    private fun readUsbDevices(): List<UsbExclusiveRules.UsbDeviceFacts> =
        UsbExclusiveEngine.usbDevices(
            getSystemService(android.content.Context.USB_SERVICE) as? android.hardware.usb.UsbManager,
        )

    /**
     * Main thread. The attached devices changed (the router's callback, or the app took or gave back its device): in
     * the exclusive mode a USB audio device that was attached or unplugged changes where the playing track goes at
     * once (attached → exclusive on it now; unplugged → shared on the system default).
     */
    /** The playing track's port id and flinger mixer rate, kept so that switching the follow on applies at once (ADR 0051). */
    private var lastSystemRate: Pair<Int, Int>? = null
    /** Counts the track loads: the rate follow switches at most twice per load (ADR 0051). */
    private var bluetoothLoadId = 0L

    /** A track is loaded (main thread): the LDAC mode and the codec state are read; the rate follow waits for the flinger value. */
    private fun bluetoothTrackLoaded() {
        lastSystemRate = null
        bluetoothLoadId++
        val follow = bluetoothRate ?: return
        follow.setEnabled(readBluetoothRateFollow())
        follow.onTrackLoaded(outputRouter?.a2dpTargetAddress())
    }

    /**
     * A load whose start waits for the predicted codec switch (ADR 0051, main thread only). [wantsPlay] is what the
     * player would do without the hold (a play or pause meanwhile changes it).
     */
    private class PrePlayHold(val loadId: Long, var wantsPlay: Boolean) {
        var trackSeen = false
    }

    private var prePlayHold: PrePlayHold? = null
    private val prePlayTimeout = Runnable { endPrePlayHold("timed out") }

    private fun heldWantsPlay(): Boolean = prePlayHold?.wantsPlay == true

    /** Whether the A2DP output is the one a track would use, for the follow (USB exclusive and native DSD left out). */
    private fun bluetoothFollowRoute(): Triple<String, Boolean, Boolean>? {
        val router = outputRouter ?: return null
        val address = router.a2dpTargetAddress() ?: return null
        val usbExclusive = UsbExclusiveRules.route(
            UsbExclusiveRules.Wish(UsbExclusiveEngine.enabled, router.currentPreference()),
            readUsbDevices(),
        ) is UsbExclusiveRules.Route.Exclusive
        return Triple(address, usbExclusive, UsbExclusiveEngine.source.nativeDsd)
    }

    /**
     * Playback thread (the output stage's configure, ADR 0065): the rate the output plays a track of [format] at, by the
     * shared rate order. The USB exclusive output: the first rate its descriptors take. A Bluetooth route with the rate
     * follow on and its output list known: the first listed rate (a listed rate plays as it is). Anything else: null,
     * the track plays at its own rate as before (without root or Shizuku Android tells no app which rates its mixer
     * outputs run at, ADR 0048).
     */
    private fun outputConversionRate(format: androidx.media3.common.Format): Int? {
        val rate = format.sampleRate
        usbOutputProvider?.exclusiveRate(format.pcmEncoding, rate, format.channelCount)?.let { return it }
        val rates = bluetoothRate?.conversionRates() ?: return null
        val route = bluetoothFollowRoute() ?: return null
        if (route.second || route.third) return null
        return OutputRateRules.chooseRateFrom(rate, rates).also { chosen ->
            if (chosen != null && chosen != rate) Log.i(BT_TAG, "bluetooth rate: $rate Hz is not listed (${rates.sorted()}), converted to $chosen Hz")
        }
    }

    /**
     * At a load (after [bluetoothTrackLoaded]): when the follow can predict the system mixer rate, the start is held
     * (returned false) until the track's AudioTrack exists and the codec has been switched to the prediction (ADR 0051).
     * Also covers an auto-advance: the next track comes as a new load.
     */
    private fun holdBeforeStart(playWhenReady: Boolean): Boolean {
        endPrePlayHold(null)
        val follow = bluetoothRate ?: return playWhenReady
        if (!playWhenReady || !follow.active || !follow.outputsKnown()) return playWhenReady
        val route = bluetoothFollowRoute() ?: return playWhenReady
        if (route.second || route.third) return playWhenReady
        prePlayHold = PrePlayHold(bluetoothLoadId, wantsPlay = true)
        mainHandler.postDelayed(prePlayTimeout, BluetoothPrePlayConfig.HOLD_TRACK_WAIT_MS)
        Log.i(BT_TAG, "bluetooth rate: start held for the prediction (load $bluetoothLoadId)")
        return false
    }

    /** The current load's AudioTrack exists (main thread): predict, switch on the follow's thread, then start. */
    private fun onHeldTrackInitialized(trackHz: Int) {
        val hold = prePlayHold ?: return
        if (hold.trackSeen || hold.loadId != bluetoothLoadId) return
        hold.trackSeen = true
        val follow = bluetoothRate
        val predicted = follow?.predict(trackHz)
        val route = bluetoothFollowRoute()
        if (follow == null || predicted == null || route == null) {
            endPrePlayHold("no prediction for $trackHz Hz")
            return
        }
        Log.i(BT_TAG, "bluetooth rate: track $trackHz Hz, predicted mixer rate $predicted Hz")
        mainHandler.removeCallbacks(prePlayTimeout)
        mainHandler.postDelayed(prePlayTimeout, BluetoothPrePlayConfig.HOLD_MAX_MS)
        val loadId = hold.loadId
        follow.prePlay(BluetoothRateRequest(route.first, route.second, route.third, predicted, null, loadId)) {
            mainHandler.post { if (prePlayHold?.loadId == loadId) endPrePlayHold("switch done") }
        }
    }

    /** Ends the hold (main thread): the player starts when it still should; null [why]: a new load replaces it silently. */
    private fun endPrePlayHold(why: String?) {
        val hold = prePlayHold ?: return
        prePlayHold = null
        mainHandler.removeCallbacks(prePlayTimeout)
        if (why == null) return
        Log.i(BT_TAG, "bluetooth rate: start released ($why), play=${hold.wantsPlay}")
        if (hold.wantsPlay) exoPlayer?.playWhenReady = true
    }

    /**
     * Main thread: true swallows a pause key from the Bluetooth stack inside the window after our codec switch (the
     * headset answers the AVDTP SUSPEND with an AVRCP PAUSE, ADR 0051); every other key goes on as before.
     */
    private fun ignoreBluetoothPauseKey(controllerInfo: MediaSession.ControllerInfo, intent: Intent): Boolean {
        @Suppress("DEPRECATION")
        val event = intent.getParcelableExtra<KeyEvent>(Intent.EXTRA_KEY_EVENT) ?: return false
        val guard = BluetoothPauseGuard.shared
        val now = SystemClock.elapsedRealtime()
        if (!guard.open(now)) return false
        val key = BluetoothPauseGuard.keyOf(event.keyCode)
        val fromBluetooth = BluetoothPauseGuard.fromBluetooth(controllerInfo.packageName, controllerInfo.uid)
        val current = exoPlayer
        val playing = current?.isPlaying == true || current?.playWhenReady == true || heldWantsPlay()
        val ignore = guard.shouldIgnore(now, key, fromBluetooth, playing)
        Log.i(
            BT_TAG,
            "bluetooth rate: media key ${KeyEvent.keyCodeToString(event.keyCode)} action ${event.action} from " +
                "${controllerInfo.packageName} (uid ${controllerInfo.uid}) within the switch window: " +
                if (ignore) "ignored" else "passed",
        )
        return ignore
    }

    /** `dumpsys media.audio_flinger` gave the mixer thread rate of the playing track (main thread). */
    private fun onFlingerMixerRate(portId: Int, hz: Int) {
        lastSystemRate = portId to hz
        requestBluetoothRate(portId, hz)
    }

    /**
     * Ask the Bluetooth sample-rate follow to move the A2DP codec to the system mixer rate (ADR 0051). Only memory is
     * read here; the privileged call runs on the follow's own thread and never holds up playback.
     */
    private fun requestBluetoothRate(portId: Int, hz: Int) {
        val follow = bluetoothRate ?: return
        follow.setEnabled(readBluetoothRateFollow())
        val router = outputRouter ?: return
        val address = router.a2dpTargetAddress()
        val usbExclusive = address != null && UsbExclusiveRules.route(
            UsbExclusiveRules.Wish(UsbExclusiveEngine.enabled, router.currentPreference()),
            readUsbDevices(),
        ) is UsbExclusiveRules.Route.Exclusive
        follow.onSystemRate(
            BluetoothRateRequest(address, usbExclusive, UsbExclusiveEngine.source.nativeDsd, hz.takeIf { it > 0 }, portId, bluetoothLoadId),
        )
    }

    private fun onDevicesChanged() {
        outputRouter?.let {
            val attached = it.attachedA2dpAddresses()
            bluetoothRate?.devicesChanged(attached)
            bluetoothCodec?.devicesChanged(attached)
        }
        val before = lastUsbDevices
        val after = readUsbDevices()
        lastUsbDevices = after
        val wish = UsbExclusiveRules.Wish(UsbExclusiveEngine.enabled, outputRouter?.currentPreference())
        if (!UsbExclusiveRules.usbDevicesChanged(wish, before, after)) {
            // The same target: the `devicesChanged` trigger of the shared retry rule (a transient fallback may retry).
            usbRetryTrigger(OutputRetryRules.Trigger.DEVICES_CHANGED)
            autoAskUsbPermission("attach")
            return
        }
        // Another device: the track gets a new chance on it.
        UsbExclusiveEngine.clearFallback(null)
        applyRoute(wish, "USB audio devices changed (${before.map { it.key }} → ${after.map { it.key }})")
        autoAskUsbPermission("attach")
    }

    /**
     * Main thread. In the exclusive mode, the USB audio device the choice plays on is attached and not permitted: Android's
     * permission dialog is requested at once (ADR 0047, [UsbPermissionAsk]); a device the user refused is not asked again
     * until it is attached again, and nothing is asked while the app is in the background.
     */
    private fun autoAskUsbPermission(trigger: String) {
        UsbPermissionAsk.check(this, UsbExclusiveRules.Wish(UsbExclusiveEngine.enabled, outputRouter?.currentPreference()), trigger)
    }

    /** Re-create the output and hand the held device back as the routing table says for [wish] now (ADR 0047). */
    private fun applyRoute(wish: UsbExclusiveRules.Wish, what: String) {
        val provider = usbOutputProvider
        val devices = readUsbDevices()
        lastUsbDevices = devices
        val route = UsbExclusiveRules.route(wish, devices)
        val target = (route as? UsbExclusiveRules.Route.Exclusive)?.device?.key
        val change = UsbExclusiveRules.outputChange(
            liveOn = provider?.liveOn,
            claimed = UsbExclusiveEngine.claimed,
            target = target,
            hasOutput = provider?.hasLiveOutput == true,
        )
        if (change.newOutput) provider?.retireCurrent()
        if (change.handBack) UsbExclusiveEngine.release("已變更播放裝置或輸出模式")
        android.util.Log.i(
            "MoeMediaIndex",
            "USB exclusive: $what; route ${describeRoute(route)}; " +
                (if (change.newOutput) "re-creating the output now" else "the output stays") +
                (if (change.handBack) ", device handed back" else ""),
        )
        reconsiderDsd()
    }

    private fun currentWish() = UsbExclusiveRules.Wish(UsbExclusiveEngine.enabled, outputRouter?.currentPreference())

    /**
     * Main thread. A trigger of the shared retry rule (`OutputRetryRules`) for the track's USB fallback. A permanent
     * fallback is only fed to the rule (which stops it on device events); a user trigger is due at once, an automatic
     * one after the rule's settle wait ([pollUsbRetry]).
     */
    private fun usbRetryTrigger(trigger: OutputRetryRules.Trigger) {
        if (UsbExclusiveEngine.trackFallback == null) return
        val present = UsbExclusiveRules.target(currentWish(), readUsbDevices()) != null
        UsbExclusiveEngine.retryTrigger(trigger, SystemClock.elapsedRealtime(), present)
        runUsbRetry(trigger.wire)
    }

    /**
     * Main thread. When the rule says retry: the transient fallback is cleared and the output re-created on the USB
     * device ([applyRoute]) only after the cheap checks pass (permission held, the device attached, its descriptors take
     * the format); otherwise the shared AudioTrack is not retired, since a failed claim would cut it too.
     */
    private fun runUsbRetry(what: String) {
        val now = SystemClock.elapsedRealtime()
        if (!UsbExclusiveEngine.retryDue(now)) return
        when (val check = usbOutputProvider?.precheck()) {
            // No output open: nothing to cut, the next output decides without the fallback.
            null -> UsbExclusiveEngine.beginRetry(now, hasOutput = false)
            UsbExclusiveRules.Precheck.Pass -> {
                UsbExclusiveEngine.beginRetry(now, hasOutput = true)
                applyRoute(currentWish(), "USB exclusive retry ($what)")
            }
            UsbExclusiveRules.Precheck.NotExclusive -> UsbExclusiveEngine.retryNotNeeded(now)
            is UsbExclusiveRules.Precheck.Fail -> {
                Log.i("MoeMediaIndex", "USB exclusive retry ($what) not attempted: ${check.fallback.reason}")
                UsbExclusiveEngine.retryRefused(check.fallback, now)
            }
        }
    }

    private fun describeWish(wish: UsbExclusiveRules.Wish): String =
        (if (wish.enabled) "exclusive" else "shared") + " " +
            (wish.chosen?.let { "${it.kind}:${it.productName}" } ?: "system default")

    private fun describeRoute(route: UsbExclusiveRules.Route): String = when (route) {
        is UsbExclusiveRules.Route.Exclusive -> "exclusive on ${route.device.key} (${route.device.productName})"
        is UsbExclusiveRules.Route.Shared -> if (route.noUsbDevice) "shared (no USB audio device)" else "shared"
    }

    /** The USB exclusive switch (ADR 0047), or null while the settings have not been read yet. */
    private fun readUsbExclusive(): Boolean? = try {
        when (nativeUsbExclusiveEnabled()) {
            1 -> true
            0 -> false
            else -> null
        }
    } catch (_: UnsatisfiedLinkError) {
        null
    }

    /** The DSD native passthrough switch (`dsd.nativePassthrough`, ADR 0049), or null while the settings have not been read yet. */
    private fun readDsdPassthrough(): Boolean? = try {
        when (nativeDsdPassthroughEnabled()) {
            1 -> true
            0 -> false
            else -> null
        }
    } catch (_: UnsatisfiedLinkError) {
        null
    }

    /** `dsd.noNativeDsd256` (DSD256 plays as PCM), or null while the settings have not been read yet. */
    private fun readDsdNoNative256(): Boolean? = try {
        when (nativeDsdNoNative256Enabled()) {
            1 -> true
            0 -> false
            else -> null
        }
    } catch (_: UnsatisfiedLinkError) {
        null
    }

    private external fun nativePollPlaybackCommand(): String?
    private external fun nativeOutputDevicePreference(): String?
    private external fun nativeUsbExclusiveEnabled(): Int
    private external fun nativeDsdPassthroughEnabled(): Int
    private external fun nativeDsdNoNative256Enabled(): Int
    private external fun nativeBluetoothRateFollowEnabled(): Int
    private external fun nativeBluetoothCodecPrefs(): String?
    private external fun nativeOutputSettingsGeneration(): Long

    /** The Bluetooth codec priority list prefs (`{"enabled","order"}`, ADR 0052); null until the settings are read. */
    private fun readBluetoothCodecPrefs(): String? = try {
        nativeBluetoothCodecPrefs()
    } catch (_: UnsatisfiedLinkError) {
        null
    }

    /** The Bluetooth sample-rate follow switch, or null while the settings have not been read (for [reconcileOutput]). */
    private fun readBluetoothRateFollowState(): Boolean? = try {
        when (nativeBluetoothRateFollowEnabled()) {
            1 -> true
            0 -> false
            else -> null
        }
    } catch (_: UnsatisfiedLinkError) {
        null
    }

    /** The generation of the output settings Rust holds (`android_output.rs`), or null without the library. */
    private fun readOutputSettingsGeneration(): Long? = try {
        nativeOutputSettingsGeneration()
    } catch (_: UnsatisfiedLinkError) {
        null
    }

    /** The Bluetooth sample-rate follow switch (`androidBluetoothRateFollow`, ADR 0051); off until the settings are read. */
    private fun readBluetoothRateFollow(): Boolean = try {
        nativeBluetoothRateFollowEnabled() == 1
    } catch (_: UnsatisfiedLinkError) {
        false
    }

    /** The hidden `androidRealMixerRate` switch (ADR 0048): -1 not read yet, 0 off, 1 on. */
    private external fun nativeRealMixerRateEnabled(): Int

    /** On unless settings.json turns it off; before the settings are read it is on (nothing runs without a granted source). */
    private fun readRealMixerRate(): Boolean = try {
        nativeRealMixerRateEnabled() != 0
    } catch (_: UnsatisfiedLinkError) {
        true
    }
    private external fun nativeOnPlaybackEvent(json: String)

    private fun JSONObject.optStringOrNull(key: String): String? =
        optString(key).takeIf { it.isNotBlank() && it != "null" }

    companion object {
        private const val BT_TAG = "MoeMediaIndex"
        @Volatile private var activeInstance: PlaybackService? = null

        /** Main thread. The GL overlay was created: publish the clock now and keep it fresh while playing. */
        internal fun startClockFeed() {
            val service = activeInstance ?: return
            service.publishClock(true)
            service.ensureClockPolling()
        }

        /** Main thread. The user chose another output device (ADR 0044); a service that is not running reads it when it starts. */
        internal fun applyOutputPreference(preference: OutputDevicePreference?) {
            val service = activeInstance ?: return
            service.changeOutput(UsbExclusiveRules.Wish(UsbExclusiveEngine.enabled, preference), "chosen output device") {
                service.outputRouter?.setPreference(PreferenceReading.Known(preference))
            }
            service.autoAskUsbPermission("preference")
        }

        /** Main thread. The app came to the foreground (or a trigger fired): ask for a pending USB permission now (ADR 0047). */
        internal fun requestUsbPermissionIfNeeded(trigger: String) {
            activeInstance?.autoAskUsbPermission(trigger)
        }

        /**
         * Main thread. The user switched the output mode (ADR 0047, true: 獨佔); it applies to the track that is
         * playing at once, by the routing table: exclusive → the output is re-created on the USB device the choice
         * plays on; shared → a device the app holds is handed back at once and the track goes on through Android.
         */
        internal fun applyUsbExclusive(enabled: Boolean) {
            val service = activeInstance
            if (service == null) {
                UsbExclusiveEngine.setEnabled(enabled)
                return
            }
            val chosen = service.outputRouter?.currentPreference()
            service.changeOutput(UsbExclusiveRules.Wish(enabled, chosen), "output mode") {
                UsbExclusiveEngine.setEnabled(enabled)
            }
            service.autoAskUsbPermission("mode")
        }

        /**
         * Main thread. The user flipped `dsd.nativePassthrough` (ADR 0049; Rust stored it before the push): the DSD
         * track that plays is decided again now and reloaded in its other form at its position, play or pause kept.
         * A service that is not running reads the switch at its next load.
         */
        internal fun applyDsdPassthrough() {
            activeInstance?.reconsiderDsd()
        }

        /**
         * The Bluetooth sample-rate follow switch changed (ADR 0051): a running service follows it at once (off puts
         * the original rates back); without a service, saved rates are put back by a short-lived worker.
         */
        internal fun applyBluetoothRateFollow(context: android.content.Context, enabled: Boolean) {
            val service = activeInstance
            if (service != null) {
                // Idempotent (a push and the self-reconcile may both apply it): only turning it on reads the rate.
                val wasOn = service.bluetoothRate?.settingEnabled == true
                service.bluetoothRate?.setEnabled(enabled)
                // No mixer rate known for this track yet: read it once now (DumpGate and mayDump rules apply).
                if (enabled && !wasOn) service.lastSystemRate?.let { (port, hz) -> service.requestBluetoothRate(port, hz) }
                    ?: service.outputRouter?.mixerLookup?.requestForFollow()
            } else if (!enabled) {
                BluetoothRateFollow.restoreWithoutService(context)
            }
        }

        /**
         * The Bluetooth codec priority list prefs changed (ADR 0052): a running service applies them at once (a switch
         * turned off puts the original codecs back); without a service the original codecs are put back by a short-lived
         * worker when the switch is off.
         */
        internal fun applyBluetoothCodecPrefs(context: android.content.Context, enabled: Boolean) {
            val service = activeInstance
            if (service != null) {
                // Idempotent (a push and the self-reconcile may both apply it): unchanged prefs do nothing.
                val prefs = service.readBluetoothCodecPrefs()
                if (prefs == service.appliedCodecPrefs) return
                service.appliedCodecPrefs = prefs
                service.bluetoothCodec?.prefsChanged(prefs)
            } else if (!enabled) {
                BluetoothCodecChoiceFollow.restoreWithoutService(context)
            }
        }

        /** The panel asked to check the privileged sources again: the current track is looked up again (rate-limited). */
        internal fun recheckMixerRate() {
            activeInstance?.outputRouter?.mixerLookup?.recheck()
        }

        /**
         * Main thread. USB permission was just granted: the `permissionGranted` trigger of the shared retry rule (a
         * transient fallback such as 「未取得 USB 權限」 tries the exclusive output again now; a permanent one stays).
         * Without a fallback the playing shared output moves to the USB device when the cheap checks pass.
         */
        internal fun usbPermissionGranted() {
            val service = activeInstance ?: return
            if (UsbExclusiveEngine.trackFallback != null) {
                service.usbRetryTrigger(OutputRetryRules.Trigger.PERMISSION_GRANTED)
                return
            }
            if (service.usbOutputProvider?.precheck() == UsbExclusiveRules.Precheck.Pass) {
                service.applyRoute(service.currentWish(), "USB permission granted")
            }
        }

        /** Main thread. The output devices for the settings page; [saved] is the choice in settings.json. */
        internal fun audioOutputStatus(context: android.content.Context, saved: OutputDevicePreference?): JSONObject {
            val status = activeInstance?.outputRouter?.status(saved) ?: AudioOutputRouter.idleStatus(context, saved)
            // The Bluetooth codec of each A2DP device, when the stack has told us (needs BLUETOOTH_CONNECT).
            BluetoothCodecWatch.ensure(context)
            status.put("bluetoothPermission", BluetoothCodecWatch.permissionState(context))
            status.put("bluetoothCodecs", JSONObject(BluetoothCodecWatch.snapshot() as Map<*, *>))
            // The codec priority list (ADR 0052): the phone's codecs and, per headset, what it supports; a headset
            // without known codecs is read through the helper while the page shows the list.
            val service = activeInstance
            service?.outputRouter?.let {
                val attached = it.attachedA2dpAddresses()
                service.bluetoothCodec?.ensureChoices(attached)
                service.bluetoothRate?.ensureStatus(attached)
            }
            status.put(
                "bluetoothCodecChoices",
                BluetoothCodecWatch.choicesJson(android.os.SystemClock.elapsedRealtime(), BluetoothCodecChoiceConfig.ERROR_VISIBLE_MS),
            )
            // Where the exclusive mode plays the saved choice (the USB device, or none attached; ADR 0047).
            status.optJSONObject("exclusive")?.put("route", UsbExclusiveEngine.routeJson(context, saved))
            return status
        }

        private const val CLOCK_POLL_MS = 40L

        private const val ACTIVE_POLL_INTERVAL_MS = 50L
        private const val IDLE_POLL_INTERVAL_MS = 250L
        private const val SNAPSHOT_SAMPLE_INTERVAL_MS = 250L
        private const val SNAPSHOT_MIN_INTERVAL_MS = 200L
        private const val LOAD_ACK_TIMEOUT_MS = 8_000L
        // Shorter than the wait of the Rust side (15 s), so the refusal arrives before Rust gives up.
        private const val PREFLIGHT_TIMEOUT_MS = 12_000L
        private const val MAX_NOTIFICATION_SOURCE_BYTES = 32 * 1024 * 1024
        private const val MAX_NOTIFICATION_ARTWORK_BYTES = 256 * 1024
        private const val MAX_NOTIFICATION_ARTWORK_SIDE = 320
        private const val MAX_ARTWORK_PIXELS = 64L * 1024 * 1024
        private const val ARTWORK_COPY_BUFFER_SIZE = 32 * 1024
        private const val ARTWORK_PREPARATION_TIMEOUT_MS = 4_000L
        private const val NOTIFICATION_JPEG_QUALITY = 82
        private val SERVICE_GENERATIONS = AtomicLong(0L)
        private val EVENT_IDS = AtomicLong(0L)
    }
}

/**
 * The state name a snapshot reports. Told to play but still filling (a seek, a slow remote read) is "buffering",
 * not a pause: the app keeps the controls in "playing" and only stops counting listening time, so a seek no longer
 * flashes the play button.
 */
internal fun playbackStateName(
    hasError: Boolean,
    ended: Boolean,
    isPlaying: Boolean,
    playWhenReady: Boolean,
    buffering: Boolean,
    stopped: Boolean,
    ready: Boolean,
    hasItem: Boolean,
): String = when {
    hasError -> "error"
    ended -> "ended"
    isPlaying -> "playing"
    playWhenReady && buffering && hasItem -> "buffering"
    stopped -> "stopped"
    ready && hasItem -> "paused"
    hasItem -> "ready"
    else -> "empty"
}
