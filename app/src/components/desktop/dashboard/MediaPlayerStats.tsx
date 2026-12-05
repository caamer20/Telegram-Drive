import { sanitizeDisplayName } from '../../../utils/displayName';
import { type RefObject, useEffect, useState } from 'react';
import { Activity, Trash2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { type StreamingQuality, qualityLabel } from '../../../types';

interface MediaPlayerStatsProps {
    videoRef: RefObject<HTMLVideoElement | null>;
    isFullscreen: boolean;
    isHlsMode: boolean;
    measuredKbps: number;
    effectiveQuality: StreamingQuality;
    canTranscode: boolean;
    playingResolution: { w: number; h: number } | null;
    sourceResolution: { w: number; h: number } | null;
    fileName: string;
    clearingCache: boolean;
    onClearCache: () => Promise<void>;
}

export default function MediaPlayerStats({
    videoRef, isFullscreen, isHlsMode, measuredKbps, effectiveQuality, canTranscode,
    playingResolution, sourceResolution, fileName, clearingCache, onClearCache,
}: MediaPlayerStatsProps) {
    const { t } = useTranslation();
    const [debugBufferedSecs, setDebugBufferedSecs] = useState(0);
    useEffect(() => {
        const interval = setInterval(() => {
            const video = videoRef.current;
            if (video && video.buffered.length > 0) {
                setDebugBufferedSecs(video.buffered.end(video.buffered.length - 1) - video.currentTime);
            }
        }, 1000);
        return () => clearInterval(interval);
    }, [videoRef]);

    return (
        <div className={`absolute z-40 pointer-events-none ${isFullscreen ? 'bottom-20 left-4' : 'bottom-4 left-4'}`}>
            <div className="px-3 py-2 rounded-lg bg-black/80 backdrop-blur-sm border border-white/10 text-[10px] font-mono text-white/80 shadow-xl space-y-1">
                <div className="flex items-center gap-2 text-[11px] font-semibold text-white/60 mb-0.5">
                    <Activity className="w-3 h-3" />
                    {t('viewer.debug')}
                </div>
                <div className="flex justify-between gap-4">
                    <span className="text-white/40">{t("playback.speed")}</span>
                    <span>{isHlsMode ? '—' : measuredKbps > 999 ? `${(measuredKbps / 1000).toFixed(1)} Mbps` : `${Math.round(measuredKbps)} Kbps`}</span>
                </div>
                <div className="flex justify-between gap-4">
                    <span className="text-white/40">{t('viewer.cap')}</span>
                    <span>{effectiveQuality === 'original' ? t("settings.unlimited") : `${qualityLabel(effectiveQuality, t('settings.original'))}${!canTranscode ? ' (throttle)' : ''}`}</span>
                </div>
                <div className="flex justify-between gap-4">
                    <span className="text-white/40">{t('viewer.buffered')}</span>
                    <span>{debugBufferedSecs.toFixed(1)}s</span>
                </div>
                <div className="flex justify-between gap-4">
                    <span className="text-white/40">{t('viewer.mode')}</span>
                    <span className={isHlsMode ? 'text-emerald-400' : effectiveQuality !== 'original' && !canTranscode ? 'text-amber-400' : 'text-white/60'}>
                        {isHlsMode ? 'HLS' : effectiveQuality !== 'original' && !canTranscode ? 'Bandwidth capped' : t("settings.original")}
                    </span>
                </div>
                {(sourceResolution || playingResolution) && (
                    <div className="flex justify-between gap-4">
                        <span className="text-white/40">{t("common.size")}</span>
                        <span>
                            {playingResolution ? `${playingResolution.w}×${playingResolution.h}` : ''}
                            {playingResolution && sourceResolution && (playingResolution.w !== sourceResolution.w || playingResolution.h !== sourceResolution.h)
                                ? ` (src: ${sourceResolution.w}×${sourceResolution.h})`
                                : sourceResolution ? ` ${sourceResolution.w}×${sourceResolution.h}` : ''}
                        </span>
                    </div>
                )}
                {/* Clear transcode cache button */}
                <div className="pt-1.5 mt-1 border-t border-white/5">
                    <button
                        onClick={onClearCache}
                        disabled={clearingCache}
                        className="pointer-events-auto flex items-center gap-1.5 text-[9px] text-red-400/60 hover:text-red-400 transition-colors disabled:opacity-50"
                        title={`Clear all transcoded HLS variants for ${sanitizeDisplayName(fileName)}`}
                    >
                        <Trash2 className="w-3 h-3" />
                        {clearingCache ? t("settings.clearing") : 'Clear Transcodes'}
                    </button>
                </div>
            </div>
        </div>
    );
}
