import { useModalFocus } from '../../../hooks/useModalFocus';
import { sanitizeDisplayName } from '../../../utils/displayName';
import {useTranslation} from 'react-i18next';
import { lazy, Suspense, type RefObject, useEffect, useState, useRef, useCallback } from 'react';
import { X, ChevronLeft, ChevronRight, Maximize2, Minimize2 } from 'lucide-react';
import { convertFileSrc, invoke } from '@tauri-apps/api/core';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { TelegramFile } from '../../../types';
import { isVideoFile, isAudioFile } from '../../../utils';
import { shouldHandleMediaShortcut } from '../../../services/mediaKeyboard';
import { type DesktopPlayback, useDesktopPlayback } from '../../../hooks/useDesktopPlayback';
import { PlaybackControls } from '../playback/PlaybackControls';
import i18n from '../../../i18n';

const AdaptiveMediaPlayer = lazy(() => import('./AdaptiveMediaPlayer').then(module => ({
    default: module.AdaptiveMediaPlayer,
})));

interface StreamInfo {
    token: string;
    base_url: string;
    operation_token?: string | null;
}

interface MediaPlayerProps {
    file: TelegramFile;
    onClose: () => void;
    onNext?: () => void;
    onPrev?: () => void;
    currentIndex?: number;
    totalItems?: number;
    activeFolderId: number | null;
    ownerId?: string;
    restart?: boolean;
    onPlayFile?: (file: TelegramFile) => void;
    /** Path returned by the account-scoped offline file service. */
    localPath?: string;
}

function isMp4Video(name: string): boolean {
    return name.toLowerCase().endsWith('.mp4');
}

export function MediaPlayer(props: MediaPlayerProps) {
    const { file, activeFolderId, ownerId, restart, onPlayFile, localPath } = props;
    useTranslation();
    const [streamInfo, setStreamInfo] = useState<StreamInfo | null>(null);
    const [streamFailed, setStreamFailed] = useState(false);
    const [attempt, setAttempt] = useState(0);
    const containerRef = useRef<HTMLDivElement>(null);
    const [isFullscreen, setIsFullscreen] = useState(false);
    const sourceFolder = file.folder_id === undefined ? activeFolderId : file.folder_id;
    const playback = useDesktopPlayback(file, sourceFolder, ownerId, restart, onPlayFile);

    const toggleFullscreen = useCallback(async () => {
        try {
            const win = getCurrentWindow();
            const fs = await win.isFullscreen();
            await win.setFullscreen(!fs);
            setIsFullscreen(!fs);
        } catch {
            // Not running in Tauri — fall back to webview fullscreen
            const el = containerRef.current;
            if (!el) return;
            if (document.fullscreenElement) {
                document.exitFullscreen().catch(() => {});
            } else {
                el.requestFullscreen().catch(() => {});
            }
        }
    }, []);

    // Sync isFullscreen when OS changes fullscreen (e.g. Escape / green button)
    useEffect(() => {
        let mounted = true;
        let unlistenFn: (() => void) | undefined;
        const attach = async () => {
            const dispose = await getCurrentWindow().onResized(async () => {
                if (!mounted) return;
                try {
                    const fs = await getCurrentWindow().isFullscreen();
                    if (mounted) setIsFullscreen(fs);
                } catch {}
            });
            if (mounted) unlistenFn = dispose;
            else dispose();
        };
        void attach().catch(() => {});
        return () => {
            mounted = false;
            unlistenFn?.();
        };
    }, []);

    useEffect(() => {
        let cancelled = false;
        setStreamInfo(null);
        setStreamFailed(false);
        if (localPath) return;
        // Skip a mount that was already revoked or replaced in this commit.
        queueMicrotask(async () => {
            if (cancelled) return;
            try {
                const info = await invoke<StreamInfo>('cmd_get_stream_info');
                if (cancelled) return;
                if (info?.base_url && info.token) setStreamInfo(info);
                else setStreamFailed(true);
            } catch {
                if (!cancelled) setStreamFailed(true);
            }
        });
        return () => { cancelled = true; };
    }, [localPath, attempt, file.id, sourceFolder, ownerId]);

    const folderIdParam = sourceFolder !== null ? sourceFolder.toString() : 'home';
    const streamCredential = streamInfo?.operation_token
        ? `&credential=${encodeURIComponent(streamInfo.operation_token)}`
        : '';
    const streamUrl = localPath ? convertFileSrc(localPath) : streamInfo
        ? `${streamInfo.base_url}/stream/${folderIdParam}/${file.id}?token=${encodeURIComponent(streamInfo.token)}${streamCredential}`
        : null;

    // Only remote MP4s need the adaptive player and MP4 parser. While they
    // load, keep navigation available without starting a second stream.
    // TDMP1 range reads are verified by the stream server. Single-document
    // transcode and remux endpoints deliberately refuse manifest IDs.
    const adaptiveUrl = !file.is_multipart && !localPath && isMp4Video(file.name) ? streamUrl : null;
    const nativePlayer = (
        <NativeMediaPlayer
            {...props}
            streamUrl={adaptiveUrl ? null : streamUrl}
            streamFailed={streamFailed}
            retry={() => setAttempt(previous => previous + 1)}
            playback={playback}
            containerRef={containerRef}
            isFullscreen={isFullscreen}
            toggleFullscreen={toggleFullscreen}
        />
    );
    if (!adaptiveUrl) return nativePlayer;
    return (
        <Suspense fallback={nativePlayer}>
            <AdaptiveMediaPlayer
                file={file}
                streamUrl={adaptiveUrl}
                activeFolderId={sourceFolder}
                onClose={props.onClose}
                onNext={props.onNext}
                onPrev={props.onPrev}
                currentIndex={props.currentIndex}
                totalItems={props.totalItems}
                playback={playback}
            />
        </Suspense>
    );
}

interface NativeMediaPlayerProps extends MediaPlayerProps {
    streamUrl: string | null;
    streamFailed: boolean;
    retry: () => void;
    playback: DesktopPlayback;
    containerRef: RefObject<HTMLDivElement | null>;
    isFullscreen: boolean;
    toggleFullscreen: () => Promise<void>;
}

function NativeMediaPlayer({
    file, onClose, onNext, onPrev, currentIndex, totalItems, localPath,
    streamUrl, streamFailed, retry, playback, containerRef, isFullscreen, toggleFullscreen,
}: NativeMediaPlayerProps) {
    const closeRef = useRef<HTMLButtonElement>(null);
    useModalFocus(containerRef, () => isFullscreen || document.fullscreenElement ? toggleFullscreen() : onClose());
    const isVideo = isVideoFile(file.name);
    const isAudio = isAudioFile(file.name);

    // This listener unmounts when the adaptive player takes over.
    useEffect(() => {
        const handleKeyDown = (e: KeyboardEvent) => {
            if (!shouldHandleMediaShortcut(e)) return;

            const key = e.key.toLowerCase();

            if (e.key === 'ArrowRight' || key === 'l') {
                e.preventDefault();
                onNext?.();
                return;
            }

            if (e.key === 'ArrowLeft' || key === 'j') {
                e.preventDefault();
                onPrev?.();
                return;
            }

            if (key === 'f') {
                e.preventDefault();
                toggleFullscreen();
            }

            if (key === 'm') {
                e.preventDefault();
                const media = containerRef.current?.querySelector('video, audio') as HTMLMediaElement | null;
                if (media) {
                    media.muted = !media.muted;
                }
            }

            if (e.key === ' ') {
                e.preventDefault();
                const media = containerRef.current?.querySelector('video, audio') as HTMLMediaElement | null;
                if (media) {
                    media.paused ? media.play().catch(() => {}) : media.pause();
                }
            }
        };

        window.addEventListener('keydown', handleKeyDown);
        return () => window.removeEventListener('keydown', handleKeyDown);
    }, [containerRef, onNext, onPrev, toggleFullscreen]);

    return (
        <div className={`viewer-overlay fixed inset-0 z-[200] animate-in fade-in duration-150 ${isFullscreen ? 'p-0' : 'flex items-center justify-center p-4'}`} onClick={onClose}>
            <div ref={containerRef} role="dialog" aria-modal="true" aria-label={sanitizeDisplayName(file.name)} tabIndex={-1} className={`relative ${isFullscreen ? 'w-full h-full' : 'media-viewer-shell w-full max-w-6xl flex flex-col items-center'}`} onClick={e => e.stopPropagation()}>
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
                        ref={closeRef}
                        data-modal-autofocus
                        onClick={onClose}
                        className="viewer-control"
                        title={i18n.t('viewer.close_shortcut')}
                        aria-label={i18n.t('viewer.close_player')}
                    >
                        <X className="w-5 h-5" />
                    </button>
                </div>
                <button
                    onClick={onPrev}
                    className={`viewer-navigation absolute start-2 top-1/2 z-10 -translate-y-1/2 ${isFullscreen ? 'start-4' : ''}`}
                    title={i18n.t('viewer.previous_shortcut')}
                    aria-label={i18n.t('viewer.previous_file')}
                >
                    <ChevronLeft className="h-5 w-5 rtl:rotate-180" />
                </button>

                <button
                    onClick={onNext}
                    className={`viewer-navigation absolute end-2 top-1/2 z-10 -translate-y-1/2 ${isFullscreen ? 'end-4' : ''}`}
                    title={i18n.t('viewer.next_shortcut')}
                    aria-label={i18n.t('viewer.next_file')}
                >
                    <ChevronRight className="h-5 w-5 rtl:rotate-180" />
                </button>

                <div className={`flex items-center justify-center overflow-hidden bg-black ${isFullscreen ? 'h-full w-full rounded-none shadow-none' : 'viewer-panel media-viewer-stage aspect-video w-full'}`}>
                    {streamFailed ? (
                        <div className="flex flex-col items-center gap-4 text-white">
                            <p role="alert">{i18n.t('viewer.stream_failed')}</p>
                            <button type="button" className="quiet-control" onClick={() => {
                                closeRef.current?.focus();
                                retry();
                            }}>{i18n.t('common.retry')}</button>
                        </div>
                    ) : !streamUrl ? (
                        <div className="flex flex-col items-center gap-4 text-white">
                            <div className="w-10 h-10 border-4 border-telegram-primary border-t-transparent rounded-full animate-spin"></div>
                            <p>{i18n.t('viewer.preparing_stream')}</p>
                        </div>
                    ) : isVideo ? (
                        <video
                            ref={playback.attachMedia}
                            src={streamUrl}
                            controls
                            controlsList="nodownload"
                            autoPlay
                            className="w-full h-full object-contain"
                        />
                    ) : isAudio ? (
                        <div className="w-full h-full flex flex-col items-center justify-center bg-gradient-to-br from-telegram-primary/20 to-black">
                            <div className={`${isFullscreen ? 'w-32 h-32 mb-8' : 'media-viewer-audio-art'} rounded-full bg-telegram-surface flex items-center justify-center shadow-xl animate-pulse-slow`}>
                                <svg xmlns="http://www.w3.org/2000/svg" className="w-1/2 h-1/2 text-telegram-primary" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round"><path d="M9 18V5l12-2v13" /><circle cx="6" cy="18" r="3" /><circle cx="18" cy="16" r="3" /></svg>
                            </div>
                            <audio ref={playback.attachMedia} src={streamUrl} controls autoPlay className="w-full max-w-md" />
                        </div>
                    ) : (
                        <div className="text-white">{i18n.t('viewer.unsupported_media')}</div>
                    )}
                </div>

                {!isFullscreen && <div className="media-viewer-file-info w-full text-start">
                    <h3 className="truncate text-ui font-medium text-white" title={sanitizeDisplayName(file.name)}><bdi dir="auto">{sanitizeDisplayName(file.name)}</bdi></h3>
                    <p className="text-metadata text-white/45">
                        {i18n.t(localPath ? 'playback.offline_source' : 'playback.remote_source')}
                        {typeof currentIndex === 'number' && typeof totalItems === 'number' && totalItems > 0 && (
                            <span className="ms-2">• {currentIndex + 1}/{totalItems}</span>
                        )}
                    </p>
                </div>}

                {!isFullscreen && <PlaybackControls playback={playback} />}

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
                </div>}
            </div>
        </div>
    );
}
