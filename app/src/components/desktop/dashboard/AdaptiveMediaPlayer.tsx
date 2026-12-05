import { sanitizeDisplayName } from '../../../utils/displayName';
import {useTranslation} from 'react-i18next';
import { lazy, useEffect, useRef, useState, useCallback, useMemo } from 'react';
import { X, ChevronLeft, ChevronRight, AlertTriangle, Loader2, RefreshCw, StopCircle, Maximize2, Minimize2, Volume2, VolumeX, Volume1, Play, Zap } from 'lucide-react';
import { invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { toast } from 'sonner';
import type Hls from 'hls.js';
import { TelegramFile, StreamingQuality, TranscodePrepareResult, TranscodeJobPhase, TranscodeCapabilities, MasterPlaylistInfo, qualityLabel, HLS_QUALITIES } from '../../../types';
import { useAdaptiveStreaming } from '../../../hooks/useAdaptiveStreaming';
import { LazyFeatureBoundary } from '../../shared/LazyFeatureBoundary';
import { FfmpegInstallNotice } from '../../shared/FfmpegInstallNotice';
import { buildAuthenticatedHlsUrl } from '../../../services/hlsPlayback';
import { shouldHandleMediaShortcut } from '../../../services/mediaKeyboard';
import type { DesktopPlayback } from '../../../hooks/useDesktopPlayback';
import { PlaybackControls } from '../playback/PlaybackControls';
import i18n from '../../../i18n';

const QualitySelector = lazy(() => import('../../shared/QualitySelector').then(module => ({
    default: module.QualitySelector,
})));
const MediaPlayerStats = lazy(() => import('./MediaPlayerStats'));

interface AdaptiveMediaPlayerProps {
    file: TelegramFile;
    activeFolderId: number | null;
    onClose: () => void;
    onNext?: () => void;
    onPrev?: () => void;
    currentIndex?: number;
    totalItems?: number;
    streamUrl: string;
    playback?: DesktopPlayback;
}

const STREAM_BASE_KEY = '/stream/';

export function AdaptiveMediaPlayer({
    file,
    activeFolderId,
    onClose,
    onNext,
    onPrev,
    currentIndex,
    totalItems,
    streamUrl,
    playback,
}: AdaptiveMediaPlayerProps) {
    useTranslation();
    // ── Restart counter for MSE pipeline reinit ──────────────────────
    // Must be declared BEFORE restartStreamUrl useMemo
    const [restartNonce, setRestartNonce] = useState(0);

    // ── fMP4 remux state ────────────────────────────────────────────
    const [fmp4Remuxing, setFmp4Remuxing] = useState(false);
    const [fmp4StreamUrl, setFmp4StreamUrl] = useState<string | null>(null);
    const fmp4RemuxingRef = useRef(false);
    const [playbackConfirmed, setPlaybackConfirmed] = useState(false);
    const playbackConfirmedRef = useRef(false);
    const [originalPlaybackError, setOriginalPlaybackError] = useState<string | null>(null);
    // Generation counter bumped on source change so stale async IIFEs
    // from a previous file don't set state on the current file.
    const remuxGenerationRef = useRef(0);

    // ── Effective stream URL: use fMP4 URL when available ────────────
    const effectiveStreamUrl = fmp4StreamUrl || streamUrl;

    // ── Original MSE streaming (for "original" quality) ──────────────
    // Changing restartNonce forces the hook to reinitialize by altering the streamUrl
    const restartStreamUrl = useMemo(() => {
        if (restartNonce > 0) {
            const sep = effectiveStreamUrl.includes('?') ? '&' : '?';
            return `${effectiveStreamUrl}${sep}_r=${restartNonce}`;
        }
        return effectiveStreamUrl;
    }, [effectiveStreamUrl, restartNonce]);

    // ── Refs for late-bound values needed by progressive handler ─────
    const abortMseRef = useRef<(() => void) | null>(null);
    const logRef = useRef<((msg: string, ...args: unknown[]) => void) | null>(null);
    const transcodeCapsRef = useRef<TranscodeCapabilities | null>(null);

    // ── Handle progressive MP4 detection — trigger fMP4 remux ──────
    const handleProgressiveDetected = useCallback(() => {
        if (fmp4RemuxingRef.current) return;

        // Don't attempt fMP4 remux if FFmpeg is not available — silently
        // fall back to native <video> without showing an error overlay.
        if (!transcodeCapsRef.current?.available) {
            logRef.current?.('Progressive MP4 detected, but FFmpeg unavailable — using native video');
            return;
        }

        fmp4RemuxingRef.current = true;
        setFmp4Remuxing(true);

        // Capture the generation counter so the async IIFE can bail out
        // if the user navigates to a different file before the remux
        // completes (prevents stale errors from leaking onto the wrong file).
        const gen = remuxGenerationRef.current;

        logRef.current?.('Progressive MP4 detected — triggering fMP4 remux...');

        (async () => {
            try {
                const remuxPreparation = await invoke<{ url: string; output_file_key: string; status: string }>(
                    'cmd_prepare_fmp4_stream',
                    {
                        messageId: file.id,
                        folderId: activeFolderId,
                    },
                );

                if (gen !== remuxGenerationRef.current) {
                    logRef.current?.('fMP4 remux: source changed, discarding stale result');
                    fmp4RemuxingRef.current = false;
                    return;
                }

                if (remuxPreparation.status === 'ready') {
                    if (playbackConfirmedRef.current) {
                        logRef.current?.('fMP4 cached while original playback is active; keeping current source');
                        setFmp4Remuxing(false);
                        fmp4RemuxingRef.current = false;
                        return;
                    }
                    const fullUrl = `${streamBaseRef.current}${remuxPreparation.url}?token=${streamTokenRef.current}`;
                    logRef.current?.('fMP4 already cached, switching to:', fullUrl);
                    abortMseRef.current?.();
                    setFmp4StreamUrl(fullUrl);
                    setFmp4Remuxing(false);
                    fmp4RemuxingRef.current = false;
                    setRestartNonce(n => n + 1);
                    return;
                }

                logRef.current?.('fMP4 remux started in background, polling status...');
                const fileKey = remuxPreparation.output_file_key;
                const fmp4Url = remuxPreparation.url;

                const poll = async (): Promise<void> => {
                    for (let i = 0; i < 600; i++) { // max 10 minutes
                        await new Promise(r => setTimeout(r, 1000));
                        if (gen !== remuxGenerationRef.current) {
                            logRef.current?.('fMP4 poll: source changed, stopping');
                            fmp4RemuxingRef.current = false;
                            return;
                        }

                        const status = await invoke<{ status: string; error: string | null }>(
                            'cmd_get_fmp4_status',
                            { fileKey },
                        );

                        if (status.status === 'ready') {
                            if (playbackConfirmedRef.current) {
                                logRef.current?.('fMP4 remux completed during playback; keeping current source');
                                setFmp4Remuxing(false);
                                fmp4RemuxingRef.current = false;
                                return;
                            }
                            const fullUrl = `${streamBaseRef.current}${fmp4Url}?token=${streamTokenRef.current}`;
                            logRef.current?.('fMP4 remux complete, switching to:', fullUrl);
                            abortMseRef.current?.();
                            setFmp4StreamUrl(fullUrl);
                            setFmp4Remuxing(false);
                            fmp4RemuxingRef.current = false;
                            setRestartNonce(n => n + 1);
                            return;
                        }

                        if (status.status === 'error') {
                            throw new Error(status.error || 'fMP4 remux failed');
                        }

                    }
                    throw new Error('fMP4 remux timed out after 10 minutes');
                };

                await poll();
            } catch (error: unknown) {
                // Don't show error if the user already moved to another file.
                if (gen !== remuxGenerationRef.current) {
                    fmp4RemuxingRef.current = false;
                    return;
                }
                logRef.current?.('fMP4 remux failed:', String(error));
                setFmp4Remuxing(false);
                fmp4RemuxingRef.current = false;
                // The hook will fall back to native video since we
                // didn't provide a new URL
            }
        })();
    }, [file.id, activeFolderId]);

    // ── progressive callback for useAdaptiveStreaming ────────────────
    const progressiveCallback = useMemo(
        () => handleProgressiveDetected,
        [handleProgressiveDetected],
    );

    const {
        videoRef: mseVideoRef,
        phase: msePhase,
        error: mseError,
        tracks,
        loadProgress,
        currentQuality,
        setQuality,
        adaptiveMode,
        setAdaptiveMode,
        measuredKbps,
        useFallback,
        fallbackUrl,
        abort: abortMse,
    } = useAdaptiveStreaming(restartStreamUrl, file.name, progressiveCallback);

    // ── HLS transcode state ──────────────────────────────────────────
    // playbackMode is the single source of truth: 'original' or 'hls'
    const [playbackMode, setPlaybackMode] = useState<'original' | 'hls'>('original');
    const [hlsQuality, setHlsQuality] = useState<StreamingQuality | null>(null);
    const [hlsPhase, setHlsPhase] = useState<TranscodeJobPhase>('idle');
    const [hlsProgress, setHlsProgress] = useState(0);
    const [hlsError, setHlsError] = useState<string | null>(null);
    const [hlsPlaylistUrl, setHlsPlaylistUrl] = useState<string | null>(null);
    const [transcodeCapabilities, setTranscodeCapabilities] = useState<TranscodeCapabilities | null>(null);
    const [hlsVariantStates, setHlsVariantStates] = useState<Record<string, TranscodeJobPhase>>({});

    const hlsRef = useRef<Hls | null>(null);
    const hlsVideoRef = useRef<HTMLVideoElement>(null);
    const pollTimerRef = useRef<ReturnType<typeof setInterval> | null>(null);
    const savedTimeRef = useRef<number>(0);
    const hlsQualityRef = useRef<StreamingQuality | null>(null);
    const streamTokenRef = useRef<string>('');
    const currentJobIdRef = useRef<string | null>(null);
    const streamBaseRef = useRef<string>('');
    const containerRef = useRef<HTMLDivElement>(null);
    const getActiveVideo = useCallback(() => containerRef.current?.querySelector('video') ?? null, []);
    const [isFullscreen, setIsFullscreen] = useState(false);
    const isFullscreenRef = useRef(false);
    // HLS video ready flag for retry-safe attach
    const [hlsVideoReady, setHlsVideoReady] = useState(false);
    // Callback ref: fires when HLS video element mounts
    const hlsVideoCallbackRef = useCallback((el: HTMLVideoElement | null) => {
        (hlsVideoRef as React.MutableRefObject<HTMLVideoElement | null>).current = el;
        setHlsVideoReady(!!el);
        playback?.attachMedia(el);
    }, [playback?.attachMedia]);
    const originalVideoCallbackRef = useCallback((el: HTMLVideoElement | null) => {
        mseVideoRef.current = el;
        playback?.attachMedia(el);
    }, [mseVideoRef, playback?.attachMedia]);

    const log = useCallback((msg: string, ...args: unknown[]) => {
        if (import.meta.env.DEV) console.debug(`[AdaptivePlayer] ${msg}`, ...args);
    }, []);
    // Wire late-bound refs for the progressive handler
    logRef.current = log;

    const markPlaybackConfirmed = useCallback(() => {
        playbackConfirmedRef.current = true;
        setPlaybackConfirmed(true);
        setOriginalPlaybackError(null);
    }, []);

    const handleOriginalPlaybackError = useCallback((event: React.SyntheticEvent<HTMLVideoElement>) => {
        playbackConfirmedRef.current = false;
        setPlaybackConfirmed(false);
        setOriginalPlaybackError(event.currentTarget.error?.message || i18n.t('transfer_copy.unknown_error'));
    }, []);

    // ── Volume state ─────────────────────────────────────────────────
    const [volume, setVolume] = useState(1);
    const [isMuted, setIsMuted] = useState(false);
    const [showVolumeSlider, setShowVolumeSlider] = useState(false);
    const volumeBeforeMute = useRef(1);

    // ── Source / playing resolution tracking ──────────────────────────
    const [sourceResolution, setSourceResolution] = useState<{ w: number; h: number } | null>(null);
    const [playingResolution, setPlayingResolution] = useState<{ w: number; h: number } | null>(null);

    // ── Source height for upscale prevention ──────────────────────────
    const sourceHeight = useMemo(() => {
        // From MSE tracks (mp4box metadata)
        const videoTrack = tracks.find(t => t.type === 'video');
        if (videoTrack?.height) return videoTrack.height;
        // From resolution badge (HLS metadata or video element)
        if (sourceResolution?.h) return sourceResolution.h;
        return null;
    }, [tracks, sourceResolution]);

    // ── Debug overlay ───────────────────────────────────────────────
    const [debugOverlay, setDebugOverlay] = useState(() => {
        try { return localStorage.getItem('debug_overlay') === '1'; } catch { return false; }
    });

    const toggleDebugOverlay = useCallback(() => {
        setDebugOverlay(prev => {
            const next = !prev;
            try { localStorage.setItem('debug_overlay', next ? '1' : '0'); } catch {}
            return next;
        });
    }, []);

    // Clear transcode cache for current file
    const [clearingCache, setClearingCache] = useState(false);

    const handleClearTranscodeCache = useCallback(async () => {
        const generation = remuxGenerationRef.current;
        const isCurrent = () => generation === remuxGenerationRef.current;
        setClearingCache(true);
        try {
            // Cache identity includes the account. Keep the backend authoritative
            // so a retry cannot silently target a legacy, unscoped cache entry.
            const playlist = await invoke<MasterPlaylistInfo>('cmd_get_master_playlist_info', {
                messageId: file.id,
                folderId: activeFolderId,
            });
            if (!isCurrent()) return;
            const fileKey = playlist?.file_key;
            // Omitting fileKey means "clear every file", so fail closed if the
            // lookup did not provide a usable identity.
            if (!fileKey?.trim()) throw new Error('The transcode cache identity is unavailable');
            if (playback?.ownerId && !fileKey.startsWith(`${playback.ownerId}_`)) throw new Error('ACCOUNT_CHANGED');
            const msg = await invoke<string>('cmd_clear_transcode_cache', { fileKey });
            if (!isCurrent()) return;
            toast.success(msg);
            log('cleared transcode cache for', fileKey);
        } catch (e) {
            if (isCurrent()) toast.error(`Failed to clear cache: ${e}`);
        } finally {
            if (isCurrent()) setClearingCache(false);
        }
    }, [file.id, activeFolderId, playback?.ownerId, log]);

    // Track resolution from MSE track info
    useEffect(() => {
        const videoTrack = tracks.find(t => t.type === 'video');
        if (videoTrack?.width && videoTrack?.height && !sourceResolution) {
            setSourceResolution({ w: videoTrack.width, h: videoTrack.height });
        }
    }, [tracks, sourceResolution]);

    // Poll active video element for current playing resolution
    useEffect(() => {
        const interval = setInterval(() => {
            const video = (playbackMode === 'hls' ? hlsVideoRef.current : mseVideoRef.current);
            if (video && video.videoWidth > 0 && video.videoHeight > 0) {
                const pw = video.videoWidth;
                const ph = video.videoHeight;
                setPlayingResolution(prev => {
                    if (!prev || prev.w !== pw || prev.h !== ph) return { w: pw, h: ph };
                    return prev;
                });
            }
        }, 2000);
        return () => clearInterval(interval);
    }, [playbackMode]);

    // Sync volume to active video element
    const applyVolume = useCallback((v: number, muted: boolean) => {
        const video = getActiveVideo();
        if (video) {
            video.volume = muted ? 0 : v;
            video.muted = muted;
        }
    }, [getActiveVideo]);

    const handleVolumeChange = useCallback((newVolume: number) => {
        const clamped = Math.max(0, Math.min(1, newVolume));
        setVolume(clamped);
        setIsMuted(clamped === 0);
        applyVolume(clamped, clamped === 0);
        if (clamped > 0) volumeBeforeMute.current = clamped;
    }, [applyVolume]);

    // Wire abortMse ref for progressive handler
    abortMseRef.current = abortMse;

    const toggleMute = useCallback(() => {
        if (isMuted) {
            setIsMuted(false);
            setVolume(volumeBeforeMute.current);
            applyVolume(volumeBeforeMute.current, false);
        } else {
            volumeBeforeMute.current = volume || 1;
            setIsMuted(true);
            setVolume(volume);
            applyVolume(volume, true);
        }
    }, [isMuted, volume, applyVolume]);

    // Re-apply volume when video element changes (HLS <-> MSE)
    useEffect(() => {
        const video = getActiveVideo();
        if (video) {
            video.volume = isMuted ? 0 : volume;
            video.muted = isMuted;
        }
    }, [getActiveVideo, isMuted, volume, hlsPhase, msePhase]);

    // Native controls and restored playback preferences also change volume.
    // Keep the custom mute control in sync with the actual active element.
    useEffect(() => {
        const video = getActiveVideo();
        if (!video) return;
        const sync = () => {
            setIsMuted(video.muted || video.volume === 0);
            setVolume(video.volume);
            if (!video.muted && video.volume > 0) volumeBeforeMute.current = video.volume;
        };
        video.addEventListener('volumechange', sync);
        return () => video.removeEventListener('volumechange', sync);
    }, [getActiveVideo, playbackMode, hlsPhase, msePhase, useFallback]);

    // Extract stream token and base URL once
    useEffect(() => {
        try {
            const url = new URL(streamUrl);
            const token = url.searchParams.get('token');
            if (token) streamTokenRef.current = token;
            // Store origin for constructing HLS URLs
            const streamIdx = streamUrl.indexOf(STREAM_BASE_KEY);
            if (streamIdx !== -1) {
                streamBaseRef.current = streamUrl.substring(0, streamIdx);
            } else {
                streamBaseRef.current = url.origin;
            }
        } catch { /* ignore */ }

        // Reset fMP4 remux state when switching files.
        // Prevents stale error / loading state from a previous progressive
        // MP4 from leaking into the current file (especially fragmented MP4s
        // that never trigger the remux pipeline).
        // Also bump the generation counter so any in-flight async invokes
        // from the previous file discard their results instead of setting
        // state on the new file.
        setFmp4Remuxing(false);
        setFmp4StreamUrl(null);
        fmp4RemuxingRef.current = false;
        playbackConfirmedRef.current = false;
        setPlaybackConfirmed(false);
        setOriginalPlaybackError(null);
        setClearingCache(false);
        remuxGenerationRef.current += 1;
        return () => { remuxGenerationRef.current += 1; };
    }, [streamUrl, file.id, activeFolderId]);

    // ── Fetch transcode capabilities ──────────────────────────────────
    useEffect(() => {
        invoke<TranscodeCapabilities>('cmd_get_transcode_capabilities')
            .then(caps => {
                log('transcodeCapabilities', caps);
                setTranscodeCapabilities(caps);
                transcodeCapsRef.current = caps;
            })
            .catch(() => {
                const fallback = { available: false, variants: [], mode: 'original' as const };
                setTranscodeCapabilities(fallback);
                transcodeCapsRef.current = fallback;
            });
    }, []);

    // ── Poll transcode status ────────────────────────────────────────
    const pollTranscodeStatus = useCallback((jobId: string, quality: StreamingQuality) => {
        if (pollTimerRef.current) clearInterval(pollTimerRef.current);

        pollTimerRef.current = setInterval(async () => {
            try {
                const status = await invoke<{
                    job_id: string;
                    status: string;
                    progress: number;
                    error: string | null;
                    playlist_url: string | null;
                }>('cmd_get_transcode_status', { jobId });

                log('cmd_get_transcode_status result', { jobId, status: status.status, progress: status.progress });

                const q = quality;
                switch (status.status) {
                    case 'caching':
                        setHlsPhase('caching');
                        setHlsProgress(status.progress);
                        break;
                    case 'transcoding':
                        setHlsPhase('transcoding');
                        setHlsProgress(status.progress);
                        break;
                    case 'ready':
                        if (pollTimerRef.current) clearInterval(pollTimerRef.current);
                        setHlsPhase('ready');
                        setHlsProgress(1);
                        if (status.playlist_url) {
                            const fullUrl = buildAuthenticatedHlsUrl(streamUrl, status.playlist_url);
                            setHlsPlaylistUrl(fullUrl);
                        } else {
                            setHlsPhase('failed');
                            setHlsError('The transcode completed without a playable HLS playlist');
                            setHlsVariantStates(prev => ({ ...prev, [q]: 'failed' }));
                            break;
                        }
                        setHlsVariantStates(prev => ({ ...prev, [q]: 'ready' }));
                        break;
                    case 'error':
                        if (pollTimerRef.current) clearInterval(pollTimerRef.current);
                        setHlsPhase('failed');
                        setHlsError(status.error || 'Transcode failed');
                        setHlsVariantStates(prev => ({ ...prev, [q]: 'failed' }));
                        break;
                    case 'cancelled':
                        if (pollTimerRef.current) clearInterval(pollTimerRef.current);
                        setHlsPhase('idle');
                        break;
                }
            } catch {
                // Status check failed, will retry
            }
        }, 1000);
    }, [log, streamUrl]);

    // ── Start HLS transcode for a quality ───────────────────────────
    const startTranscode = useCallback(async (quality: StreamingQuality) => {
        if (quality === 'original' || !HLS_QUALITIES.includes(quality)) return;

        log('startTranscode', { quality, activeFolderId, messageId: file.id });

        // Save current playback time
        const video = mseVideoRef.current || hlsVideoRef.current;
        if (video) savedTimeRef.current = video.currentTime;

        hlsQualityRef.current = quality;
        playbackConfirmedRef.current = false;
        setPlaybackConfirmed(false);
        setPlaybackMode('hls');
        setHlsQuality(quality);
        setHlsPhase('preparing');
        setHlsProgress(0);
        setHlsError(null);
        setHlsPlaylistUrl(null);

        // Abort the original MSE download to save bandwidth
        abortMse();

        // Destroy existing HLS instance
        if (hlsRef.current) {
            hlsRef.current.destroy();
            hlsRef.current = null;
        }

        try {
            // Use activeFolderId instead of file.folder_id so we resolve the correct peer
            const transcodePreparation = await invoke<TranscodePrepareResult>('cmd_prepare_transcoded_stream', {
                messageId: file.id,
                folderId: activeFolderId,
                quality,
            });

            log('cmd_prepare_transcoded_stream result', transcodePreparation);

            if (transcodePreparation.status === 'ready') {
                setHlsPhase('ready');
                setHlsProgress(1);
                setHlsVariantStates(prev => ({ ...prev, [quality]: 'ready' }));
                if (transcodePreparation.playlist_url) {
                    const fullUrl = buildAuthenticatedHlsUrl(streamUrl, transcodePreparation.playlist_url);
                    log('hlsPlaylistUrl', fullUrl);
                    setHlsPlaylistUrl(fullUrl);
                } else {
                    setHlsPhase('failed');
                    setHlsError('The cached transcode has no playable HLS playlist');
                    setHlsVariantStates(prev => ({ ...prev, [quality]: 'failed' }));
                }
            } else if (transcodePreparation.status === 'error') {
                setHlsPhase('failed');
                setHlsError(transcodePreparation.error || 'Transcode failed to start');
                setHlsVariantStates(prev => ({ ...prev, [quality]: 'failed' }));
            } else {
                currentJobIdRef.current = transcodePreparation.job_id;
                setHlsVariantStates(prev => ({ ...prev, [quality]: 'preparing' }));
                pollTranscodeStatus(transcodePreparation.job_id, quality);
            }
        } catch (error: unknown) {
            log('startTranscode error', String(error));
            setHlsPhase('failed');
            setHlsError(String(error));
            setHlsVariantStates(prev => ({ ...prev, [quality]: 'failed' }));
        }
    }, [file.id, activeFolderId, mseVideoRef, pollTranscodeStatus, abortMse, log, streamUrl]);

    // ── Handle quality change ────────────────────────────────────────
    const handleQualityChange = useCallback((quality: StreamingQuality) => {
        log('handleQualityChange', { quality, currentPlaybackMode: playbackMode, transcodeAvailable: transcodeCapabilities?.available });

        // Always update quality first for immediate UI feedback
        setQuality(quality);

        if (quality === 'original') {
            // Clean up HLS if switching back from transcode mode
            if (hlsRef.current) {
                hlsRef.current.destroy();
                hlsRef.current = null;
            }
            if (pollTimerRef.current) {
                clearInterval(pollTimerRef.current);
                pollTimerRef.current = null;
            }
            hlsQualityRef.current = null;
            currentJobIdRef.current = null;
            playbackConfirmedRef.current = false;
            setPlaybackConfirmed(false);
            setOriginalPlaybackError(null);
            setPlaybackMode('original');
            setHlsPhase('idle');
            setHlsQuality(null);
            setHlsPlaylistUrl(null);
            setHlsError(null);
            setHlsVideoReady(false);
            // Force re-init of the MSE pipeline by bumping restartNonce.
            // This causes useAdaptiveStreaming to reinitialize with a new streamUrl.
            log('Switching back to original — restarting MSE pipeline');
            setRestartNonce(n => n + 1);
        } else if (transcodeCapabilities?.available) {
            // FFmpeg available — start real transcode for HLS playback
            startTranscode(quality);
        } else {
            // FFmpeg not available — log and fall through to throttle mode
            log('FFmpeg unavailable, using throttle mode for', quality);
        }
        // If FFmpeg not available: setQuality already applied the bandwidth throttle
    }, [setQuality, startTranscode, transcodeCapabilities, playbackMode, log]);

    // ── Fullscreen helpers (DOM/video fullscreen first, Tauri fallback) ──
    const enterFullscreen = useCallback(async () => {
        // Try DOM/video fullscreen first
        let fullscreenSuccess = false;
        try {
            const video = getActiveVideo();
            if (video && typeof video.requestFullscreen === 'function') {
                await video.requestFullscreen({ navigationUI: 'hide' });
                fullscreenSuccess = true;
            } else if (containerRef.current) {
                await containerRef.current.requestFullscreen({ navigationUI: 'hide' });
                fullscreenSuccess = true;
            }
        } catch { /* DOM fullscreen not supported or denied */ }
        // Fall back to Tauri window fullscreen if DOM fullscreen failed
        if (!fullscreenSuccess) {
            try {
                await getCurrentWindow().setFullscreen(true);
            } catch {}
        }
        setIsFullscreen(true);
    }, [getActiveVideo]);

    const exitFullscreen = useCallback(async () => {
        if (document.fullscreenElement) {
            await document.exitFullscreen().catch(() => {});
        }
        try {
            await getCurrentWindow().setFullscreen(false);
        } catch {}
        setIsFullscreen(false);
    }, []);

    const toggleFullscreen = useCallback(async () => {
        if (isFullscreenRef.current) {
            await exitFullscreen();
        } else {
            await enterFullscreen();
        }
    }, [enterFullscreen, exitFullscreen]);

    // Sync isFullscreen ref (avoids re-registering event listeners on every toggle)
    useEffect(() => {
        isFullscreenRef.current = isFullscreen;
    }, [isFullscreen]);

    // Sync isFullscreen from both Tauri window + DOM fullscreen sources.
    // isFullscreen is true if EITHER source reports fullscreen.
    useEffect(() => {
        let mounted = true;
        let unlistenFn: (() => void) | undefined;

        // Track each source independently so we can OR them
        let tauriFs = false;
        let domFs = false;
        const sync = () => { if (mounted) setIsFullscreen(tauriFs || domFs); };

        const attach = async () => {
            const dispose = await getCurrentWindow().onResized(async () => {
                if (!mounted) return;
                try {
                    tauriFs = await getCurrentWindow().isFullscreen();
                    sync();
                } catch {}
            });
            if (mounted) unlistenFn = dispose;
            else dispose();
        };
        void attach().catch(() => {});

        const onFsChange = () => {
            domFs = !!document.fullscreenElement;
            sync();
        };
        document.addEventListener('fullscreenchange', onFsChange);

        return () => {
            mounted = false;
            unlistenFn?.();
            document.removeEventListener('fullscreenchange', onFsChange);
        };
    }, []);

    // ── Initialize hls.js when playlist is ready ─────────────────────
    useEffect(() => {
        if (playbackMode !== 'hls' || !hlsPlaylistUrl || hlsPhase !== 'ready') return;
        if (!hlsVideoReady) {
            log('hlsVideoRef not ready yet, waiting for callback ref...');
            return;
        }
        const video = hlsVideoRef.current;
        if (!video) return;

        log('Initializing HLS playback', { playlistUrl: hlsPlaylistUrl });

        // Seek to saved position
        const savedTime = savedTimeRef.current;

        const onHlsMetadata = () => {
            const v = hlsVideoRef.current;
            if (v) {
                log('HLS metadata', {
                    width: v.videoWidth,
                    height: v.videoHeight,
                    src: v.currentSrc,
                });
                // Capture source resolution for the badge
                if (v.videoWidth > 0 && v.videoHeight > 0) {
                    setSourceResolution(prev => prev || { w: v.videoWidth, h: v.videoHeight });
                }
            }
        };

        let disposed = false;
        let removeNativeListeners: (() => void) | null = null;

        void import('hls.js').then(({ default: HlsRuntime }) => {
            if (disposed) return;
            if (HlsRuntime.isSupported()) {
                const token = streamTokenRef.current;
                const hls = new HlsRuntime({
                    enableWorker: true,
                    lowLatencyMode: false,
                    backBufferLength: 90,
                    // ── Token propagation: append ?token=... to every /hls/ request ──
                    // Guard against URLs that already have a token param
                    xhrSetup: (xhr, url) => {
                        if (token && url.includes('/hls/') && !/[?&]token=/.test(url)) {
                            const sep = url.includes('?') ? '&' : '?';
                            xhr.open('GET', `${url}${sep}token=${encodeURIComponent(token)}`, true);
                        }
                    },
                });
                hlsRef.current = hls;
                let networkRecoveryAttempted = false;
                let mediaRecoveryAttempted = false;

                // WebView2 is more reliable when the MediaSource is attached before
                // the manifest request starts.
                hls.on(HlsRuntime.Events.MEDIA_ATTACHED, () => {
                    hls.loadSource(hlsPlaylistUrl);
                });

                hls.on(HlsRuntime.Events.MANIFEST_PARSED, () => {
                    log('HLS MANIFEST_PARSED, seeking to', savedTime);
                    onHlsMetadata();
                    if (savedTime > 0) video.currentTime = savedTime;
                    video.play().catch(() => {});
                });

                hls.on(HlsRuntime.Events.ERROR, (_event, data) => {
                    if (data.fatal) {
                        log('HLS fatal error', data.type, data.details);
                        console.error('[HLS] Fatal error:', data.type, data.details);

                        if (data.type === HlsRuntime.ErrorTypes.NETWORK_ERROR && !networkRecoveryAttempted) {
                            networkRecoveryAttempted = true;
                            hls.startLoad();
                            return;
                        }
                        if (data.type === HlsRuntime.ErrorTypes.MEDIA_ERROR && !mediaRecoveryAttempted) {
                            mediaRecoveryAttempted = true;
                            hls.recoverMediaError();
                            return;
                        }

                        setHlsError(`HLS playback error: ${data.details}`);
                        setHlsPhase('failed');
                    } else {
                        log('HLS non-fatal error', data.type, data.details);
                    }
                });
                hls.attachMedia(video);
            } else if (video.canPlayType('application/vnd.apple.mpegurl')) {
                // Native HLS fallback for engines without MediaSource support.
                const handleLoadedMetadata = () => {
                    onHlsMetadata();
                    if (savedTime > 0) video.currentTime = savedTime;
                    video.play().catch(() => {});
                };
                const handleNativeError = () => {
                    setHlsError(`Native HLS playback error${video.error?.message ? `: ${video.error.message}` : ''}`);
                    setHlsPhase('failed');
                };
                video.addEventListener('loadedmetadata', handleLoadedMetadata, { once: true });
                video.addEventListener('error', handleNativeError, { once: true });
                video.src = hlsPlaylistUrl;
                removeNativeListeners = () => {
                    video.removeEventListener('loadedmetadata', handleLoadedMetadata);
                    video.removeEventListener('error', handleNativeError);
                };
            } else {
                log('HLS not supported in this browser');
                setHlsError('HLS playback not supported in this browser');
                setHlsPhase('failed');
            }
        }).catch(() => {
            if (disposed) return;
            setHlsError('HLS playback module could not be loaded');
            setHlsPhase('failed');
        });

        return () => {
            disposed = true;
            removeNativeListeners?.();
            const activeHls = hlsRef.current;
            if (activeHls) {
                hlsRef.current = null;
                activeHls.destroy();
            }
        };
    }, [playbackMode, hlsPlaylistUrl, hlsPhase, hlsVideoReady, log]);

    // ── Cancel ongoing transcode ─────────────────────────────────────
    const cancelTranscode = useCallback(async () => {
        log('cancelTranscode');
        const jobId = currentJobIdRef.current;
        if (jobId) {
            try { await invoke('cmd_cancel_transcode', { jobId }); } catch {}
            currentJobIdRef.current = null;
        }
        if (pollTimerRef.current) {
            clearInterval(pollTimerRef.current);
            pollTimerRef.current = null;
        }
        if (hlsRef.current) {
            hlsRef.current.destroy();
            hlsRef.current = null;
        }
        hlsQualityRef.current = null;
        playbackConfirmedRef.current = false;
        setPlaybackConfirmed(false);
        setOriginalPlaybackError(null);
        setPlaybackMode('original');
        setHlsPhase('idle');
        setHlsQuality(null);
        setHlsPlaylistUrl(null);
        setHlsError(null);
        setHlsVideoReady(false);
        setQuality('original');
        // Force re-init of the MSE pipeline
        log('cancelTranscode — restarting MSE pipeline');
        setRestartNonce(n => n + 1);
    }, [setQuality, log]);

    // ── Retry failed transcode ───────────────────────────────────────
    const retryTranscode = useCallback(() => {
        if (hlsQuality) startTranscode(hlsQuality);
    }, [hlsQuality, startTranscode]);

    // ── Cleanup ──────────────────────────────────────────────────────
    useEffect(() => {
        return () => {
            if (hlsRef.current) {
                hlsRef.current.destroy();
                hlsRef.current = null;
            }
            if (pollTimerRef.current) {
                clearInterval(pollTimerRef.current);
                pollTimerRef.current = null;
            }
        };
    }, []);

    // ── Keyboard shortcuts ───────────────────────────────────────────
    useEffect(() => {
        const handleKeyDown = (e: KeyboardEvent) => {
            if (!shouldHandleMediaShortcut(e)) return;
            const key = e.key.toLowerCase();
            if (e.key === 'ArrowRight' || key === 'l') { e.preventDefault(); onNext?.(); }
            else if (e.key === 'ArrowLeft' || key === 'j') { e.preventDefault(); onPrev?.(); }
            else if (e.key === 'Escape') {
                e.preventDefault();
                // Exit fullscreen first, then close
                if (isFullscreenRef.current) {
                    toggleFullscreen();
                } else {
                    onClose();
                }
            }
            else if (key === 'f') { e.preventDefault(); toggleFullscreen(); }
            else if (key === 'm') { e.preventDefault(); toggleMute(); }
            else if (key === 'd') { e.preventDefault(); toggleDebugOverlay(); }
            else if (e.key === ' ') {
                e.preventDefault();
                const video = getActiveVideo();
                if (video) {
                    video.paused ? video.play().catch(() => {}) : video.pause();
                }
            }
        };
        window.addEventListener('keydown', handleKeyDown);
        return () => window.removeEventListener('keydown', handleKeyDown);
    }, [getActiveVideo, onClose, onNext, onPrev, toggleFullscreen, toggleMute, toggleDebugOverlay]);

    // ── Determine current display state ──────────────────────────────
    const isHlsMode = playbackMode === 'hls';
    const hasVideoTrack = tracks.some(t => t.type === 'video');
    const isMseLoading = msePhase === 'loading' || msePhase === 'initializing';
    const isHlsLoading = hlsPhase === 'preparing' || hlsPhase === 'caching' || hlsPhase === 'transcoding';
    const originalDisplayPhase: string = originalPlaybackError
        ? 'error'
        : useFallback
            ? (playbackConfirmed ? 'playing' : 'loading')
            : (isMseLoading ? 'loading' : msePhase);
    const displayPhase: string = isHlsMode ? hlsPhase : originalDisplayPhase;
    const displayError: string | null = isHlsMode ? hlsError : (originalPlaybackError || mseError);
    const showOriginalVideo = !isHlsMode && !useFallback;

    // Build the effective quality label
    const effectiveQuality: StreamingQuality = isHlsMode ? (hlsQuality || 'original') : currentQuality;

    // Suspend only the controls. Switching layouts or opening diagnostics
    // must not suspend the playing media element.
    const qualitySelector = !useFallback && displayPhase !== 'error' && displayPhase !== 'failed' && (
        <LazyFeatureBoundary nonModal>
            <QualitySelector
                currentQuality={effectiveQuality}
                onChange={handleQualityChange}
                adaptiveMode={adaptiveMode}
                onToggleAdaptive={() => setAdaptiveMode(!adaptiveMode)}
                measuredSpeedKbps={measuredKbps}
                transcodeCapabilities={transcodeCapabilities}
                variantStates={hlsVariantStates}
                sourceHeight={sourceHeight}
            />
        </LazyFeatureBoundary>
    );

    return (
        <div
            className={`viewer-overlay fixed inset-0 z-[200] animate-in fade-in duration-150 ${isFullscreen ? 'p-0' : 'flex items-center justify-center p-4'}`}
            onClick={onClose}
        >
            <div ref={containerRef} className={`relative ${isFullscreen ? 'fixed inset-0 w-screen h-screen max-w-none' : 'media-viewer-shell w-full max-w-6xl flex flex-col items-center'}`} onClick={e => e.stopPropagation()}>
                {/* Nav buttons */}
                <button onClick={onPrev} className={`viewer-navigation absolute start-2 top-1/2 z-10 -translate-y-1/2 ${isFullscreen ? 'start-4' : ''}`} title={i18n.t('viewer.previous_shortcut')} aria-label={i18n.t('viewer.previous_file')}>
                    <ChevronLeft className="h-5 w-5 rtl:rotate-180" />
                </button>
                <button onClick={onNext} className={`viewer-navigation absolute end-2 top-1/2 z-10 -translate-y-1/2 ${isFullscreen ? 'end-4' : ''}`} title={i18n.t('viewer.next_shortcut')} aria-label={i18n.t('viewer.next_file')}>
                    <ChevronRight className="h-5 w-5 rtl:rotate-180" />
                </button>
                <div className={`viewer-toolbar z-30 ${isFullscreen ? 'absolute end-4 top-4' : 'relative mb-2 self-end shrink-0'}`}>
                    <button
                        onClick={toggleFullscreen}
                        className="viewer-control"
                        title={isFullscreen ? i18n.t('viewer.exit_fullscreen_shortcut') : i18n.t('viewer.fullscreen_shortcut')}
                        aria-label={isFullscreen ? i18n.t("workspace.exit_fullscreen") : i18n.t('viewer.enter_fullscreen')}
                    >
                        {isFullscreen ? <Minimize2 className="w-5 h-5" /> : <Maximize2 className="w-5 h-5" />}
                    </button>
                    <button
                        onClick={onClose}
                        className="viewer-control"
                        title={i18n.t('viewer.close_shortcut')}
                        aria-label={i18n.t('viewer.close_player')}
                    >
                        <X className="w-5 h-5" />
                    </button>
                </div>

                {/* Video container */}
                <div className={`relative flex items-center justify-center overflow-hidden bg-black ${isFullscreen ? 'h-full w-full rounded-none shadow-none' : 'viewer-panel media-viewer-stage aspect-video w-full'}`}>
                    {/* fMP4 remux loading overlay */}
                    {fmp4Remuxing && !useFallback && !playbackConfirmed && (
                        <div className="flex flex-col items-center gap-4 text-white absolute inset-0 bg-black/80 z-10">
                            <Zap className="w-10 h-10 text-telegram-primary animate-pulse" />
                            <div className="flex flex-col items-center gap-1">
                                <p className="text-sm font-medium">Converting to streaming format...</p>
                                <p className="text-[11px] text-white/30 mt-1">
                                    Remuxing MP4 for optimal playback. This only happens once per file.
                                </p>
                            </div>
                        </div>
                    )}

                    {/* Error display */}
                    {(isHlsMode || !playbackConfirmed) && (displayPhase === 'error' || displayPhase === 'failed') && (
                        <div className="flex flex-col items-center gap-3 text-white px-8">
                            <AlertTriangle className="w-10 h-10 text-red-400" />
                            <p className="text-sm text-red-400 font-medium">{i18n.t('viewer.playback_error')}</p>
                            <p className="text-xs text-white/40 text-center max-w-md">{displayError || i18n.t('transfer_copy.unknown_error')}</p>
                            {isHlsMode && (
                                <button onClick={retryTranscode} className="mt-2 flex items-center gap-2 px-3 py-1.5 bg-white/10 hover:bg-white/20 rounded-lg text-xs font-medium transition-colors">
                                    <RefreshCw className="w-3.5 h-3.5" />
                                    {i18n.t("common.retry")}
                                </button>
                            )}
                        </div>
                    )}

                    {/* Loading overlay */}
                    {isHlsLoading && (
                        <div className="flex flex-col items-center gap-4 text-white absolute inset-0 bg-black/80 z-10">
                            <Loader2 className="w-10 h-10 text-telegram-primary animate-spin" />
                            <div className="flex flex-col items-center gap-1">
                                <p className="text-sm font-medium">
                                    {hlsPhase === 'preparing' ? `Preparing ${hlsQuality}...` :
                                     hlsPhase === 'caching' ? 'Downloading source...' :
                                     hlsPhase === 'transcoding' ? `Transcoding to ${hlsQuality}...` : ''}
                                </p>
                                {hlsProgress > 0 && (
                                    <div className="flex items-center gap-2">
                                        <div className="w-32 h-1.5 bg-white/10 rounded-full overflow-hidden">
                                            <div className="h-full bg-telegram-primary rounded-full transition-all duration-300" style={{ width: `${Math.round(hlsProgress * 100)}%` }} />
                                        </div>
                                        <span className="text-[11px] text-white/40">{Math.round(hlsProgress * 100)}%</span>
                                    </div>
                                )}
                                {hlsPhase === 'preparing' && <p className="text-[11px] text-white/30 mt-1">Starting transcode job...</p>}
                            </div>
                            <button
                                onClick={cancelTranscode}
                                className="mt-3 flex items-center gap-1.5 px-3 py-1.5 bg-white/10 hover:bg-red-500/20 text-white/60 hover:text-red-400 rounded-lg text-xs font-medium transition-all border border-white/10 hover:border-red-500/30"
                                title="Cancel transcode"
                            >
                                <StopCircle className="w-3.5 h-3.5" />
                                {i18n.t("common.cancel")}
                            </button>
                        </div>
                    )}

                    {/* MSE loading overlay (original mode) */}
                    {showOriginalVideo && isMseLoading && (
                        <div className="flex flex-col items-center gap-4 text-white absolute inset-0 bg-black/80 z-10">
                            <Loader2 className="w-10 h-10 text-telegram-primary animate-spin" />
                            <div className="flex flex-col items-center gap-1">
                                <p className="text-sm font-medium">{i18n.t('viewer.loading_video')}</p>
                                {loadProgress > 0 && (
                                    <div className="flex items-center gap-2">
                                        <div className="w-32 h-1.5 bg-white/10 rounded-full overflow-hidden">
                                            <div className="h-full bg-telegram-primary rounded-full transition-all duration-300" style={{ width: `${loadProgress}%` }} />
                                        </div>
                                        <span className="text-[11px] text-white/40">{loadProgress}%</span>
                                    </div>
                                )}
                                <p className="text-[11px] text-white/30 mt-1">
                                    {msePhase === 'initializing' ? 'Initializing decoder...' : 'Parsing video metadata...'}
                                </p>
                            </div>
                        </div>
                    )}

                    {/* Fallback: native <video> (non-MP4 or no MSE support) */}
                    {useFallback && !isHlsMode && (
                        <video
                            ref={playback?.attachMedia}
                            src={fallbackUrl}
                            controls
                            controlsList="nodownload"
                            autoPlay
                            className="w-full h-full object-contain"
                            onLoadedData={markPlaybackConfirmed}
                            onCanPlay={markPlaybackConfirmed}
                            onPlaying={markPlaybackConfirmed}
                            onError={handleOriginalPlaybackError}
                        />
                    )}

                    {/* HLS video element — rendered as soon as HLS mode is active so attachMedia works */}
                    {isHlsMode && (
                        <video
                            ref={hlsVideoCallbackRef}
                            controls={hlsPhase === 'ready'}
                            controlsList="nodownload"
                            autoPlay
                            onLoadedData={markPlaybackConfirmed}
                            onPlaying={markPlaybackConfirmed}
                            className={`w-full h-full object-contain ${hlsPhase === 'ready' ? 'opacity-100' : 'opacity-0 absolute inset-0 pointer-events-none'}`}
                        />
                    )}

                    {/* MSE video element (original mode, hidden during loading/error/HLS) */}
                    {showOriginalVideo && (
                        <video
                            ref={originalVideoCallbackRef}
                            controls
                            controlsList="nodownload"
                            autoPlay
                            onLoadedData={markPlaybackConfirmed}
                            onCanPlay={markPlaybackConfirmed}
                            onPlaying={markPlaybackConfirmed}
                            className={`w-full h-full object-contain ${(isMseLoading || msePhase === 'error') ? 'opacity-0' : 'opacity-100'}`}
                        />
                    )}

                    {/* Quality and diagnostics stay anchored to the video stage. */}
                    {(displayPhase === 'playing' || displayPhase === 'ready') && (
                        <div className={`absolute ${isFullscreen ? 'bottom-16 left-4' : 'top-3 end-3'} z-20 flex max-w-[calc(100%_-_1.5rem)] flex-wrap items-center justify-end gap-2`}>
                            {/* Quality / mode badge */}
                            <div className="px-2.5 py-1 rounded-full bg-black/60 backdrop-blur-sm border border-white/10 text-xs font-medium text-white/90 shadow-lg pointer-events-none">
                                {isHlsMode && hlsQuality ? qualityLabel(hlsQuality, i18n.t('settings.original')) : `${qualityLabel(effectiveQuality, i18n.t('settings.original'))}${measuredKbps > 0 && effectiveQuality !== 'original' ? ` · ${(measuredKbps / 1000).toFixed(0)}k` : ''}`}
                            </div>
                            {/* Resolution badge */}
                            {(sourceResolution || playingResolution) && (
                                <div className="px-2.5 py-1 rounded-full bg-black/60 backdrop-blur-sm border border-white/10 text-[10px] font-medium text-white/70 shadow-lg pointer-events-none flex items-center gap-1.5">
                                    {sourceResolution && (
                                        <span>{i18n.t('viewer.source')} {sourceResolution.w}×{sourceResolution.h}</span>
                                    )}
                                    {playingResolution && (!sourceResolution || playingResolution.w !== sourceResolution.w || playingResolution.h !== sourceResolution.h) && (
                                        <span>{i18n.t('viewer.playing')} {playingResolution.w}×{playingResolution.h}</span>
                                    )}
                                </div>
                            )}
                        </div>
                    )}

                    {/* Debug overlay (lower-left, toggle with D key) */}
                    {debugOverlay && (
                        <LazyFeatureBoundary nonModal>
                            <MediaPlayerStats
                                videoRef={isHlsMode ? hlsVideoRef : mseVideoRef}
                                isFullscreen={isFullscreen}
                                isHlsMode={isHlsMode}
                                measuredKbps={measuredKbps}
                                effectiveQuality={effectiveQuality}
                                canTranscode={!!transcodeCapabilities?.available}
                                playingResolution={playingResolution}
                                sourceResolution={sourceResolution}
                                fileName={file.name}
                                clearingCache={clearingCache}
                                onClearCache={handleClearTranscodeCache}
                            />
                        </LazyFeatureBoundary>
                    )}

                </div>

                {/* Fullscreen overlay toolbar */}
                {isFullscreen && (displayPhase !== 'error' && displayPhase !== 'failed') && (
                    <div className="pointer-events-none absolute inset-x-0 bottom-0 z-30 bg-gradient-to-t from-black/90 via-black/60 to-transparent p-4 pt-12">
                        <div className="flex items-center justify-between pointer-events-auto">
                            <div className="flex items-center gap-3">
                                {/* Play/Pause */}
                                <button
                                    onClick={() => {
                                        const video = getActiveVideo();
                                        if (video) video.paused ? video.play().catch(() => {}) : video.pause();
                                    }}
                                    className="viewer-control text-white/80"
                                    title={i18n.t('viewer.play_pause_shortcut')}
                                >
                                    <Play className="w-5 h-5" />
                                </button>

                                {/* Volume */}
                                <div className="flex items-center gap-1.5"
                                    onMouseEnter={() => setShowVolumeSlider(true)}
                                    onMouseLeave={() => setShowVolumeSlider(false)}
                                >
                                    <button onClick={toggleMute} className="viewer-control text-white/60" title={isMuted ? i18n.t('viewer.unmute') : i18n.t('viewer.mute')}>
                                        {isMuted || volume === 0 ? <VolumeX className="w-4 h-4" /> : volume < 0.5 ? <Volume1 className="w-4 h-4" /> : <Volume2 className="w-4 h-4" />}
                                    </button>
                                    <div className={`overflow-hidden transition-all duration-200 ${showVolumeSlider ? 'w-20 opacity-100' : 'w-0 opacity-0'}`}>
                                        <input
                                            type="range"
                                            min={0} max={1} step={0.05}
                                            value={isMuted ? 0 : volume}
                                            onChange={(e) => handleVolumeChange(parseFloat(e.target.value))}
                                            className="w-20 h-1 appearance-none bg-white/20 rounded-full cursor-pointer [&::-webkit-slider-thumb]:appearance-none [&::-webkit-slider-thumb]:w-3 [&::-webkit-slider-thumb]:h-3 [&::-webkit-slider-thumb]:rounded-full [&::-webkit-slider-thumb]:bg-white"
                                        />
                                    </div>
                                </div>

                                {/* File name */}
                                <span className="text-sm text-white/80 truncate max-w-[200px]"><bdi dir="auto">{sanitizeDisplayName(file.name)}</bdi></span>
                            </div>

                            <div className="flex items-center gap-2">
                                {/* Quality selector in fullscreen */}
                                {qualitySelector}

                                {/* Exit fullscreen */}
                                <button
                                    onClick={exitFullscreen}
                                    className="viewer-control"
                                    title={i18n.t('viewer.exit_fullscreen_shortcut')}
                                    aria-label={i18n.t("workspace.exit_fullscreen")}
                                >
                                    <Minimize2 className="w-5 h-5" />
                                </button>

                                {/* Close */}
                                <button
                                    onClick={onClose}
                                    className="viewer-control"
                                    title={i18n.t('viewer.close_shortcut')}
                                    aria-label={i18n.t('viewer.close_player')}
                                >
                                    <X className="w-5 h-5" />
                                </button>
                            </div>
                        </div>
                    </div>
                )}

                {/* Bottom bar: file info + volume + quality selector (non-fullscreen) */}
                {!isFullscreen && <div className="media-viewer-file-info w-full flex items-center justify-between gap-3">
                    <div className="min-w-0 flex-1 text-start">
                        <h3 className="truncate text-ui font-medium text-white" title={sanitizeDisplayName(file.name)}><bdi dir="auto">{sanitizeDisplayName(file.name)}</bdi></h3>
                        <p className="flex items-center gap-2 text-badge text-white/40">
                            {isHlsMode && hlsQuality && (
                                <span className="text-telegram-primary">{qualityLabel(hlsQuality, i18n.t('settings.original'))}</span>
                            )}
                            {hasVideoTrack && !isHlsMode && tracks.find(t => t.type === 'video') && (
                                <span>
                                    {tracks.find(t => t.type === 'video')?.width}p

                                </span>
                            )}
                            {typeof currentIndex === 'number' && typeof totalItems === 'number' && totalItems > 0 && (
                                <span>{currentIndex + 1}/{totalItems}</span>
                            )}
                        </p>
                    </div>

                    {/* Mode indicator + Quality selector */}
                    <div className="flex items-center gap-2">
                        {/* Playback mode badge */}
                        <span className={`text-[10px] font-medium px-1.5 py-0.5 rounded border ${
                            isHlsMode
                                ? 'text-emerald-400 bg-emerald-500/10 border-emerald-500/20'
                                : effectiveQuality !== 'original' && !transcodeCapabilities?.available
                                    ? 'text-amber-400 bg-amber-500/10 border-amber-500/20'
                                    : 'text-white/40 bg-white/5 border-white/10'
                        }`}>
                            {isHlsMode ? 'HLS' : effectiveQuality !== 'original' && !transcodeCapabilities?.available ? 'Throttled' : i18n.t("settings.original")}
                        </span>
                        {qualitySelector}
                    </div>
                </div>}

                {!isFullscreen && (
                    <FfmpegInstallNotice available={transcodeCapabilities?.available} variant="player" />
                )}

                {!isFullscreen && playback && <PlaybackControls playback={playback} />}

                {/* Keyboard shortcut hints */}
                {!isFullscreen && <div className="media-viewer-shortcuts flex flex-wrap items-center justify-center text-[10px] text-white/40 select-none">
                    <span className="flex items-center gap-1">
                        <kbd className="px-1 py-0.5 rounded bg-white/10 text-white/40 text-[9px] font-mono">← →</kbd> {i18n.t('viewer.navigate')}
                    </span>
                    <span className="flex items-center gap-1">
                        <kbd className="px-1 py-0.5 rounded bg-white/10 text-white/40 text-[9px] font-mono">{i18n.t('viewer.space')}</kbd> {i18n.t('viewer.play_pause')}
                    </span>
                    <span className="flex items-center gap-1">
                        <kbd className="px-1 py-0.5 rounded bg-white/10 text-white/40 text-[9px] font-mono">F</kbd> {i18n.t("workspace.fullscreen")}
                    </span>
                    <span className="flex items-center gap-1">
                        <kbd className="px-1 py-0.5 rounded bg-white/10 text-white/40 text-[9px] font-mono">Esc</kbd> {i18n.t("common.close")}
                    </span>
                    <span className="flex items-center gap-1">
                        <kbd className="px-1 py-0.5 rounded bg-white/10 text-white/40 text-[9px] font-mono">M</kbd> {i18n.t('viewer.mute')}
                    </span>
                    <span className="flex items-center gap-1">
                        <kbd className="px-1 py-0.5 rounded bg-white/10 text-white/40 text-[9px] font-mono">D</kbd> {i18n.t('viewer.debug')}
                    </span>
                </div>}
            </div>
        </div>
    );
}
